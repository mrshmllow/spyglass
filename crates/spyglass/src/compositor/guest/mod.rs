use std::time::Instant;

use smithay::{
    backend::renderer::{
        Renderer,
        gles::GlesTexture,
        glow::GlowRenderer,
        utils::{import_surface_tree, on_commit_buffer_handler, with_renderer_surface_state},
    },
    input::pointer::RelativeMotionEvent,
    reexports::wayland_server::Resource,
    wayland::{
        compositor::get_role,
        pointer_constraints::{ConstraintRemove, PointerConstraintsState, with_pointer_constraint},
        pointer_warp::{PointerWarpHandler, PointerWarpManager},
        shell::xdg::{
            XDG_TOPLEVEL_ROLE,
            decoration::{XdgDecorationHandler, XdgDecorationState},
        },
        viewporter::ViewporterState,
    },
};

use smithay::{
    backend::{
        allocator::{dmabuf::Dmabuf, format::FormatSet},
        input::{Axis, AxisRelativeDirection, AxisSource, ButtonState, InputTime, KeyState},
    },
    delegate_dispatch2,
    input::{
        Seat, SeatHandler, SeatState,
        keyboard::{FilterResult, KeyboardHandle, XkbConfig},
        pointer::{AxisFrame, ButtonEvent, MotionEvent, PointerHandle},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::wayland_server::{
        Client, DisplayHandle,
        backend::{ClientData, ClientId, DisconnectReason},
        protocol::{
            wl_buffer::WlBuffer,
            wl_seat::WlSeat,
            wl_shm::Format::{Argb8888, Xrgb8888},
            wl_surface::WlSurface,
        },
    },
    utils::{Logical, Physical, Point, SERIAL_COUNTER, Size, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes,
            with_states,
        },
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::OutputHandler,
        pointer_constraints::PointerConstraintsHandler,
        relative_pointer::RelativePointerManagerState,
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};
use tracing::{debug, error, info, trace, warn};
use wayland_protocols::xdg::shell::server::xdg_toplevel;
use wayland_protocols::xdg::{
    decoration::zv1::server::zxdg_toplevel_decoration_v1,
    shell::client::xdg_toplevel::State as HostToplevelState,
};
use xkbcommon::xkb::Keycode;

use crate::compositor::{
    APP_ID,
    app::{GuestRequest, HostEvent},
    fit::{Fit, retag},
};
use crate::error::SpyglassError;

const KEYCODE_OFFSET: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConfiguredState {
    size: Size<i32, Logical>,
    fullscreen: bool,
    activated: bool,
}

/// the inner guest, minecraf
#[allow(clippy::struct_excessive_bools)]
pub struct Guest {
    pub(crate) display: DisplayHandle,

    output: Output,
    output_mode: Option<Mode>,
    requests: Vec<GuestRequest>,

    size: Size<i32, Logical>,
    refresh: i32,

    start: Instant,

    compositor_state: CompositorState,
    shm_state: ShmState,
    seat_state: SeatState<Self>,
    xdg_shell_state: XdgShellState,
    dmabuf_state: DmabufState,
    #[expect(dead_code)]
    dmabuf_global: Option<DmabufGlobal>,

    #[expect(dead_code)]
    seat: Seat<Self>,
    keyboard_handle: KeyboardHandle<Self>,
    pointer_handle: PointerHandle<Self>,

    axis_frame: Option<AxisFrame>,

    #[expect(dead_code)]
    pointer_constraints_state: PointerConstraintsState,
    #[expect(dead_code)]
    relative_pointer_state: RelativePointerManagerState,
    #[expect(dead_code)]
    pointer_warp_manager: Option<PointerWarpManager>,
    #[expect(dead_code)]
    xdg_decoration_state: XdgDecorationState,
    #[expect(dead_code)]
    viewporter_state: ViewporterState,

    pub buffer: Option<WlBuffer>,

    surface: Option<WlSurface>,
    top_level: Option<ToplevelSurface>,

    dirty: bool,

    is_pointer_over: bool,
    pointer_locked: bool,

    fullscreen: bool,
    activated: bool,

    last_configured: Option<ConfiguredState>,
}

impl Guest {
    pub(crate) fn new(
        display: &DisplayHandle,
        dmabuf_formats: &FormatSet,
        main_device: Option<u64>,
        advertise_pointer_warp: bool,
    ) -> Result<Self, SpyglassError> {
        let mode = Mode {
            size: (1, 1).into(),
            refresh: 0,
        };

        let output = Output::new(
            APP_ID.to_owned(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: APP_ID.to_owned(),
                model: APP_ID.to_owned(),
                serial_number: String::new(),
            },
        );
        output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(smithay::output::Scale::Integer(1)),
            Some((0, 0).into()),
        );
        output.set_preferred(mode);
        output.create_global::<Self>(display);

        let shm_state = ShmState::new::<Self>(display, [Argb8888, Xrgb8888]);
        let mut seat_state = SeatState::new();
        let xdg_shell_state = XdgShellState::new::<Self>(display);

        let mut dmabuf_state = DmabufState::new();
        let dmabuf_global = if dmabuf_formats.indexset().is_empty() {
            warn!(
                "no dmabuf formats available from the host renderer, clients will fall back to shm"
            );
            None
        } else {
            let feedback =
                // default the device to 0 if unknown
                DmabufFeedbackBuilder::new(main_device.unwrap_or(0) as _, dmabuf_formats.iter().copied())
                    .build()
                    .map_err(SpyglassError::DmabufFeedbackError)?;

            Some(dmabuf_state.create_global_with_default_feedback::<Self>(display, &feedback))
        };

        let mut seat = seat_state.new_wl_seat(display, APP_ID);

        let keyboard_handle = seat.add_keyboard(XkbConfig::default(), 200, 50)?;
        let pointer_handle = seat.add_pointer();

        // advertised so clients (minecraft) can lock the pointer for mouselook
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(display);
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(display);

        let pointer_warp_manager = if advertise_pointer_warp {
            Some(PointerWarpManager::new::<Self>(display))
        } else {
            None
        };

        Ok(Self {
            xdg_decoration_state: XdgDecorationState::new::<Self>(display),
            viewporter_state: ViewporterState::new::<Self>(display),
            display: display.clone(),
            requests: Vec::new(),
            output,
            output_mode: None,
            refresh: 0,
            start: Instant::now(),
            size: Size::new(1, 1),
            compositor_state: CompositorState::new::<Self>(display),
            xdg_shell_state,
            seat_state,
            shm_state,
            buffer: None,
            surface: None,
            top_level: None,
            dmabuf_state,
            dmabuf_global,
            dirty: false,
            seat,
            keyboard_handle,
            pointer_handle,
            axis_frame: None,
            pointer_constraints_state,
            relative_pointer_state,
            is_pointer_over: false,
            pointer_locked: false,
            pointer_warp_manager,
            fullscreen: false,
            activated: false,
            last_configured: None,
        })
    }

    fn apply_mode(&self) {
        let base = self.output_mode.unwrap_or_else(|| Mode {
            size: Size::<i32, Physical>::from((self.size.w, self.size.h)),
            refresh: self.refresh,
        });

        let mode = Mode {
            size: Size::from((base.size.w.max(self.size.w), base.size.h.max(self.size.h))),
            refresh: base.refresh,
        };

        self.output
            .change_current_state(Some(mode), None, None, None);
        self.output.set_preferred(mode);
    }

    /// Maps a host-window-local point into guest coordinates.
    fn host_to_guest_point(
        &self,
        point: Point<f64, Physical>,
        host_size: Option<Size<i32, Physical>>,
    ) -> Option<Point<f64, Logical>> {
        let p = match host_size {
            Some(host_size) => Fit::centered(host_size, retag(self.size)).host_to_guest(point)?,
            None => point,
        };

        Some(Point::new(p.x, p.y))
    }

    #[expect(clippy::too_many_lines)]
    pub(crate) fn handle(&mut self, ev: HostEvent) {
        match ev {
            HostEvent::Configure { size, states } => {
                trace!(?size, ?states, "got configure");

                self.size = retag(size);

                if let Some(states) = states {
                    self.fullscreen = states.contains(&HostToplevelState::Fullscreen);
                    self.activated = states.contains(&HostToplevelState::Activated);
                }

                self.apply_mode();
                self.configure_top_level();
            }
            HostEvent::Output(info) => {
                if let Some(mode) = info.mode {
                    if mode.refresh > 0 {
                        self.refresh = mode.refresh;
                    }
                    if mode.size.w > 0 && mode.size.h > 0 {
                        self.output_mode = Some(mode);
                    }
                }

                debug!(info = ?info, "got new output info");

                self.apply_mode();
            }
            HostEvent::Close => {
                self.send_xdg_close();
            }
            HostEvent::KeyboardKey { key, state, time } => {
                let keycode = Keycode::new(key + KEYCODE_OFFSET);

                debug!(key, ?state, "guest receives key");

                let serial = SERIAL_COUNTER.next_serial();

                let keystate = match state {
                    wayland_client::protocol::wl_keyboard::KeyState::Released => KeyState::Released,
                    wayland_client::protocol::wl_keyboard::KeyState::Pressed => KeyState::Pressed,
                    _ => {
                        todo!()
                    }
                };

                self.keyboard_handle.clone().input(
                    self,
                    keycode,
                    keystate,
                    serial,
                    InputTime::from_millis(time),
                    |_a, _b, _c| FilterResult::<()>::Forward,
                );
            }
            HostEvent::KeyboardKeymap(keymap) => {
                if let Err(err) = self
                    .keyboard_handle
                    .clone()
                    .set_keymap_from_string(self, keymap)
                {
                    error!(?err, "failed to set keymap");
                }
            }
            HostEvent::PointerLocked => {
                let Some(surface) = self.surface.clone() else {
                    return;
                };

                self.activate_pointer_constraint(&surface);
            }
            HostEvent::KeyboardModifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } => {
                debug!(
                    mods_depressed,
                    mods_latched, mods_locked, group, "guest receives modifiers"
                );

                self.keyboard_handle
                    .clone()
                    .with_xkb_state(self, |mut ctx| {
                        ctx.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group);
                    });
            }
            HostEvent::PointerEnter { pos, host_size } => {
                self.is_pointer_over = true;

                let Some(surface) = self.surface.clone() else {
                    return;
                };

                if let Some(location) = self.host_to_guest_point(pos, host_size) {
                    let serial = SERIAL_COUNTER.next_serial();

                    self.pointer_handle.clone().motion(
                        self,
                        Some((surface.clone(), Point::<f64, Logical>::from((0.0, 0.0)))),
                        &MotionEvent {
                            location,
                            serial,
                            time: InputTime::now(),
                        },
                    );
                }

                // a pending constraint (created while the pointer was elsewhere)
                // becomes active as soon as the pointer enters the surface
                self.activate_pointer_constraint(&surface);
            }
            HostEvent::PointerLeave => {
                self.is_pointer_over = false;

                let serial = SERIAL_COUNTER.next_serial();
                self.pointer_handle.clone().motion(
                    self,
                    None,
                    &MotionEvent {
                        location: Point::<f64, Logical>::new(0.0, 0.0),
                        serial,
                        time: InputTime::now(),
                    },
                );
            }
            HostEvent::PointerMotion {
                time,
                pos,
                host_size,
            } => {
                if self.pointer_locked {
                    return;
                }

                let Some(location) = self.host_to_guest_point(pos, host_size) else {
                    return;
                };

                let serial = SERIAL_COUNTER.next_serial();

                self.pointer_handle.clone().motion(
                    self,
                    self.surface
                        .clone()
                        .map(|x| (x, Point::<f64, Logical>::from((0.0, 0.0)))),
                    &MotionEvent {
                        location,
                        serial,
                        time: InputTime::from_millis(time),
                    },
                );
            }
            HostEvent::PointerButton {
                time,
                button,
                state,
            } => {
                let serial = SERIAL_COUNTER.next_serial();
                let state = match state {
                    wayland_client::protocol::wl_pointer::ButtonState::Released => {
                        ButtonState::Released
                    }
                    wayland_client::protocol::wl_pointer::ButtonState::Pressed => {
                        ButtonState::Pressed
                    }
                    _ => todo!(),
                };

                self.pointer_handle.clone().button(
                    self,
                    &ButtonEvent {
                        serial,
                        time: InputTime::from_millis(time),
                        button,
                        state,
                    },
                );
            }
            HostEvent::PointerAxis {
                value,
                axis,
                time,
                steps,
            } => {
                let Some(axis) = wayland_client_axis_to_smithay_axis(axis) else {
                    return;
                };
                let frame = self
                    .axis_frame
                    .get_or_insert_with(|| AxisFrame::new(InputTime::from_millis(time)));

                if value != 0.0 || steps.is_none() {
                    *frame = frame.value(axis, value);
                }

                if let Some(steps) = steps {
                    *frame = frame.v120(axis, steps);
                }
            }
            HostEvent::PointerAxisSource { axis_source } => {
                let Some(frame) = self.axis_frame.as_mut() else {
                    return;
                };

                *frame = frame.source(match axis_source {
                    wayland_client::protocol::wl_pointer::AxisSource::Wheel => AxisSource::Wheel,
                    wayland_client::protocol::wl_pointer::AxisSource::Finger => AxisSource::Finger,
                    wayland_client::protocol::wl_pointer::AxisSource::Continuous => {
                        AxisSource::Continuous
                    }
                    wayland_client::protocol::wl_pointer::AxisSource::WheelTilt => {
                        AxisSource::WheelTilt
                    }
                    _ => return,
                });
            }
            HostEvent::PointerAxisRelativeDirection { axis, direction } => {
                let direction = match direction {
                    wayland_client::protocol::wl_pointer::AxisRelativeDirection::Identical => {
                        AxisRelativeDirection::Identical
                    }
                    wayland_client::protocol::wl_pointer::AxisRelativeDirection::Inverted => {
                        AxisRelativeDirection::Inverted
                    }
                    _ => return,
                };
                let Some(axis) = wayland_client_axis_to_smithay_axis(axis) else {
                    return;
                };

                if let Some(frame) = self.axis_frame.as_mut() {
                    *frame = frame.relative_direction(axis, direction);
                }
            }
            HostEvent::PointerAxisStop { time, axis } => {
                let Some(axis) = wayland_client_axis_to_smithay_axis(axis) else {
                    return;
                };
                let frame = self
                    .axis_frame
                    .get_or_insert_with(|| AxisFrame::new(InputTime::from_millis(time)));

                *frame = frame.stop(axis);
            }
            HostEvent::PointerFrame => {
                let pointer_handle = self.pointer_handle.clone();

                if let Some(frame) = self.axis_frame.take() {
                    pointer_handle.axis(self, frame);
                }

                pointer_handle.frame(self);
            }
            HostEvent::PointerRelativeMotion {
                delta,
                delta_unaccel,
                time,
            } => {
                let pointer_handle = self.pointer_handle.clone();

                let focus = self
                    .surface
                    .clone()
                    .map(|s| (s, Point::<f64, Logical>::new(0.0, 0.0)));

                pointer_handle.relative_motion(
                    self,
                    focus,
                    &RelativeMotionEvent {
                        delta,
                        delta_unaccel,
                        time: InputTime::from_micros(time),
                    },
                );
            }
            HostEvent::PointerUnlocked => {
                self.pointer_locked = false;

                if let Some(surface) = self.surface.clone() {
                    self.deactivate_pointer_constraint(&surface);
                }
            }
            HostEvent::KeyboardEnter { .. } => {}
        }
    }

    pub(crate) fn drain_requests(&mut self) -> Vec<GuestRequest> {
        std::mem::take(&mut self.requests)
    }

    pub(crate) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn surface_texture(
        &self,
        renderer: &mut GlowRenderer,
    ) -> Result<Option<GlesTexture>, SpyglassError> {
        let Some(ref surface) = self.surface else {
            return Ok(None);
        };

        import_surface_tree(renderer, surface)?;

        let id = renderer.context_id();

        Ok(
            with_renderer_surface_state(surface, |s| s.texture::<GlesTexture>(id).cloned())
                .flatten(),
        )
    }

    pub(crate) fn send_frames(&self) {
        let time = u32::try_from(self.start.elapsed().as_millis()).unwrap_or(u32::MAX);
        let Some(surface) = self.surface.as_ref() else {
            return;
        };

        // drain frame callbacks
        let callbacks = with_states(surface, |states| {
            let mut cached = states.cached_state.get::<SurfaceAttributes>();
            std::mem::take(&mut cached.current().frame_callbacks)
        });

        for callback in callbacks {
            // mark callback as completed
            callback.done(time);
        }
    }

    fn send_xdg_close(&self) {
        let Some(ref top_level) = self.top_level else {
            return;
        };

        top_level.send_close();
    }

    fn configure_top_level(&mut self) {
        let Some(ref top_level) = self.top_level else {
            return;
        };

        let current = ConfiguredState {
            size: self.size,
            fullscreen: self.fullscreen,
            activated: self.activated,
        };

        // dont reconfigure over and over
        if self.last_configured == Some(current) {
            return;
        }

        top_level.with_pending_state(|state| {
            state.size = Some(current.size);

            if current.fullscreen {
                state.states.set(xdg_toplevel::State::Fullscreen);
                state.states.unset(xdg_toplevel::State::Maximized);
            } else {
                state.states.unset(xdg_toplevel::State::Fullscreen);
                state.states.set(xdg_toplevel::State::Maximized);
            }

            if current.activated {
                state.states.set(xdg_toplevel::State::Activated);
            } else {
                state.states.unset(xdg_toplevel::State::Activated);
            }
        });
        top_level.send_configure();

        self.last_configured = Some(current);
    }

    fn activate_pointer_constraint(&mut self, surface: &WlSurface) {
        if !self.is_pointer_over {
            return;
        }

        let mut activated = false;
        with_pointer_constraint(surface, &self.pointer_handle, |constraint| {
            if let Some(constraint) = constraint {
                if constraint.is_active() {
                    return;
                }

                constraint.activate();
                activated = true;
            }
        });

        if activated {
            info!("pointer lock activated");

            self.pointer_locked = true;
            self.requests
                .push(GuestRequest::PointerLock { is_locked: true });
        }
    }

    fn deactivate_pointer_constraint(&self, surface: &WlSurface) {
        with_pointer_constraint(surface, &self.pointer_handle, |constraint| {
            if let Some(constraint) = constraint
                && constraint.is_active()
            {
                constraint.deactivate();
            }
        });
    }
}

impl DmabufHandler for Guest {
    fn dmabuf_state(&mut self) -> &mut smithay::wayland::dmabuf::DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        _dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        if let Err(err) = notifier.successful::<Self>() {
            error!(?err, "failed to mark import as successful");
        }
    }
}

impl ShmHandler for Guest {
    fn shm_state(&self) -> &smithay::wayland::shm::ShmState {
        &self.shm_state
    }
}

impl BufferHandler for Guest {
    fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        if self.buffer.as_ref() == Some(buffer) {
            self.buffer = None;
        }
    }
}

impl PointerConstraintsHandler for Guest {
    fn new_constraint(&mut self, surface: &WlSurface, _pointer: &PointerHandle<Self>) {
        if !self.is_pointer_over {
            return;
        }

        self.activate_pointer_constraint(surface);
    }

    fn remove_constraint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        constraint_remove: ConstraintRemove,
    ) {
        self.pointer_locked = false;
        self.requests
            .push(GuestRequest::PointerLock { is_locked: false });
        info!(?constraint_remove, "guest pointer constraint removed");
    }

    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        self.requests.push(GuestRequest::PointerWarp {
            guest_local: location,
            guest_size: self.size,
        });
    }
}

impl SeatHandler for Guest {
    type TouchFocus = WlSurface;
    type PointerFocus = WlSurface;
    type KeyboardFocus = WlSurface;

    fn seat_state(&mut self) -> &mut smithay::input::SeatState<Self> {
        &mut self.seat_state
    }
}

impl OutputHandler for Guest {}

impl CompositorHandler for Guest {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client
            .get_data::<ServerClient>()
            .expect("all clients are created with `ServerClient` data")
            .compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);

        if get_role(surface) != Some(XDG_TOPLEVEL_ROLE) {
            return;
        }

        if self.surface.as_ref() != Some(surface) {
            if let Some(prev) = self.surface.take() {
                self.output.leave(&prev);
            }

            self.output.enter(surface);
            let serial = SERIAL_COUNTER.next_serial();

            self.keyboard_handle
                .clone()
                .set_focus(self, Some(surface.clone()), serial);
            self.surface = Some(surface.clone());
        }

        self.dirty = true;
    }
}

impl PointerWarpHandler for Guest {
    // only ran if advertise_pointer_warp was passed to new and the manager was allocated
    fn warp_pointer(
        &mut self,
        _surface: WlSurface,
        _pointer: smithay::reexports::wayland_server::protocol::wl_pointer::WlPointer,
        pos: Point<f64, Logical>,
        _serial: smithay::utils::Serial,
    ) {
        self.requests.push(GuestRequest::PointerWarp {
            guest_local: pos,
            guest_size: self.size,
        });
    }
}

impl XdgShellHandler for Guest {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let is_xwayland = self
            .display
            .get_client(surface.wl_surface().id())
            .ok()
            .and_then(|c| c.get_data::<ServerClient>().map(|d| d.is_xwayland))
            .unwrap_or(false);

        info!(top_level = ?surface, ?is_xwayland, "new toplevel");

        self.output.enter(surface.wl_surface());
        self.top_level = Some(surface);
        self.last_configured = None;
        self.configure_top_level();
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
        });

        if let Err(err) = surface.send_configure() {
            warn!(?err, "failed to configure guest popup");
        }
    }

    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, _serial: smithay::utils::Serial) {
        surface.send_popup_done();
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        _positioner: PositionerState,
        token: u32,
    ) {
        surface.send_repositioned(token);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.output.leave(surface.wl_surface());
        if self.surface.as_ref() == Some(surface.wl_surface()) {
            self.surface = None;
        }
        if self.top_level.as_ref() == Some(&surface) {
            self.top_level = None;
        }
        self.last_configured = None;
    }

    fn fullscreen_request(
        &mut self,
        _surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        debug!("guest requested fullscreen");
        // ensure the guest always gets a configure reply even if the host keeps the same state
        self.last_configured = None;
        self.requests.push(GuestRequest::Fullscreen);
    }

    fn unfullscreen_request(&mut self, _surface: ToplevelSurface) {
        debug!("guest requested unfullscreen");
        // ensure the guest always gets a configure reply even if the host keeps the same state
        self.last_configured = None;
        self.requests.push(GuestRequest::UnFullscreen);
    }
}

impl XdgDecorationHandler for Guest {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(zxdg_toplevel_decoration_v1::Mode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn request_mode(
        &mut self,
        toplevel: ToplevelSurface,
        _mode: wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    ) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(zxdg_toplevel_decoration_v1::Mode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(zxdg_toplevel_decoration_v1::Mode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn decoration_destroyed(&mut self, _toplevel: ToplevelSurface) {}
}

pub struct ServerClient {
    pub(crate) pid: Option<i32>,
    pub(crate) compositor_state: CompositorClientState,

    /// set as true if from satellite.rs, and false otherwise
    pub(crate) is_xwayland: bool,
}

impl ClientData for ServerClient {
    fn initialized(&self, id: ClientId) {
        info!(
            ?id,
            pid = self.pid,
            is_xwayland = self.is_xwayland,
            "new connection"
        );
    }

    fn disconnected(&self, id: ClientId, _reason: DisconnectReason) {
        info!(
            ?id,
            pid = self.pid,
            is_xwayland = self.is_xwayland,
            "connection ended"
        );
    }
}

const fn wayland_client_axis_to_smithay_axis(
    axis: wayland_client::protocol::wl_pointer::Axis,
) -> Option<Axis> {
    match axis {
        wayland_client::protocol::wl_pointer::Axis::VerticalScroll => Some(Axis::Vertical),
        wayland_client::protocol::wl_pointer::Axis::HorizontalScroll => Some(Axis::Horizontal),
        _ => None,
    }
}

delegate_dispatch2!(Guest);
