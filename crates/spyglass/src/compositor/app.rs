use std::{ffi::OsString, os::unix::net::UnixStream, path::PathBuf, sync::Arc, time::Duration};

use calloop::{
    Interest, LoopHandle, Mode, PostAction,
    generic::Generic,
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use rustix::net::sockopt::socket_peercred;
use smithay::{
    reexports::wayland_server::Display,
    utils::{Logical, Physical, Point, Rectangle, Size},
    wayland::{compositor::CompositorClientState, socket::ListeningSocketSource},
};
use tracing::{error, trace};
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
    },
    config::{ConfigEngine, spyglass::config::types::Disposition},
    error::SpyglassError,
};

const ANIMATION_TICK: Duration = Duration::from_millis(33);

/// mirror source and destination
pub type Mirror = (Rectangle<u32, Logical>, Rectangle<u32, Logical>);

#[derive(Clone, Debug)]
pub struct Image {
    pub path: PathBuf,
    pub dst: Rectangle<i32, Physical>,
}

/// host -> guest events (outer window -> minecraft)
pub enum HostEvent {
    /// Host window resized
    Resize(Size<i32, Logical>),
    /// Changed output
    Output(OutputInfo),
    State(Vec<State>),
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

    PointerEnter {
        surface_x: f64,
        surface_y: f64,
        host_size: Option<Size<i32, Logical>>,
    },
    PointerLeave,
    PointerMotion {
        time: u32,
        surface_x: f64,
        surface_y: f64,
        host_size: Option<Size<i32, Logical>>,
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
}

/// guest -> host requests (minecraft -> outer window)
#[derive(Debug, Clone, Copy)]
pub enum GuestRequest {
    PointerLock {
        is_locked: bool,
    },
    PointerWarp {
        guest_local: Point<f64, Logical>,
        guest_size: Size<i32, Logical>,
    },
}

pub struct App {
    pub(crate) host: Host,
    pub(crate) guest: Guest,
    pub(crate) config: ConfigEngine,

    pub(crate) ui_active: bool,

    /// last size of the host window, before any config resolution override
    pub(crate) host_size: Option<Size<i32, Logical>>,
    /// the config resolution override currently applied to the guest
    pub(crate) resolution_override: Option<Size<i32, Logical>>,
}

impl App {
    #[expect(clippy::unused_self)]
    pub(crate) const fn after_dispatch(&mut self) {}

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
            let data = Arc::new(ServerClient {
                pid,
                compositor_state: CompositorClientState::default(),
            });

            if let Err(err) = state.guest.display.insert_client(client, data) {
                error!("failed to insert wayland client: {err}");
            }
        })?;

        handle.insert_source(Timer::immediate(), |_, (), app: &mut Self| {
            app.host.dirty = true;

            if let Err(err) = app.redraw() {
                error!(?err, "failed to present animation frame");
            }

            TimeoutAction::ToDuration(ANIMATION_TICK)
        })?;

        Ok(socket_name)
    }

    /// Presents a new host frame if it is needed
    fn redraw(&mut self) -> Result<(), SpyglassError> {
        if self.guest.take_dirty() {
            self.host.dirty = true;
        }

        if !self.host.wants_frame() {
            return Ok(());
        }

        let guest = &mut self.guest;
        let imgui_data = self.config.tick()?;

        self.host.present(
            &self.config.mirrors,
            &self.config.images,
            |r, t| guest.render(r, t),
            &imgui_data,
        );
        self.guest.send_frames();

        Ok(())
    }

    /// Re-apply the configured resolution override to the guest if it changed.
    fn sync_resolution(&mut self) -> Result<(), SpyglassError> {
        let resolution_override = self.config.get_resolution()?;
        if resolution_override == self.resolution_override {
            return Ok(());
        }

        self.resolution_override = resolution_override;

        match resolution_override {
            Some(size) => self.guest.handle(HostEvent::Resize(size)),
            // the configured resolution went away, we fall back to the host's size again.
            None if let Some(size) = self.host_size => {
                self.guest.handle(HostEvent::Resize(size));
            }
            _ => {}
        }

        Ok(())
    }

    /// Re-apply the configured cursor shape
    fn sync_cursor_shape(&mut self) -> Result<(), SpyglassError> {
        self.host.set_cursor_shape(self.config.get_cursor_shape()?);

        Ok(())
    }

    /// Re-apply the configured cursor shape
    fn sync_background(&mut self) -> Result<(), SpyglassError> {
        self.host.set_bg(self.config.get_background()?);

        Ok(())
    }

    #[expect(clippy::too_many_lines)]
    pub(crate) fn pump(&mut self) -> Result<(), SpyglassError> {
        for ev in self.host.drain_events() {
            if let HostEvent::Resize(size) = ev {
                self.host_size = Some(size);

                let resolution_override = self.config.get_resolution()?;
                self.resolution_override = resolution_override;

                if let Some(size) = resolution_override {
                    self.guest.handle(HostEvent::Resize(size));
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

                    self.sync_resolution()?;
                    self.sync_background()?;
                    self.sync_cursor_shape()?;

                    if should_consume {
                        continue;
                    }
                }

                if let Some(binding) = binding
                    && let Some(remap) = self.config.lookup_remap(&binding)
                    && let Some(mods_depressed) = self
                        .config
                        .xkb_state
                        .lock()
                        .unwrap()
                        .binding_mods_to_mask(remap)
                {
                    trace!(?binding, ?remap, ?mods_depressed, "applying remap");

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

                    self.guest.handle(HostEvent::KeyboardModifiers {
                        mods_depressed,
                        mods_latched: 0,
                        mods_locked: 0,
                        group: 0,
                    });

                    self.guest.handle(HostEvent::KeyboardKey {
                        key: remap.evdev_key,
                        state: key_state,
                        time,
                    });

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

                    self.sync_resolution()?;
                    self.sync_background()?;
                    self.sync_cursor_shape()?;

                    if should_consume {
                        continue;
                    }
                }

                if let Some(binding) = binding
                    && let Some(remap) = self.config.lookup_remap(&binding)
                {
                    let (target_mods, host_mods) = {
                        let xkb = self.config.xkb_state.lock().unwrap();
                        (xkb.binding_mods_to_mask(remap), xkb.current_mods())
                    };

                    if let Some(mods_depressed) = target_mods {
                        trace!(?binding, ?remap, ?mods_depressed, "applying remap");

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

                        self.guest.handle(HostEvent::KeyboardModifiers {
                            mods_depressed,
                            mods_latched: 0,
                            mods_locked: 0,
                            group: 0,
                        });

                        self.guest.handle(HostEvent::KeyboardKey {
                            key: remap.evdev_key,
                            state,
                            time,
                        });

                        if let Some((mods_depressed, mods_latched, mods_locked, group)) = host_mods
                        {
                            self.guest.handle(HostEvent::KeyboardModifiers {
                                mods_depressed,
                                mods_latched,
                                mods_locked,
                                group,
                            });
                        }

                        continue;
                    }
                }

                self.guest.handle(ev);
                continue;
            }

            match ev {
                HostEvent::PointerUnlocked => {
                    self.ui_active = true;
                }
                HostEvent::PointerLocked => {
                    self.ui_active = false;
                }
                HostEvent::KeyboardKeymap(_) => {
                    self.config.refresh_waited_actions()?;
                    self.config.refresh_remap_table()?;
                }
                _ => {}
            }

            self.guest.handle(ev);
        }

        for req in self.guest.drain_requests() {
            if let GuestRequest::PointerLock { is_locked } = req {
                self.host.apply(GuestRequest::PointerLock { is_locked });
            }

            self.host.apply(req);
        }

        self.host.flush_pending_unlock();

        // answer pending dmabuf imports by draining them into our own renderer
        self.guest.drain_imports(&mut self.host.presenter.renderer);

        self.redraw()?;

        Ok(())
    }
}
