use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use smithay::{
    backend::renderer::{
        Renderer,
        element::{
            Kind,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
            texture::TextureBuffer,
        },
        gles::GlesTexture,
        glow::GlowRenderer,
        utils::{on_commit_buffer_handler, with_renderer_surface_state},
    },
    input::{
        pointer::{CursorIcon, CursorImageStatus, RelativeMotionEvent},
        tablet::TabletSeatHandler,
    },
    reexports::wayland_server::{Resource, protocol::wl_seat},
    utils::Serial,
    wayland::{
        compositor::get_role,
        cursor_shape::CursorShapeManagerState,
        pointer_constraints::{ConstraintRemove, PointerConstraintsState, with_pointer_constraint},
        pointer_warp::{PointerWarpHandler, PointerWarpManager},
        selection::{
            SelectionHandler, SelectionTarget,
            data_device::{
                DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler,
                clear_data_device_selection, request_data_device_client_selection,
                set_data_device_focus, set_data_device_selection,
            },
            ext_data_control::{self, DataControlState},
        },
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
        pointer::{AxisFrame, ButtonEvent, Focus, GrabStartData, MotionEvent, PointerHandle},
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
use tracing::{debug, error, trace, warn};
use wayland_protocols::xdg::{
    decoration::zv1::server::zxdg_toplevel_decoration_v1,
    shell::client::xdg_toplevel::State as HostToplevelState,
};
use xkbcommon::xkb::Keycode;

use crate::compositor::{
    APP_ID,
    app::{GuestRequest, HostEvent},
    fit::{Fit, retag},
    guest::{
        drag::MoveOverlayGrab,
        window::{GuestRole, GuestWindow},
    },
    x11_bridge::X11Bridge,
};
use crate::config::{GuestWindowEvent, RepeatValues, WindowState};
use crate::error::SpyglassError;

mod drag;
mod window;

const KEYCODE_OFFSET: u32 = 8;
const DEFAULT_REPEAT_RATE: i32 = 50;
const DEFAULT_REPEAT_DELAY: i32 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfiguredState {
    size: Option<Size<i32, Logical>>,
    fullscreen: bool,
    maximised: bool,
    activated: bool,
}

#[derive(Default)]
pub struct OverlayTextures {
    pub main: Option<Vec<WaylandSurfaceRenderElement<GlowRenderer>>>,
    pub main_texture: Option<TextureBuffer<GlesTexture>>,
    /// Visible overlays matched by a configured overlay
    pub overlays: HashMap<u32, Vec<WaylandSurfaceRenderElement<GlowRenderer>>>,
    /// Visible overlays
    pub unmanaged_overlays: Vec<Vec<WaylandSurfaceRenderElement<GlowRenderer>>>,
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
    #[expect(dead_code)]
    cursor_shape_manager: CursorShapeManagerState,

    data_device_state: DataDeviceState,
    data_control_state: ext_data_control::DataControlState,

    pub buffer: Option<WlBuffer>,

    dirty: bool,

    is_pointer_over: bool,
    pointer_locked: bool,
    last_host_size: Option<Size<i32, Physical>>,

    fullscreen: bool,
    activated: bool,
    has_host_configure: bool,

    /// Minecraft
    main: Option<GuestWindow>,
    /// z-ordered back to front
    pub windows: Vec<GuestWindow>,
    pub window_events: Vec<GuestWindowEvent>,

    x11_bridge: Option<X11Bridge>,
    xtest_held: HashSet<u8>,
    xwayland_client: Option<Client>,
    xwayland_clipboard_dirty: bool,

    // repeat rate values that are used as a default
    host_repeat_values: RepeatValues,
}

impl Guest {
    #[expect(clippy::too_many_lines)]
    pub(crate) fn new(
        display: &DisplayHandle,
        dmabuf_formats: &FormatSet,
        main_device: Option<u64>,
        advertise_pointer_warp: bool,
        repeat_values: &RepeatValues,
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

        let keyboard_handle = seat.add_keyboard(
            XkbConfig::default(),
            repeat_values.delay.unwrap_or(DEFAULT_REPEAT_DELAY),
            repeat_values.rate.unwrap_or(DEFAULT_REPEAT_RATE),
        )?;
        let pointer_handle = seat.add_pointer();

        // advertised so clients (minecraft) can lock the pointer for mouselook
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(display);
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(display);

        let pointer_warp_manager = if advertise_pointer_warp {
            Some(PointerWarpManager::new::<Self>(display))
        } else {
            None
        };

        let data_device_state = DataDeviceState::new::<Self>(display);
        let data_control_state = DataControlState::new::<Self, _>(display, None, |client| {
            debug!(?client, "data control state accepted client");

            true
        });

        let cursor_shape_manager = CursorShapeManagerState::new::<Self>(display);

        Ok(Self {
            window_events: Vec::new(),
            x11_bridge: None,
            xtest_held: HashSet::new(),
            xwayland_client: None,
            xwayland_clipboard_dirty: false,
            data_control_state,
            data_device_state,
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
            last_host_size: None,
            pointer_warp_manager,
            fullscreen: false,
            activated: false,
            has_host_configure: false,
            windows: Vec::new(),
            main: None,
            host_repeat_values: RepeatValues {
                rate: None,
                delay: None,
            },
            cursor_shape_manager,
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

    fn main_origin(&self, host_size: Option<Size<i32, Physical>>) -> Point<f64, Logical> {
        host_size.map_or_else(
            || Point::new(0.0, 0.0),
            |host_size| {
                Fit::centred(host_size, retag(self.size))
                    .dst
                    .loc
                    .to_f64()
                    .to_logical(1.0)
            },
        )
    }

    fn update_pointer_focus(
        &mut self,
        pos: Point<f64, Physical>,
        host_size: Option<Size<i32, Physical>>,
        time: InputTime,
    ) {
        self.last_host_size = host_size;

        let serial = SERIAL_COUNTER.next_serial();
        let under = self.hit_test(pos, host_size);

        self.pointer_handle.clone().motion(
            self,
            under.clone(),
            &MotionEvent {
                location: pos.to_logical(1.0),
                serial,
                time,
            },
        );

        // a pending constraint (created while the pointer was elsewhere)
        // becomes active as soon as the pointer enters the main surface
        if !self.pointer_handle.is_grabbed()
            && let Some((ref surface, _)) = under
            && self.main.as_ref().map(GuestWindow::surface) == Some(surface)
        {
            self.activate_pointer_constraint(surface);
        }
    }

    fn start_overlay_move(
        &mut self,
        surface: &WlSurface,
        start_data: GrabStartData<Self>,
        serial: Serial,
    ) -> bool {
        let Some(idx) = self.windows.iter().position(|x| x.is_surface(surface)) else {
            return false;
        };

        let window = self.windows.remove(idx);
        let wl_surface = window.surface().clone();
        let initial_window_pos = window.position;

        // pull window to the top of the windows array so it appears on top of everything else.
        self.windows.push(window);
        self.dirty = true;

        let grab = MoveOverlayGrab {
            start_data,
            surface: wl_surface,
            initial_window_pos,
        };

        self.pointer_handle
            .clone()
            .set_grab(self, grab, serial, Focus::Clear);

        true
    }

    #[expect(clippy::too_many_lines)]
    pub(crate) fn handle(&mut self, ev: HostEvent) {
        match ev {
            HostEvent::Configure { size, states } => {
                trace!(?size, ?states, "got configure");

                self.size = retag(size);
                self.has_host_configure = true;

                if let Some(states) = states {
                    self.fullscreen = states.contains(&HostToplevelState::Fullscreen);
                    self.activated = states.contains(&HostToplevelState::Activated);
                }

                self.apply_mode();
                self.sync_window_states();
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
                if let Some(ref main) = self.main {
                    main.send_xdg_close();
                }

                for window in &self.windows {
                    window.send_xdg_close();
                }
            }
            HostEvent::KeyboardKey { key, state, time } => {
                let keycode = Keycode::new(key + KEYCODE_OFFSET);

                trace!(key, ?state, "guest receives key");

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
                let Some(surface) = self.main.as_ref().map(|w| w.surface().clone()) else {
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
                trace!(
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
                self.update_pointer_focus(pos, host_size, InputTime::now());
            }
            HostEvent::PointerLeave => {
                self.is_pointer_over = false;

                let serial = SERIAL_COUNTER.next_serial();
                let location = self.pointer_handle.current_location();
                self.pointer_handle.clone().motion(
                    self,
                    None,
                    &MotionEvent {
                        location,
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

                self.update_pointer_focus(pos, host_size, InputTime::from_millis(time));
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

                if !self.pointer_locked
                    && !self.pointer_handle.is_grabbed()
                    && button == input_event_codes::BTN_LEFT!()
                    && state == ButtonState::Pressed
                    && self.keyboard_handle.modifier_state().alt
                    && let Some(surface) = self.pointer_handle.current_focus()
                    && let Some(origin) = self
                        .windows
                        .iter()
                        .find(|w| w.is_surface(&surface))
                        .map(|w| w.position.to_f64().to_logical(1.0))
                {
                    let start_data = GrabStartData {
                        focus: Some((surface.clone(), origin)),
                        button,
                        location: self.pointer_handle.current_location(),
                    };

                    if self.start_overlay_move(&surface, start_data, serial) {
                        return;
                    }
                }

                if !self.pointer_locked
                    && !self.pointer_handle.is_grabbed()
                    && state == ButtonState::Pressed
                    && let Some(surface) = self.pointer_handle.current_focus()
                {
                    if let Some(idx) = self.windows.iter().position(|w| w.is_surface(&surface))
                        && idx + 1 < self.windows.len()
                    {
                        let window = self.windows.remove(idx);
                        self.windows.push(window);
                        self.dirty = true;
                    }

                    if self.keyboard_handle.current_focus().as_ref() != Some(&surface) {
                        let focus_serial = SERIAL_COUNTER.next_serial();
                        self.set_keyboard_focus(Some(surface), focus_serial);
                    }
                }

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
                    .main
                    .as_ref()
                    .map(GuestWindow::surface)
                    .cloned()
                    .map(|x| (x, Point::<f64, Logical>::from((0.0, 0.0))));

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

                if let Some(surface) = self.main.as_ref().map(GuestWindow::surface) {
                    self.deactivate_pointer_constraint(surface);
                }
            }
            HostEvent::KeyboardEnter { .. } => {
                let serial = SERIAL_COUNTER.next_serial();
                let surface = self.main.as_ref().map(GuestWindow::surface).cloned();

                self.set_keyboard_focus(surface, serial);
            }
            HostEvent::KeyboardLeave => {
                let serial = SERIAL_COUNTER.next_serial();
                self.set_keyboard_focus(None, serial);
            }
            HostEvent::ClipboardSelection { mime_types } => {
                set_data_device_selection(&self.display, &self.seat, mime_types, ());
                self.xwayland_clipboard_dirty = !self.focused_is_xwayland();
            }
            HostEvent::ClipboardClear => {
                clear_data_device_selection(&self.display, &self.seat);
                self.xwayland_clipboard_dirty = !self.focused_is_xwayland();
            }
            HostEvent::ClipboardSend { mime_type, fd } => {
                if let Err(err) = request_data_device_client_selection(&self.seat, mime_type, fd) {
                    error!(?err, "failed to request data device client selection");
                }
            }
            HostEvent::RepeatInfo { rate, delay } => {
                self.host_repeat_values = RepeatValues {
                    rate: Some(rate),
                    delay: Some(delay),
                }
            }
        }
    }

    /// Returns the surface under `pos` along with its host-space origin.
    fn hit_test(
        &self,
        pos: Point<f64, Physical>,
        host_size: Option<Size<i32, Physical>>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let overlay_hit = self
            .windows
            .iter()
            .rev()
            .filter(|w| !w.hidden)
            .find_map(|window| {
                let dest_f64 = window.last_rect()?.to_f64();

                let local_x = pos.x - dest_f64.loc.x;
                let local_y = pos.y - dest_f64.loc.y;

                if !(0.0..dest_f64.size.w).contains(&local_x)
                    || !(0.0..dest_f64.size.h).contains(&local_y)
                {
                    return None;
                }

                // todo: respect set_input_region
                Some((window.surface().clone(), dest_f64.loc.to_logical(1.0)))
            });

        if overlay_hit.is_some() {
            return overlay_hit;
        }

        let main = self.main.as_ref()?;
        let origin = match host_size {
            Some(host_size) => {
                let fit = Fit::centred(host_size, retag(self.size));
                fit.host_to_guest(pos)?;
                fit.dst.loc.to_f64().to_logical(1.0)
            }
            None => Point::new(0.0, 0.0),
        };

        Some((main.surface().clone(), origin))
    }

    pub(crate) const fn has_main(&self) -> bool {
        self.main.is_some()
    }

    pub(crate) fn drain_requests(&mut self) -> Vec<GuestRequest> {
        std::mem::take(&mut self.requests)
    }

    pub(crate) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub(crate) const fn set_host_size(&mut self, size: Size<i32, Physical>) {
        self.last_host_size = Some(size);
    }

    pub fn surface_textures(
        &mut self,
        renderer: &mut GlowRenderer,
        window_states: &HashMap<u32, WindowState>,
        host_size: Option<Size<i32, Physical>>,
    ) -> OverlayTextures {
        let (main, main_texture) = self.main.as_ref().map(GuestWindow::surface).map_or_else(
            || (None, None),
            |surface| {
                let id = renderer.context_id();

                let location = with_renderer_surface_state(surface, |s| {
                    if let Some(host_size) = host_size
                        && let Some(surface_size) = s.surface_size()
                    {
                        return Some(Fit::centred(host_size, retag(surface_size)).dst.loc);
                    }

                    None
                })
                .flatten()
                .unwrap_or_else(|| Point::new(0, 0));

                let elements: Vec<WaylandSurfaceRenderElement<GlowRenderer>> =
                    render_elements_from_surface_tree(
                        renderer,
                        surface,
                        location,
                        1.0,
                        1.0,
                        Kind::Unspecified,
                    );

                let texture = with_renderer_surface_state(surface, |s| {
                    s.texture::<GlesTexture>(id).cloned().map(|texture| {
                        TextureBuffer::from_texture(renderer, texture, 1, Transform::Normal, None)
                    })
                })
                .flatten();

                (Some(elements), texture)
            },
        );

        let mut overlays = HashMap::with_capacity(self.windows.len());
        let mut unmanaged_overlays = Vec::new();

        for window in &mut self.windows {
            let state = window_states.get(&window.id);

            window.hidden = state.is_some_and(|s| !s.visible);
            if window.hidden {
                continue;
            }

            let alpha = state.map_or(1.0, |s| s.opacity);

            if let Some(quad) = window.get_overlay_quad(renderer, alpha, host_size) {
                if state.is_some() {
                    overlays.insert(window.id, quad);
                } else {
                    unmanaged_overlays.push(quad);
                }
            }
        }

        OverlayTextures {
            main,
            main_texture,
            overlays,
            unmanaged_overlays,
        }
    }

    /// Applies the window state. Considers if we hid the window the pointer or keyboard is
    /// currently focused on and sets it back to the guest.
    pub(crate) fn apply_window_states(&mut self, states: &HashMap<u32, WindowState>) {
        let mut hid_current_pointer_focus = false;
        let mut hid_current_keyboard_focus = false;

        let pointer_focus = self.pointer_handle.current_focus();
        let keyboard_focus = self.keyboard_handle.current_focus();

        for window in &mut self.windows {
            let state = states.get(&window.id);

            window.set_anchor(state.and_then(|s| s.anchor));
            window.hidden = state.is_some_and(|s| !s.visible);

            // determine if we hid the window with the current focus
            if window.hidden {
                hid_current_pointer_focus |= pointer_focus.as_ref() == Some(window.surface());
                hid_current_keyboard_focus |= keyboard_focus.as_ref() == Some(window.surface());
            }
        }

        // set pointer focus to nothing
        if hid_current_pointer_focus {
            let serial = SERIAL_COUNTER.next_serial();
            let location = self.pointer_handle.current_location();
            let pointer_handle = self.pointer_handle.clone();

            pointer_handle.motion(
                self,
                None,
                &MotionEvent {
                    location,
                    serial,
                    time: InputTime::now(),
                },
            );
            pointer_handle.frame(self);
        }

        // set keyboard focus to minecraft
        if hid_current_keyboard_focus {
            let serial = SERIAL_COUNTER.next_serial();
            let fallback = self.main.as_ref().map(GuestWindow::surface).cloned();
            self.set_keyboard_focus(fallback, serial);
        }
    }

    pub(crate) fn send_frames(&self) {
        let time = u32::try_from(self.start.elapsed().as_millis()).unwrap_or(u32::MAX);

        for window in self.main.iter().chain(self.windows.iter()) {
            // drain frame callbacks
            let callbacks = with_states(window.surface(), |states| {
                let mut cached = states.cached_state.get::<SurfaceAttributes>();
                std::mem::take(&mut cached.current().frame_callbacks)
            });

            for callback in callbacks {
                // mark callback as completed
                callback.done(time);
            }
        }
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
            debug!("pointer lock activated");

            if self.pointer_handle.current_focus().as_ref() != Some(surface) {
                let serial = SERIAL_COUNTER.next_serial();
                let origin = self.main_origin(self.last_host_size);
                let location = self.pointer_handle.current_location();
                let pointer_handle = self.pointer_handle.clone();
                pointer_handle.motion(
                    self,
                    Some((surface.clone(), origin)),
                    &MotionEvent {
                        location,
                        serial,
                        time: InputTime::now(),
                    },
                );
                pointer_handle.frame(self);
            }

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

    // check if we own the root top level surface
    fn has_window(&self, root: &WlSurface) -> bool {
        self.main
            .iter()
            .chain(self.windows.iter())
            .any(|x| x.is_surface(root))
    }

    fn find_window_mut(&mut self, root: &WlSurface) -> Option<&mut GuestWindow> {
        self.main
            .iter_mut()
            .chain(self.windows.iter_mut())
            .find(|x| x.is_surface(root))
    }

    const fn desired_state_for(&self, placement_role: GuestRole, focused: bool) -> ConfiguredState {
        match placement_role {
            GuestRole::Minecraft => ConfiguredState {
                size: Some(self.size),
                fullscreen: self.fullscreen,
                maximised: !self.fullscreen,
                activated: self.activated && focused,
            },
            GuestRole::Overlay => ConfiguredState {
                size: None,
                fullscreen: false,
                maximised: false,
                activated: self.activated && focused,
            },
        }
    }

    fn sync_window_states(&mut self) {
        let focused = self.keyboard_handle.current_focus();
        let main_focused = self
            .main
            .as_ref()
            .is_some_and(|w| focused.as_ref().is_some_and(|s| w.is_surface(s)));
        let main_state = self.desired_state_for(GuestRole::Minecraft, main_focused);
        let mut main_newly_configured = false;
        if let Some(ref mut main) = self.main
            && (main.initial_configure_sent()
                || (self.has_host_configure && main.initial_commit_received))
        {
            main_newly_configured = !main.initial_configure_sent();
            main.configure_top_level(main_state);
        }

        let overlay_focused = self.desired_state_for(GuestRole::Overlay, true);
        let overlay_unfocused = self.desired_state_for(GuestRole::Overlay, false);
        for window in &mut self.windows {
            if !window.initial_configure_sent() {
                continue;
            }
            let state = if focused.as_ref().is_some_and(|s| window.is_surface(s)) {
                overlay_focused
            } else {
                overlay_unfocused
            };
            window.configure_top_level(state);
        }

        if main_newly_configured {
            self.steal_focus_for_main();
        }
    }

    fn set_keyboard_focus(&mut self, surface: Option<WlSurface>, serial: Serial) {
        self.keyboard_handle
            .clone()
            .set_focus(self, surface, serial);
        self.sync_window_states();
    }

    /// overlays try and steal away focus so this takes it away from them
    fn steal_focus_for_main(&mut self) {
        let s1 = SERIAL_COUNTER.next_serial();
        let s2 = SERIAL_COUNTER.next_serial();
        let main = self.main.as_ref().map(GuestWindow::surface).cloned();

        self.keyboard_handle.clone().set_focus(self, None, s1);
        self.set_keyboard_focus(main, s2);
    }

    pub(crate) fn handle_x11_cursor_changed(&mut self, name: Option<&str>) {
        let icon = name
            .and_then(|name| {
                let icon = cursor_icon_from_name(name);
                if icon.is_none() {
                    debug!(
                        %name,
                        "unrecognised x11 cursor name, falling back to default"
                    );
                }
                icon
            })
            .unwrap_or(CursorIcon::Default);

        debug!(?name, ?icon, "x11 cursor changed");
        self.requests.push(GuestRequest::SetCursorIcon(icon));
    }

    pub(crate) fn set_x11_bridge(&mut self, bridge: X11Bridge) {
        self.x11_bridge = Some(bridge);
    }

    pub(crate) fn set_xwayland_client(&mut self, client: Client) {
        self.xwayland_client = Some(client);
    }

    // Remove this code and referenced items if https://github.com/Supreeeme/xwayland-satellite/pull/431 is ever merged.
    /// Pushes the active Wayland clipboard selection into `xwayland-satellite`.
    pub(crate) fn sync_xwayland_clipboard(&mut self) {
        if !std::mem::take(&mut self.xwayland_clipboard_dirty) || self.focused_is_xwayland() {
            return;
        }

        let Some(xwayland) = self.xwayland_client.clone() else {
            return;
        };

        let focused = self
            .keyboard_handle
            .current_focus()
            .and_then(|s| self.display.get_client(s.id()).ok());

        set_data_device_focus(&self.display, &self.seat, Some(xwayland));
        set_data_device_focus(&self.display, &self.seat, focused);
    }

    pub(crate) fn focused_is_xwayland(&self) -> bool {
        self.keyboard_handle
            .current_focus()
            .and_then(|s| self.display.get_client(s.id()).ok())
            .and_then(|c| c.get_data::<ServerClient>().map(|d| d.is_xwayland))
            .unwrap_or(false)
    }

    pub(crate) fn focused_is_minecraft(&self) -> bool {
        let focus = self.keyboard_handle.current_focus();
        focus.is_some() && focus.as_ref() == self.main.as_ref().map(GuestWindow::surface)
    }

    // hack in a x11 key if the focused surface is not already xwayland
    pub(crate) fn mirror_x11_key(
        &mut self,
        key: u32,
        state: wayland_client::protocol::wl_keyboard::KeyState,
    ) {
        if self.focused_is_xwayland() {
            return;
        }

        let Some(bridge) = self.x11_bridge.as_ref() else {
            return;
        };

        let Ok(detail) = u8::try_from(key + KEYCODE_OFFSET) else {
            return;
        };

        if state == wayland_client::protocol::wl_keyboard::KeyState::Pressed {
            if self.xtest_held.insert(detail) {
                let _ = bridge
                    .fake_key_detail(detail, true)
                    .inspect_err(|err| error!(?err, "failed to press xtest key"));
            }

            return;
        }

        if self.xtest_held.remove(&detail) {
            let _ = bridge
                .fake_key_detail(detail, false)
                .inspect_err(|err| error!(?err, "failed to release xtest key"));
        }
    }

    fn release_xtest_held(&mut self) {
        if self.xtest_held.is_empty() {
            return;
        }

        let Some(bridge) = self.x11_bridge.as_ref() else {
            self.xtest_held.clear();
            return;
        };

        for detail in self.xtest_held.drain() {
            let _ = bridge
                .fake_key_detail(detail, false)
                .inspect_err(|err| error!(?err, "failed to release held xtest key"));
        }
    }

    pub fn set_repeat(&self, values: &RepeatValues) {
        self.keyboard_handle.change_repeat_info(
            values
                .rate
                .or(self.host_repeat_values.rate)
                .unwrap_or(DEFAULT_REPEAT_RATE),
            values
                .delay
                .or(self.host_repeat_values.delay)
                .unwrap_or(DEFAULT_REPEAT_DELAY),
        );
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
        if !self.is_pointer_over || self.main.as_ref().map(GuestWindow::surface) != Some(surface) {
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
        debug!(?constraint_remove, "guest pointer constraint removed");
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

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&Self::KeyboardFocus>) {
        let client = focused.and_then(|s| self.display.get_client(s.id()).ok());

        let entering_xwayland = client
            .as_ref()
            .and_then(|c| c.get_data::<ServerClient>().map(|d| d.is_xwayland))
            .unwrap_or(false);

        // release any xtest-held keys when focus enters xwayland
        // or when leaving the window altogether
        if focused.is_none() || entering_xwayland {
            self.release_xtest_held();
        }

        set_data_device_focus(&self.display, seat, client);
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        match image {
            CursorImageStatus::Hidden => {}
            CursorImageStatus::Named(cursor_icon) => {
                debug!(?cursor_icon, "guest requested named cursor");
                self.requests.push(GuestRequest::SetCursorIcon(cursor_icon));
            }
            CursorImageStatus::Surface(surface) => {
                let is_xwayland = self
                    .display
                    .get_client(surface.id())
                    .ok()
                    .and_then(|c| c.get_data::<ServerClient>().map(|d| d.is_xwayland))
                    .unwrap_or(false);

                if !is_xwayland {
                    self.requests
                        .push(GuestRequest::SetCursorIcon(CursorIcon::Default));
                }
            }
        }
    }
}

impl DataDeviceHandler for Guest {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.data_device_state
    }
}

impl WaylandDndGrabHandler for Guest {
    fn dnd_requested<S: smithay::input::dnd::Source>(
        &mut self,
        _source: S,
        _icon: Option<WlSurface>,
        _seat: Seat<Self>,
        _serial: Serial,
        _type_: smithay::input::dnd::GrabType,
    ) {
    }
}

impl ext_data_control::DataControlHandler for Guest {
    fn data_control_state(&mut self) -> &mut ext_data_control::DataControlState {
        &mut self.data_control_state
    }
}

impl SelectionHandler for Guest {
    type SelectionUserData = ();

    fn new_selection(
        &mut self,
        target: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        _seat: Seat<Self>,
    ) {
        if target == SelectionTarget::Clipboard {
            if let Some(source) = source {
                self.requests.push(GuestRequest::SetClipboard {
                    mime_types: source.mime_types(),
                });
            } else {
                self.requests.push(GuestRequest::ClearClipboard);
            }

            if !self.focused_is_xwayland() {
                self.xwayland_clipboard_dirty = true;
            }
        }
    }

    fn send_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::unix::prelude::OwnedFd,
        _seat: Seat<Self>,
        _user_data: &Self::SelectionUserData,
    ) {
        if ty != SelectionTarget::Clipboard {
            return;
        }

        self.requests
            .push(GuestRequest::ReceiveClipboard { mime_type, fd });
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

        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }

        if get_role(&root) != Some(XDG_TOPLEVEL_ROLE) {
            return;
        }

        let has_host_configure = self.has_host_configure;

        if &root == surface {
            let main_state = self.desired_state_for(GuestRole::Minecraft, true);
            let overlay_state = self.desired_state_for(GuestRole::Overlay, false);

            if let Some(window) = self.find_window_mut(&root) {
                window.initial_commit_received = true;
                let metadata_changed = window.sync_xdg_metadata();

                let event =
                    (metadata_changed && window.placement_role == GuestRole::Overlay).then(|| {
                        GuestWindowEvent::Updated {
                            id: window.id,
                            app_id: window.app_id.clone(),
                            title: window.title.clone(),
                        }
                    });

                let needs_configure = !window.initial_configure_sent()
                    && (window.placement_role != GuestRole::Minecraft || has_host_configure);
                if needs_configure {
                    let desired = match window.placement_role {
                        GuestRole::Minecraft => main_state,
                        GuestRole::Overlay => overlay_state,
                    };
                    window.configure_top_level(desired);
                }

                self.window_events.extend(event);

                if needs_configure {
                    self.steal_focus_for_main();
                }
            }
        }

        // give main aka minecraft keyboard focus if it's not focused on anything else
        if self.main.as_ref().is_some_and(|w| w.is_surface(&root))
            && self.keyboard_handle.current_focus().is_none()
            && with_renderer_surface_state(&root, |s| s.buffer().is_some()) == Some(true)
        {
            let serial = SERIAL_COUNTER.next_serial();
            self.set_keyboard_focus(Some(root.clone()), serial);
        }

        if self.has_window(&root) {
            self.dirty = true;
        }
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

        debug!(top_level = ?surface, ?is_xwayland, "new toplevel");

        self.output.enter(surface.wl_surface());

        if self.main.is_none() {
            self.main = Some(GuestWindow::new(surface, GuestRole::Minecraft));
        } else {
            let guest = GuestWindow::new(surface, GuestRole::Overlay);

            self.window_events.push(GuestWindowEvent::Opened {
                id: guest.id,
                app_id: guest.app_id.clone(),
                title: guest.title.clone(),
            });
            self.windows.push(guest);
        }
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
        let wl_surface = surface.wl_surface();
        self.output.leave(wl_surface);

        if self.pointer_handle.current_focus().as_ref() == Some(wl_surface) {
            let serial = SERIAL_COUNTER.next_serial();
            let location = self.pointer_handle.current_location();
            let pointer_handle = self.pointer_handle.clone();
            pointer_handle.motion(
                self,
                None,
                &MotionEvent {
                    location,
                    serial,
                    time: InputTime::now(),
                },
            );
            pointer_handle.frame(self);
        }

        let was_focused = self.keyboard_handle.current_focus().as_ref() == Some(wl_surface);

        if self.main.as_ref().is_some_and(|w| w.is_surface(wl_surface)) {
            self.main = None;
        }

        // remove all guests which were destroyed and push consequential events
        self.window_events.extend(
            self.windows
                .extract_if(.., |w| w.is_surface(wl_surface))
                .map(|x| GuestWindowEvent::Closed(x.id)),
        );

        if was_focused {
            let serial = SERIAL_COUNTER.next_serial();
            let fallback = self.main.as_ref().map(GuestWindow::surface).cloned();
            self.set_keyboard_focus(fallback, serial);
        }
    }

    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        if let Some(ref mut main) = self.main
            && main.is_surface(surface.wl_surface())
        {
            debug!("guest requested fullscreen");
            // ensure the guest always gets a configure reply even if the host keeps the same state
            main.invalidate_configure();
            self.requests.push(GuestRequest::Fullscreen);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(ref mut main) = self.main
            && main.is_surface(surface.wl_surface())
        {
            debug!("guest requested unfullscreen");
            // ensure the guest always gets a configure reply even if the host keeps the same state
            main.invalidate_configure();
            self.requests.push(GuestRequest::UnFullscreen);
        }
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, serial: Serial) {
        if !self.pointer_handle.has_grab(serial) {
            return;
        }

        let Some(start_data) = self.pointer_handle.grab_start_data() else {
            return;
        };

        self.start_overlay_move(surface.wl_surface(), start_data, serial);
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

impl TabletSeatHandler for Guest {
    type ToolFocus = WlSurface;
}

pub struct ServerClient {
    pub(crate) pid: Option<i32>,
    pub(crate) compositor_state: CompositorClientState,

    /// set as true if from satellite.rs, and false otherwise
    pub(crate) is_xwayland: bool,
}

impl ClientData for ServerClient {
    fn initialized(&self, id: ClientId) {
        debug!(
            ?id,
            pid = self.pid,
            is_xwayland = self.is_xwayland,
            "new connection"
        );
    }

    fn disconnected(&self, id: ClientId, _reason: DisconnectReason) {
        debug!(
            ?id,
            pid = self.pid,
            is_xwayland = self.is_xwayland,
            "connection ended"
        );
    }
}

fn cursor_icon_from_name(name: &str) -> Option<CursorIcon> {
    const ALL_ICONS: &[CursorIcon] = &[
        CursorIcon::Default,
        CursorIcon::ContextMenu,
        CursorIcon::Help,
        CursorIcon::Pointer,
        CursorIcon::Progress,
        CursorIcon::Wait,
        CursorIcon::Cell,
        CursorIcon::Crosshair,
        CursorIcon::Text,
        CursorIcon::VerticalText,
        CursorIcon::Alias,
        CursorIcon::Copy,
        CursorIcon::Move,
        CursorIcon::NoDrop,
        CursorIcon::NotAllowed,
        CursorIcon::Grab,
        CursorIcon::Grabbing,
        CursorIcon::EResize,
        CursorIcon::NResize,
        CursorIcon::NeResize,
        CursorIcon::NwResize,
        CursorIcon::SResize,
        CursorIcon::SeResize,
        CursorIcon::SwResize,
        CursorIcon::WResize,
        CursorIcon::EwResize,
        CursorIcon::NsResize,
        CursorIcon::NeswResize,
        CursorIcon::NwseResize,
        CursorIcon::ColResize,
        CursorIcon::RowResize,
        CursorIcon::AllScroll,
        CursorIcon::ZoomIn,
        CursorIcon::ZoomOut,
    ];

    if let Ok(icon) = name.parse::<CursorIcon>() {
        return Some(icon);
    }

    ALL_ICONS
        .iter()
        .copied()
        .find(|icon| icon.alt_names().contains(&name))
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
