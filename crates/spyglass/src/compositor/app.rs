use std::{
    collections::HashMap,
    ffi::OsString,
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::{Arc, mpsc},
    time::Duration,
};

use backend_kdl::types::Disposition;
use calloop::{
    Interest, LoopHandle, Mode, PostAction,
    generic::Generic,
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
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
        satellite::Satellite,
    },
    config::ConfigEngine,
    error::SpyglassError,
    hermes_watcher::HermesWatcher,
    image_thread::{ImageLoaderMsg, LoadImagesRequest},
    xkb_state::{Modifiers, PlainBinding},
};

pub const SPYGLASS_CLIPBOARD_MIME: &str = "application/x-spyglass-clipboard";
/// cadence of the animation redraw timer, about 30 fps
const ANIMATION_TICK: Duration = Duration::from_millis(33);

/// evdev keycodes used to synthesize destination modifiers as real key events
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
    pub synthesized: Vec<u32>,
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

pub struct App {
    pub(crate) host: Host,
    pub(crate) guest: Guest,
    pub(crate) config: ConfigEngine,

    pub(crate) hermes_watcher: Option<HermesWatcher>,
    pub(crate) minecraft_pid: Option<u32>,

    pub(crate) ui_active: bool,

    /// last size of the host window, before any config resolution override
    pub(crate) host_size: Option<Size<i32, Physical>>,
    /// the config resolution override currently applied to the guest
    pub(crate) resolution_override: Option<Size<i32, Physical>>,

    /// remaps resolved by held keys
    pub(crate) remap_holds: HashMap<u32, RemapHold>,

    pub(crate) image_loader_sender: mpsc::Sender<ImageLoaderMsg>,

    pub(crate) motion_scaler: RelativeMotionScaler,

    pub(crate) satellite: Option<Satellite>,
}

impl App {
    pub(crate) fn after_dispatch(&mut self) {
        if let Some(satellite) = self.satellite.as_mut() {
            satellite.poll_exit();
        }
    }

    pub(crate) fn init(
        &self,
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
        let socket_name = socket.socket_name().to_owned();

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
            let mut wait = app.host.presenter.animation_wait(&app.config.images);

            // a frame switch is due, force dirty state
            if wait.is_zero() || app.host.presenter.is_loading_images().is_some() {
                app.host.dirty = true;

                if let Err(err) = app.redraw() {
                    error!(?err, "failed to redraw in animation timer");
                }

                let _ = app.host.connection.flush();

                // refresh the wait timer based on the new playhead position
                wait = app.host.presenter.animation_wait(&app.config.images);

                // if the window is not mapped yet, re-check at regular cadence instead of spinning.
                if wait.is_zero() {
                    wait = ANIMATION_TICK;
                }
            }

            TimeoutAction::ToDuration(wait)
        })?;

        Ok(socket_name)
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

        let guest_texture = self
            .guest
            .surface_textures(&mut self.host.presenter.renderer, self.config.get_windows())?;

        self.host.present(
            self.config.get_mirrors(),
            self.config.get_images(),
            guest_texture,
            &egui_data,
        );

        Ok(())
    }

    fn sync_windows(&mut self) {
        for (id, state) in self.config.get_windows() {
            if let Some(window) = self.guest.windows.iter_mut().find(|x| x.id == *id) {
                window.set_anchor(Some(state.anchor));
            }
        }
    }

    /// Re-apply the configured resolution override to the guest if it changed.
    fn sync_resolution(&mut self) {
        let resolution_override = self.config.get_resolution();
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

    /// Re-apply the configured cursor shape
    fn sync_background(&mut self) {
        self.host.set_bg(self.config.get_background());
    }

    /// Re-apply the configured repeat
    fn sync_repeat_values(&self) {
        self.guest.set_repeat(&self.config.get_repeat_values());
    }

    fn apply_config_changes(&mut self) -> Result<(), SpyglassError> {
        if !self.config.take_dirty() {
            return Ok(());
        }

        self.sync_resolution();
        self.sync_windows();
        self.sync_background();
        self.sync_repeat_values();
        self.sync_cursor_shape()?;

        self.image_loader_sender
            .send(ImageLoaderMsg::Cmd(LoadImagesRequest::SetImages(
                self.config
                    .get_images()
                    .iter()
                    .map(|x| x.path.clone())
                    .collect(),
            )))?;

        self.host.dirty = true;

        Ok(())
    }

    /// Send a remapped key to the guest.
    ///
    /// We store the held key so we can release the hold correctly once the user stops holding the
    /// source `evdev_key`.
    fn send_remapped_key(
        &mut self,
        source: &PlainBinding,
        remap: &PlainBinding,
        state: KeyState,
        time: u32,
    ) {
        let held_modifiers = self.config.xkb_state.lock().unwrap().held_modifiers();

        // modifiers the host holds are left alone, so we use a bitmask operation to clear the held
        // keys
        let synth_modifiers =
            held_modifiers.map_or(remap.modifiers, |held| remap.modifiers & !held);

        debug!(
            source = ?source,
            lookup = ?remap,
            ?state,
            ?held_modifiers,
            ?synth_modifiers,
            "dispatching remapped key"
        );

        let guest = &mut self.guest;
        let mut key = |key: u32, state: KeyState| {
            debug!(key, ?state, "remap -> guest key");
            guest.handle(HostEvent::KeyboardKey { key, state, time });
        };

        match state {
            KeyState::Pressed => {
                let mut synthesized = Vec::new();
                for (mods, keycode) in MODIFIER_KEYS {
                    if synth_modifiers.contains(mods) {
                        key(keycode, KeyState::Pressed);
                        synthesized.push(keycode);
                    }
                }

                key(remap.evdev_key, state);

                self.remap_holds.insert(
                    source.evdev_key,
                    RemapHold {
                        dst: remap.evdev_key,
                        synthesized,
                    },
                );
            }
            KeyState::Released => {
                // reuse the press-time destination when one was recorded, falling back to
                // the current lookup for releases without a matching press
                let (dst, synthesized) = self
                    .remap_holds
                    .remove(&source.evdev_key)
                    .map_or((remap.evdev_key, Vec::new()), |hold| {
                        (hold.dst, hold.synthesized)
                    });

                key(dst, state);

                for keycode in synthesized {
                    // another held remap may still be using the same modifier key
                    if !self
                        .remap_holds
                        .values()
                        .any(|hold| hold.synthesized.contains(&keycode))
                    {
                        key(keycode, KeyState::Released);
                    }
                }
            }
            _ => key(remap.evdev_key, state),
        }
    }

    #[expect(clippy::too_many_lines)]
    pub(crate) fn pump(&mut self) -> Result<(), SpyglassError> {
        for ev in self.host.drain_events() {
            // egui heats pointer
            if self.host.presenter.egui_context.wants_pointer_input() && ev.is_pointer() {
                continue;
            }

            if let HostEvent::PointerRelativeMotion {
                delta,
                delta_unaccel,
                time,
            } = ev
            {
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
                continue;
            }
            if let HostEvent::Configure { size, ref states } = ev {
                self.host_size = Some(size);

                // a scale in the reconfigure change can affect the cursor size selection
                self.sync_cursor_shape()?;

                let resolution_override = self.config.get_resolution();
                self.resolution_override = resolution_override;

                if let Some(size) = resolution_override {
                    self.guest.handle(HostEvent::Configure {
                        size,
                        states: states.clone(),
                    });
                    continue;
                }
            }
            if let HostEvent::PointerButton {
                time,
                button,
                state,
            } = ev
            {
                let binding = {
                    let xkb = self.config.xkb_state.lock().unwrap();
                    xkb.event_binding(button)
                };

                let key_state = match state {
                    ButtonState::Released => KeyState::Released,
                    ButtonState::Pressed => KeyState::Pressed,
                    _ => continue,
                };

                if let Some(ref binding) = binding
                    && let Some(action_id) = self.config.lookup_action(binding)
                {
                    let should_consume = matches!(
                        self.config.action_callback(*action_id, key_state)?,
                        Disposition::Consume
                    );

                    self.apply_config_changes()?;

                    if should_consume {
                        continue;
                    }
                }

                if let Some(binding) = binding
                    && let Some(remap) = self.config.lookup_remap(&binding)
                {
                    trace!(?binding, ?remap, "applying remap");

                    if (input_event_codes::BTN_MOUSE!()..=input_event_codes::BTN_TASK!())
                        .contains(&remap.evdev_key)
                    {
                        self.guest.handle(HostEvent::PointerButton {
                            button: remap.evdev_key,
                            time,
                            state,
                        });

                        continue;
                    }

                    self.send_remapped_key(&binding, &remap.clone(), key_state, time);
                    continue;
                }
            }

            if let HostEvent::KeyboardKey {
                key, state, time, ..
            } = ev
            {
                let binding = {
                    let xkb = self.config.xkb_state.lock().unwrap();

                    xkb.event_binding(key)
                };

                if let Some(ref binding) = binding
                    && let Some(action_id) = self.config.lookup_action(binding)
                {
                    let should_consume = matches!(
                        self.config.action_callback(*action_id, state)?,
                        Disposition::Consume
                    );

                    self.apply_config_changes()?;

                    if should_consume {
                        continue;
                    }
                }

                self.guest.mirror_x11_key(key, state);

                if let Some(binding) = binding
                    && self.guest.focused_is_minecraft()
                    && let Some(remap) = self.config.lookup_remap(&binding)
                {
                    trace!(?binding, ?remap, "applying remap");

                    if (input_event_codes::BTN_MOUSE!()..=input_event_codes::BTN_TASK!())
                        .contains(&remap.evdev_key)
                    {
                        self.guest.handle(HostEvent::PointerButton {
                            button: remap.evdev_key,
                            state: match state {
                                KeyState::Released => ButtonState::Released,
                                KeyState::Pressed => ButtonState::Pressed,
                                _ => {
                                    continue;
                                }
                            },
                            time,
                        });

                        continue;
                    }

                    self.send_remapped_key(&binding, &remap.clone(), state, time);
                    continue;
                }

                // a real key press supersedes any synthesized key with the same keycode: the
                // host's own release event then owns clearing it
                if let HostEvent::KeyboardKey {
                    key,
                    state: KeyState::Pressed,
                    ..
                } = ev
                {
                    debug!(key, "plain-forwarding key press");
                    for hold in self.remap_holds.values_mut() {
                        let before = hold.synthesized.len();
                        hold.synthesized.retain(|&synthetic| synthetic != key);
                        if hold.synthesized.len() != before {
                            debug!(key, "real key press supersedes synthesized modifier");
                        }
                    }
                }

                self.guest.handle(ev);
                continue;
            }

            match ev {
                HostEvent::PointerUnlocked => {
                    self.ui_active = true;
                    self.motion_scaler.reset();
                }
                HostEvent::PointerLeave => {
                    self.motion_scaler.reset();
                }
                HostEvent::PointerLocked => {
                    self.ui_active = false;
                }
                HostEvent::KeyboardKeymap(_) => {
                    self.config.rebuild_bindings()?;
                }
                _ => {}
            }

            self.guest.handle(ev);
        }

        self.guest.sync_xwayland_clipboard();

        for req in self.guest.drain_requests() {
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
    const fn is_pointer(&self) -> bool {
        matches!(
            self,
            Self::PointerLeave
                | Self::PointerFrame
                | Self::PointerAxis { .. }
                | Self::PointerEnter { .. }
                | Self::PointerMotion { .. }
                | Self::PointerButton { .. }
                | Self::PointerAxisStop { .. }
                | Self::PointerUnlocked
                | Self::PointerAxisSource { .. }
                | Self::PointerRelativeMotion { .. }
                | Self::PointerAxisRelativeDirection { .. }
        )
    }
}
