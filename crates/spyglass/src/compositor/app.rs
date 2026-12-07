use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use calloop::{
    Interest, LoopHandle, Mode, PostAction, RegistrationToken,
    generic::Generic,
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use rgb::Rgb;
use rustix::net::sockopt::socket_peercred;
use smithay::{
    reexports::wayland_server::Display,
    utils::{Logical, Physical, Point, Size},
    wayland::{compositor::CompositorClientState, socket::ListeningSocketSource},
};
use tracing::{debug, error, trace};
use wayland_client::{
    EventQueue,
    protocol::{
        wl_keyboard::KeyState,
        wl_pointer::{Axis, AxisRelativeDirection, AxisSource, ButtonState},
    },
};
use wayland_protocols::xdg::shell::client::xdg_toplevel::State;

use crate::{
    compositor::{
        guest::{Guest, ServerClient},
        host::{Host, OutputInfo},
        pointer::RelativeMotionScaler,
        process_manager::ProcessManager,
        satellite::Satellite,
    },
    config::{ConfigEngine, Disposition, RepeatValues},
    error::SpyglassError,
    hermes_watcher::HermesWatcher,
    image_thread::{ImageLoaderMsg, LoadImageResult, LoadImagesRequest},
    ui::visual_edit::{EditorOutcome, VisualEditor},
    xkb_state::{Modifiers, PlainBinding},
};
use backend_kdl::schema::XkbLayout;

pub const SPYGLASS_CLIPBOARD_MIME: &str = "application/x-spyglass-clipboard";
/// cadence of the animation redraw timer, about 30 fps
const ANIMATION_TICK: Duration = Duration::from_millis(33);

/// evdev keycodes used to synthesise destination modifiers as real key events
const MODIFIER_KEYS: [(Modifiers, u32); 5] = [
    (Modifiers::SHIFT, input_event_codes::KEY_LEFTSHIFT!()),
    (Modifiers::CTRL, input_event_codes::KEY_LEFTCTRL!()),
    (Modifiers::ALT, input_event_codes::KEY_LEFTALT!()),
    (Modifiers::LOGO, input_event_codes::KEY_LEFTMETA!()),
    (Modifiers::ALTGR, input_event_codes::KEY_RIGHTALT!()),
];

/// an active remap hold
#[derive(Default)]
pub struct RemapHold {
    pub dst: u32,
    pub synthesised: Vec<u32>,
}

#[derive(Copy, Clone)]
pub enum AppMode {
    Playing,
    VisualEdit,
}

/// host -> guest events (outer window -> minecraft)
pub enum HostEvent {
    /// Host window reconfigure
    Configure {
        size: Size<i32, Physical>,
        states: Option<Vec<State>>,
    },
    /// Changed output
    Output(OutputInfo),
    /// `XdgToplevel` Close Event
    Close,

    KeyboardKeymap(String),
    KeyboardEnter {
        _keys: Vec<u8>,
    },
    KeyboardKey {
        key: u32,
        state: KeyState,
        time: u32,
    },
    KeyboardModifiers {
        mods_depressed: u32,
        mods_latched: u32,
        mods_locked: u32,
        group: u32,
    },
    KeyboardLeave,

    PointerEnter {
        pos: Point<f64, Physical>,
        host_size: Option<Size<i32, Physical>>,
    },
    PointerLeave,
    PointerMotion {
        time: u32,
        pos: Point<f64, Physical>,
        host_size: Option<Size<i32, Physical>>,
    },
    PointerButton {
        time: u32,
        button: u32,
        state: ButtonState,
    },
    PointerAxis {
        value: f64,
        axis: Axis,
        time: u32,
        steps: Option<i32>,
    },
    PointerAxisSource {
        axis_source: AxisSource,
    },
    PointerAxisRelativeDirection {
        axis: Axis,
        direction: AxisRelativeDirection,
    },
    PointerAxisStop {
        time: u32,
        axis: Axis,
    },
    PointerFrame,
    PointerRelativeMotion {
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        time: u64,
    },
    PointerUnlocked,
    PointerLocked,

    ClipboardSelection {
        mime_types: Vec<String>,
    },
    ClipboardClear,
    ClipboardSend {
        mime_type: String,
        fd: OwnedFd,
    },

    RepeatInfo {
        rate: i32,
        delay: i32,
    },
}

/// guest -> host requests (minecraft -> outer window)
#[derive(Debug)]
pub enum GuestRequest {
    PointerLock {
        is_locked: bool,
    },
    PointerWarp {
        guest_local: Point<f64, Logical>,
        guest_size: Size<i32, Logical>,
    },
    Fullscreen,
    UnFullscreen,

    SetClipboard {
        mime_types: Vec<String>,
    },
    ClearClipboard,
    ReceiveClipboard {
        mime_type: String,
        fd: OwnedFd,
    },
}

pub const fn is_pointer_button(code: u32) -> bool {
    code >= input_event_codes::BTN_MOUSE!() && code <= input_event_codes::BTN_TASK!()
}

pub struct App {
    pub(crate) host: Host,
    pub(crate) guest: Guest,
    pub(crate) config: ConfigEngine,
    pub(crate) loop_handle: LoopHandle<'static, Self>,
    pub(crate) wakeup_timer: Option<RegistrationToken>,
    pub(crate) wakeup_deadline: Option<Instant>,

    pub(crate) hermes_watcher: Option<HermesWatcher>,
    pub(crate) minecraft_pid: Option<u32>,

    pub(crate) ui_active: bool,

    /// last size of the host window, before any config resolution override
    pub(crate) host_size: Option<Size<i32, Physical>>,
    /// the config resolution override currently applied to the guest
    pub(crate) resolution_override: Option<Size<i32, Physical>>,

    /// remaps resolved by held keys
    pub(crate) remap_holds: HashMap<u32, RemapHold>,
    pub(crate) active_actions: HashMap<u32, (u32, Disposition)>,
    pub(crate) egui_swallowed: HashSet<u32>,

    pub(crate) last_background: Rgb<u8>,
    pub(crate) last_repeat_values: RepeatValues,
    pub(crate) last_layout: XkbLayout,
    pub(crate) last_images: HashSet<PathBuf>,
    pub(crate) pointer_frame_forwarded: bool,

    pub(crate) image_loader_sender: mpsc::Sender<ImageLoaderMsg>,
    pub(crate) motion_scaler: RelativeMotionScaler,

    pub(crate) mode: AppMode,
    pub(crate) visual_editor: VisualEditor,
    pub(crate) satellite: Option<Satellite>,
    pub(crate) process_manager: ProcessManager,
    pub(crate) socket_name: Option<OsString>,
    pub(crate) xserver_name: Option<String>,
}

impl App {
    pub(crate) fn after_dispatch(&mut self) {
        if let Some(satellite) = self.satellite.as_mut() {
            satellite.poll_exit();
        }
    }

    pub(crate) fn set_display_name(&mut self, name: &str) {
        self.xserver_name = Some(name.to_string());
    }

    pub(crate) fn init(
        &mut self,
        display: Display<Guest>,
        queue: EventQueue<Host>,
        handle: &LoopHandle<Self>,
    ) -> Result<OsString, SpyglassError> {
        handle.insert_source(
            WaylandSource::new(self.host.connection.clone(), queue),
            |(), queue, app: &mut Self| {
                let n = queue.dispatch_pending(&mut app.host)?;

                if let Err(err) = app.pump() {
                    error!(?err, "failed to pump events on wayland source");
                }

                Ok(n)
            },
        )?;

        handle.insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, app: &mut Self| {
                let display = unsafe { display.get_mut() };
                display.dispatch_clients(&mut app.guest)?;
                app.guest.send_frames();

                if let Err(err) = app.pump() {
                    error!(?err, "failed to pump events on display");
                }

                // todo: check if this is necessary?
                display.flush_clients()?;
                Ok(PostAction::Continue)
            },
        )?;

        let socket = ListeningSocketSource::new_auto()?;
        let socket_name = self.socket_name.insert(socket.socket_name().to_owned());

        handle.insert_source(socket, |client: UnixStream, (), state| {
            let pid = socket_peercred(&client)
                .ok()
                .map(|cred| cred.pid.as_raw_pid());
            let is_xwayland =
                pid.is_some() && pid == state.satellite.as_ref().and_then(Satellite::pid);

            let data = Arc::new(ServerClient {
                pid,
                compositor_state: CompositorClientState::default(),
                is_xwayland,
            });

            match state.guest.display.insert_client(client, data) {
                Ok(client) if is_xwayland => state.guest.set_xwayland_client(client),
                Ok(_) => {}
                Err(err) => error!("failed to insert wayland client: {err}"),
            }
        })?;

        // animated images need their own event because the guest does not always draw.
        handle.insert_source(Timer::immediate(), |_, (), app: &mut Self| {
            let mut wait = app.host.presenter.animation_wait(app.config.objects());

            // a frame switch is due, force dirty state
            if wait.is_zero() || app.host.presenter.is_loading_images() {
                app.host.dirty = true;

                if let Err(err) = app.redraw() {
                    error!(?err, "failed to redraw in animation timer");
                }

                let _ = app.host.connection.flush();

                // refresh the wait timer based on the new playhead position
                wait = app.host.presenter.animation_wait(app.config.objects());

                // if the window is not mapped yet, re-check at regular cadence instead of spinning.
                if wait.is_zero() {
                    wait = ANIMATION_TICK;
                }
            }

            TimeoutAction::ToDuration(wait)
        })?;

        Ok(socket_name.to_owned())
    }

    pub(crate) fn startup(&mut self) -> Result<(), SpyglassError> {
        self.config.on_startup(Instant::now());
        self.schedule_wakeup(self.config.next_wakeup())?;
        self.apply_config_changes()
    }

    fn set_mode(&mut self, mode: AppMode) {
        match mode {
            AppMode::Playing => {
                debug!("switched to playing mode!");

                self.egui_swallowed.clear();
                self.host.dirty = true;

                self.guest
                    .handle(HostEvent::KeyboardEnter { _keys: Vec::new() });

                if let Some(ev) = self.host.pointer_enter_event() {
                    self.guest.handle(ev);
                }
            }
            AppMode::VisualEdit => {
                debug!("switched to visual edit mode!");

                let holds: Vec<u32> = self.remap_holds.keys().copied().collect();

                for code in holds {
                    self.release_remap_hold(code, 0);
                }

                self.handle_keyboard_leave();
                self.active_actions.clear();
                self.guest.handle(HostEvent::PointerLeave);

                self.host.unlock_pointer();
                self.guest.handle(HostEvent::PointerUnlocked);

                self.motion_scaler.reset();
                self.pointer_frame_forwarded = false;
                self.egui_swallowed.clear();
                self.host.dirty = true;
            }
        }

        self.mode = mode;
    }

    fn schedule_wakeup(&mut self, deadline: Option<Instant>) -> Result<(), SpyglassError> {
        if self.wakeup_deadline == deadline {
            return Ok(());
        }

        if let Some(token) = self.wakeup_timer.take() {
            self.loop_handle.remove(token);
        }

        self.wakeup_deadline = deadline;

        if let Some(deadline) = deadline {
            let delay = deadline.saturating_duration_since(Instant::now());
            let token = self.loop_handle.insert_source(
                Timer::from_duration(delay),
                move |_, (), app: &mut Self| {
                    app.wakeup_timer = None;
                    app.wakeup_deadline = None;

                    if let Err(err) = app.handle_timer_tick(Instant::now().max(deadline)) {
                        error!(?err, "failed to handle layer timer tick");
                    }

                    TimeoutAction::Drop
                },
            )?;

            self.wakeup_timer = Some(token);
        }

        Ok(())
    }

    fn finish_config_event(&mut self) -> Result<(), SpyglassError> {
        self.apply_config_changes()?;
        let redraw_result = self.redraw();
        let _ = self.guest.display.flush_clients();
        let _ = self.host.connection.flush();
        redraw_result
    }

    fn handle_timer_tick(&mut self, now: Instant) -> Result<(), SpyglassError> {
        self.config.expire_timers(now);
        self.schedule_wakeup(self.config.next_wakeup())?;
        self.finish_config_event()
    }

    pub(crate) fn handle_hermes_state(
        &mut self,
        state: Option<&hermes::State>,
    ) -> Result<(), SpyglassError> {
        let mapped = state.map(|state| {
            let mut mapped = backend_kdl::schema::State::empty();

            if state.world.is_some() && !state.screen.is_pause {
                if state.screen.class.is_some() {
                    mapped |= backend_kdl::schema::State::IN_GUI;
                } else {
                    mapped |= backend_kdl::schema::State::IN_GAME;
                }
            }

            if state.world.is_some() && state.screen.is_pause {
                mapped |= backend_kdl::schema::State::PAUSED;
            }

            if state.world.is_none() {
                mapped |= backend_kdl::schema::State::NO_WORLD;
            }

            mapped
        });

        self.config.set_game_state(mapped, Instant::now());
        self.schedule_wakeup(self.config.next_wakeup())?;
        self.finish_config_event()
    }

    pub(crate) fn handle_image_load_event(&mut self, msg: &LoadImageResult) {
        if let Err(err) = self.host.presenter.handle_image_load_event(msg) {
            error!(?err, ?msg, "error loading image from event");
        }

        self.host.dirty = true;
        if let Err(err) = self.redraw() {
            error!(?err, "failed to redraw after image load event");
        }
        let _ = self.guest.display.flush_clients();
        let _ = self.host.connection.flush();
    }

    /// Presents a new host frame if it is needed
    pub(crate) fn redraw(&mut self) -> Result<(), SpyglassError> {
        if self.guest.take_dirty() {
            self.host.dirty = true;
        }

        if !self.host.wants_frame() {
            return Ok(());
        }

        let egui_data = self.config.tick();

        let guest_texture = self.guest.surface_textures(
            &mut self.host.presenter.renderer,
            self.config.get_windows(),
            self.host_size,
        )?;

        match self.mode {
            AppMode::Playing => {
                self.host
                    .present(self.config.objects(), &guest_texture, &egui_data);
            }
            AppMode::VisualEdit => {
                let mut outcome = EditorOutcome::Continue;
                let objects = self.config.objects().to_vec();
                self.host.present_visual_edit(
                    &objects,
                    &guest_texture,
                    |ui, preview, preview_size| {
                        outcome =
                            self.visual_editor
                                .draw(ui, (preview, preview_size), &self.config);
                    },
                );

                match outcome {
                    EditorOutcome::SetPreview { doc, layer } => {
                        self.host.dirty = true;
                        self.config.preview(doc, layer);
                        self.apply_config_changes()?;
                    }
                    EditorOutcome::Commit(config_doc) => {
                        self.mode = AppMode::Playing;
                        self.host.dirty = true;
                        self.config.commit_doc(config_doc)?;
                        self.apply_config_changes()?;
                    }
                    EditorOutcome::Quit => {
                        self.mode = AppMode::Playing;
                        self.host.dirty = true;
                        self.config.clear_preview()?;
                        self.apply_config_changes()?;
                    }
                    EditorOutcome::Continue => {}
                }
            }
        }

        Ok(())
    }

    fn sync_windows(&mut self) {
        self.guest.apply_window_states(self.config.get_windows());
    }

    /// Re-apply the configured resolution override to the guest if it changed.
    fn sync_resolution(&mut self) {
        let resolution_override = self.config.get_resolution_override();
        if resolution_override == self.resolution_override {
            return;
        }

        self.resolution_override = resolution_override;

        match resolution_override {
            Some(size) => self.guest.handle(HostEvent::Configure {
                size,
                states: self.host.window.pending_states.clone(),
            }),
            // the configured resolution went away, we fall back to the host's size again.
            None if let Some(size) = self.host_size => {
                self.guest.handle(HostEvent::Configure {
                    size,
                    states: self.host.window.pending_states.clone(),
                });
            }
            _ => {}
        }
    }

    pub fn set_minecraft_pid(
        &mut self,
        pid: u32,
        handle: &LoopHandle<Self>,
    ) -> Result<(), SpyglassError> {
        self.minecraft_pid = Some(pid);

        self.hermes_watcher = HermesWatcher::new(pid, handle)?;

        Ok(())
    }

    /// Re-apply the configured cursor shape
    fn sync_cursor_shape(&mut self) -> Result<(), SpyglassError> {
        self.host.set_cursor_config(self.config.get_cursor())?;

        Ok(())
    }

    fn drain_pending_spawns(&mut self) {
        if let Some(ref display_name) = self.xserver_name
            && let Some(ref socket) = self.socket_name
            && self.guest.has_main()
        {
            for (command, args, key) in self.config.take_pending_spawns() {
                self.process_manager
                    .spawn(command, args, key, socket, display_name);
            }
        }
    }

    fn apply_config_changes(&mut self) -> Result<(), SpyglassError> {
        self.drain_pending_spawns();

        if !self.config.take_dirty() {
            return Ok(());
        }

        self.sync_resolution();
        self.sync_windows();

        let bg = self.config.get_background();
        if bg != self.last_background {
            self.last_background = bg;
            self.host.set_bg(bg);
        }

        let repeat = self.config.get_repeat_values();
        if repeat != self.last_repeat_values {
            self.last_repeat_values = repeat;
            self.guest.set_repeat(&repeat);
        }

        let layout = self.config.get_layout();
        if layout != self.last_layout {
            let keymap = self
                .config
                .xkb_state
                .lock()
                .unwrap()
                .apply_layout(&layout)?;
            self.last_layout = layout;
            if let Some(keymap_str) = keymap {
                self.config.rebuild_bindings()?;
                self.guest.handle(HostEvent::KeyboardKeymap(keymap_str));
            }
        }

        let images = self.config.image_paths();
        if images != self.last_images {
            self.last_images.clone_from(&images);
            self.image_loader_sender
                .send(ImageLoaderMsg::Cmd(LoadImagesRequest::SetImages(images)))?;
        }

        if self.config.take_visual_dirty() || self.config.debug_enabled() {
            self.host.dirty = true;
        }

        if let Err(err) = self.sync_cursor_shape() {
            error!(
                ?err,
                "failed to apply cursor config; keeping previous cursor"
            );
        }

        Ok(())
    }

    fn press_remapped_input(&mut self, source: &PlainBinding, remap: &PlainBinding, time: u32) {
        trace!(?source, ?remap, "applying remap");

        if is_pointer_button(remap.evdev_key) {
            self.guest.handle(HostEvent::PointerButton {
                button: remap.evdev_key,
                time,
                state: ButtonState::Pressed,
            });
            self.remap_holds.insert(
                source.evdev_key,
                RemapHold {
                    dst: remap.evdev_key,
                    synthesised: Vec::new(),
                },
            );
            return;
        }

        let held_modifiers = self.config.xkb_state.lock().unwrap().held_modifiers();
        // modifiers the host holds are left alone, so we use a bitmask operation to clear the held
        // keys
        let synth_modifiers =
            held_modifiers.map_or(remap.modifiers, |held| remap.modifiers & !held);

        debug!(
            source = ?source,
            lookup = ?remap,
            ?held_modifiers,
            ?synth_modifiers,
            "dispatching remapped key press"
        );

        let mut synthesised = Vec::new();
        for (mods, keycode) in MODIFIER_KEYS {
            if synth_modifiers.contains(mods) {
                debug!(key = keycode, "remap -> guest key pressed");
                self.guest.handle(HostEvent::KeyboardKey {
                    key: keycode,
                    state: KeyState::Pressed,
                    time,
                });
                synthesised.push(keycode);
            }
        }

        self.guest.handle(HostEvent::KeyboardKey {
            key: remap.evdev_key,
            state: KeyState::Pressed,
            time,
        });

        self.remap_holds.insert(
            source.evdev_key,
            RemapHold {
                dst: remap.evdev_key,
                synthesised,
            },
        );
    }

    fn release_remap_hold(&mut self, code: u32, time: u32) -> bool {
        let Some(hold) = self.remap_holds.remove(&code) else {
            return false;
        };

        if is_pointer_button(hold.dst) {
            self.guest.handle(HostEvent::PointerButton {
                button: hold.dst,
                time,
                state: ButtonState::Released,
            });
            return true;
        }

        self.guest.handle(HostEvent::KeyboardKey {
            key: hold.dst,
            state: KeyState::Released,
            time,
        });

        for keycode in hold.synthesised {
            // another held remap may still be using the same modifier key
            if !self
                .remap_holds
                .values()
                .any(|active| active.synthesised.contains(&keycode))
            {
                self.guest.handle(HostEvent::KeyboardKey {
                    key: keycode,
                    state: KeyState::Released,
                    time,
                });
            }
        }

        true
    }

    fn handle_action_and_held(
        &mut self,
        code: u32,
        pressed: bool,
        now: Instant,
    ) -> Result<bool, SpyglassError> {
        let consumed = if pressed {
            let binding = {
                let xkb = self.config.xkb_state.lock().unwrap();
                xkb.event_binding(code)
            };

            if let Some(binding) = binding
                && let Some(action_id) = self.config.lookup_action(&binding)
            {
                let dispposition = self.config.on_action_pressed(action_id, now);
                self.schedule_wakeup(self.config.next_wakeup())?;

                self.active_actions.insert(code, (action_id, dispposition));
                dispposition == Disposition::Consume
            } else {
                false
            }
        } else {
            self.active_actions
                .remove(&code)
                .is_some_and(|(_, disp)| disp == Disposition::Consume)
        };

        self.config.set_key_held(code, pressed);

        Ok(consumed)
    }

    fn handle_pointer_button(
        &mut self,
        time: u32,
        button: u32,
        state: ButtonState,
        pointer_locked: bool,
        now: Instant,
    ) -> Result<(), SpyglassError> {
        let pressed = match state {
            ButtonState::Pressed => true,
            ButtonState::Released => false,
            _ => return Ok(()),
        };

        if pressed && !pointer_locked && self.host.presenter.egui_context.wants_pointer_input() {
            self.egui_swallowed.insert(button);
            return Ok(());
        }
        if !pressed && self.egui_swallowed.remove(&button) {
            return Ok(());
        }

        if self.handle_action_and_held(button, pressed, now)? {
            self.apply_config_changes()?;
            return Ok(());
        }
        self.apply_config_changes()?;

        if !pressed && self.release_remap_hold(button, time) {
            self.pointer_frame_forwarded = true;
            return Ok(());
        }

        if pressed {
            let binding = {
                let xkb = self.config.xkb_state.lock().unwrap();
                xkb.event_binding(button)
            };
            if let Some(binding) = binding
                && let Some(remap) = self.config.lookup_remap(&binding).cloned()
            {
                self.press_remapped_input(&binding, &remap, time);
                if is_pointer_button(remap.evdev_key) {
                    self.pointer_frame_forwarded = true;
                }
                return Ok(());
            }
        }

        self.pointer_frame_forwarded = true;
        self.guest.handle(HostEvent::PointerButton {
            time,
            button,
            state,
        });
        Ok(())
    }

    fn handle_keyboard_key(
        &mut self,
        key: u32,
        state: KeyState,
        time: u32,
        pointer_locked: bool,
        now: Instant,
    ) -> Result<(), SpyglassError> {
        let pressed = match state {
            KeyState::Pressed => true,
            KeyState::Released => false,
            _ => return Ok(()),
        };

        if pressed && !pointer_locked && self.host.presenter.egui_context.wants_keyboard_input() {
            self.egui_swallowed.insert(key);
            return Ok(());
        }
        if !pressed && self.egui_swallowed.remove(&key) {
            return Ok(());
        }

        if self.handle_action_and_held(key, pressed, now)? {
            self.apply_config_changes()?;
            return Ok(());
        }
        self.apply_config_changes()?;

        self.guest.mirror_x11_key(key, state);

        if !pressed && self.release_remap_hold(key, time) {
            return Ok(());
        }

        if pressed && self.guest.focused_is_minecraft() {
            let binding = {
                let xkb = self.config.xkb_state.lock().unwrap();
                xkb.event_binding(key)
            };
            if let Some(binding) = binding
                && let Some(remap) = self.config.lookup_remap(&binding).cloned()
            {
                self.press_remapped_input(&binding, &remap, time);
                return Ok(());
            }
        }

        // a real key press supersedes any synthesised key with the same keycode: the
        // host's own release event then owns clearing it
        if pressed {
            trace!(key, "plain-forwarding key press");
            for hold in self.remap_holds.values_mut() {
                let before = hold.synthesised.len();
                hold.synthesised.retain(|&synthetic| synthetic != key);
                if hold.synthesised.len() != before {
                    trace!(key, "real key press supersedes synthesised modifier");
                }
            }
        }

        self.guest
            .handle(HostEvent::KeyboardKey { key, state, time });
        Ok(())
    }

    fn handle_keyboard_leave(&mut self) {
        let keyboard_holds: Vec<u32> = self
            .remap_holds
            .keys()
            .copied()
            .filter(|&src| !is_pointer_button(src))
            .collect();

        for code in keyboard_holds {
            self.release_remap_hold(code, 0);
        }

        self.active_actions
            .retain(|&code, _| is_pointer_button(code));
        self.egui_swallowed.retain(|&code| is_pointer_button(code));
        self.config.clear_keyboard_held();
        self.guest.handle(HostEvent::KeyboardLeave);
    }

    fn is_open_editor_key(key: u32, state: KeyState, held: Modifiers) -> bool {
        state == KeyState::Pressed && key == input_event_codes::KEY_I!() && held == Modifiers::CTRL
    }

    #[expect(clippy::too_many_lines)]
    pub(crate) fn pump(&mut self) -> Result<(), SpyglassError> {
        let now = Instant::now();
        let held = self.config.xkb_state.lock().unwrap().held_modifiers();

        for (ev, pointer_locked) in self.host.drain_events() {
            match (self.mode, ev) {
                (AppMode::VisualEdit, HostEvent::KeyboardKey { key, state, .. })
                    if let Some(mods) = held
                        && Self::is_open_editor_key(key, state, mods) =>
                {
                    self.set_mode(AppMode::Playing);
                    self.config.clear_preview()?;
                    self.apply_config_changes()?;
                }
                (AppMode::Playing, HostEvent::KeyboardKey { key, state, .. })
                    if let Some(mods) = held
                        && Self::is_open_editor_key(key, state, mods) =>
                {
                    self.set_mode(AppMode::VisualEdit);
                    self.visual_editor.enter(&mut self.config);
                    self.apply_config_changes()?;
                }
                // configure always handled regardless of mode
                (_, HostEvent::Configure { size, states }) => {
                    self.host_size = Some(size);
                    self.guest.set_host_size(size);
                    self.config.set_canvas_size(size);

                    // a scale in the reconfigure change can affect the cursor size selection
                    if let Err(err) = self.sync_cursor_shape() {
                        error!(?err, "failed to apply cursor config on configure");
                    }

                    let resolution_override = self.config.get_resolution_override();
                    self.resolution_override = resolution_override;

                    // `states` is moved here, so no clone is needed
                    self.guest.handle(HostEvent::Configure {
                        size: resolution_override.unwrap_or(size),
                        states,
                    });
                }
                (_, ev @ HostEvent::KeyboardKeymap(_)) => {
                    self.config.rebuild_bindings()?;
                    self.guest.handle(ev);
                }
                // events always handled regardless of mode
                (
                    _,
                    ev @ (HostEvent::Output(..)
                    | HostEvent::Close
                    | HostEvent::RepeatInfo { .. }
                    | HostEvent::ClipboardClear
                    | HostEvent::ClipboardSend { .. }
                    | HostEvent::ClipboardSelection { .. }),
                ) => {
                    self.guest.handle(ev);
                }
                (
                    AppMode::Playing,
                    HostEvent::PointerButton {
                        time,
                        button,
                        state,
                    },
                ) => {
                    self.handle_pointer_button(time, button, state, pointer_locked, now)?;
                }
                (AppMode::Playing, HostEvent::KeyboardKey { key, state, time }) => {
                    self.handle_keyboard_key(key, state, time, pointer_locked, now)?;
                }
                (AppMode::Playing, ev @ HostEvent::PointerUnlocked) => {
                    self.ui_active = true;
                    self.motion_scaler.reset();
                    self.guest.handle(ev);
                }
                (AppMode::Playing, ev @ HostEvent::PointerLocked) => {
                    self.ui_active = false;
                    self.guest.handle(ev);
                }
                (AppMode::Playing, ev @ HostEvent::PointerLeave) => {
                    self.motion_scaler.reset();
                    self.guest.handle(ev);
                }
                (AppMode::Playing, HostEvent::KeyboardLeave) => {
                    self.handle_keyboard_leave();
                }
                (AppMode::Playing, HostEvent::PointerFrame) => {
                    let had_forwarded = std::mem::take(&mut self.pointer_frame_forwarded);

                    if had_forwarded
                        || pointer_locked
                        || !self.host.presenter.egui_context.wants_pointer_input()
                    {
                        self.guest.handle(HostEvent::PointerFrame);
                    }
                }
                (AppMode::Playing, ev)
                    if ev.is_pointer_input()
                        && !pointer_locked
                        && self.host.presenter.egui_context.wants_pointer_input() => {}
                (
                    AppMode::Playing,
                    HostEvent::PointerRelativeMotion {
                        delta,
                        delta_unaccel,
                        time,
                    },
                ) => {
                    let sens = self.config.get_sensitivity();
                    if let Some((delta, delta_unaccel)) =
                        self.motion_scaler.scale(delta, delta_unaccel, sens)
                    {
                        self.guest.handle(HostEvent::PointerRelativeMotion {
                            delta,
                            delta_unaccel,
                            time,
                        });
                    }
                }
                (AppMode::Playing, ev) => {
                    if ev.is_pointer_input() {
                        self.pointer_frame_forwarded = true;
                    }

                    self.guest.handle(ev);
                }
                // ignore other events in visual edit mode...
                (AppMode::VisualEdit, _) => {}
            }
        }

        self.guest.sync_xwayland_clipboard();

        if self.guest.has_main() && self.host.is_created() {
            self.host.show();
        }

        for req in self.guest.drain_requests() {
            if matches!(self.mode, AppMode::VisualEdit)
                && matches!(req, GuestRequest::PointerLock { is_locked: true })
            {
                continue;
            }
            self.host.apply(req);
        }

        self.host.flush_pending_unlock();

        for event in std::mem::take(&mut self.guest.window_events) {
            self.config.handle_window_event(event);
        }

        self.apply_config_changes()?;

        let redraw_result = self.redraw();
        let _ = self.guest.display.flush_clients();
        let _ = self.host.connection.flush();

        redraw_result
    }
}

impl HostEvent {
    const fn is_pointer_input(&self) -> bool {
        matches!(
            self,
            Self::PointerFrame
                | Self::PointerAxis { .. }
                | Self::PointerEnter { .. }
                | Self::PointerMotion { .. }
                | Self::PointerAxisStop { .. }
                | Self::PointerAxisSource { .. }
                | Self::PointerRelativeMotion { .. }
                | Self::PointerAxisRelativeDirection { .. }
        )
    }
}
