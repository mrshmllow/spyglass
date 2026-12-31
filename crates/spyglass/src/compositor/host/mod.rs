use std::cmp::Reverse;
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::num::NonZeroU32;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;

use crate::compositor::host::presenter::CursorImagePixelsType;
use crate::config::{DebugWindow, Initial, SceneObject};
use backend_kdl::schema::CursorConfig;
use ico::ResourceType;
use image::ImageDecoder;
use image::RgbaImage;
use image::codecs::bmp::BmpDecoder;
use image::codecs::png::PngDecoder;
use rgb::Rgb;
use smithay::backend::allocator::format::FormatSet;
use smithay::backend::renderer::ImportDma;
use smithay::input::pointer::CursorIcon;
use smithay::output::Mode;
use smithay::utils::{Logical, Physical, Point, Size};
use tracing::{debug, error, trace, warn};
use wayland_client::WEnum;
use wayland_client::protocol::wl_callback;
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_data_device;
use wayland_client::protocol::wl_data_device::WlDataDevice;
use wayland_client::protocol::wl_data_offer;
use wayland_client::protocol::wl_data_offer::WlDataOffer;
use wayland_client::protocol::wl_data_source;
use wayland_client::protocol::wl_data_source::WlDataSource;
use wayland_client::protocol::wl_keyboard::KeyState;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_pointer::ButtonState;
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::{wl_seat, wl_surface};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalList, GlobalListContents},
    protocol::{
        wl_compositor::WlCompositor,
        wl_data_device_manager::WlDataDeviceManager,
        wl_pointer,
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
        wl_subcompositor::WlSubcompositor,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::WpCursorShapeDeviceV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_locked_pointer_v1::{
    self, ZwpLockedPointerV1,
};
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1;
use wayland_protocols::wp::pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1;
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_v1::{
    self, ZwpRelativePointerV1,
};
use wayland_protocols::wp::tearing_control::v1::client::wp_tearing_control_v1::PresentationHint;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1;
use wayland_protocols::xdg::shell::client::xdg_toplevel::State;
use wayland_protocols::{
    wp::{
        alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1,
        cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        linux_dmabuf::zv1::client::zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        linux_drm_syncobj::v1::client::wp_linux_drm_syncobj_manager_v1::WpLinuxDrmSyncobjManagerV1,
        pointer_constraints::zv1::client::zwp_pointer_constraints_v1::ZwpPointerConstraintsV1,
        relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1,
        tearing_control::v1::client::{
            wp_tearing_control_manager_v1::WpTearingControlManagerV1,
            wp_tearing_control_v1::WpTearingControlV1,
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::{
        decoration::zv1::client::{
            zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
            zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1,
        },
        shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::{self, XdgToplevel},
            xdg_wm_base::{self, XdgWmBase},
        },
    },
};
use xcursor::parser::parse_xcursor_stream;

use crate::compositor::app::GuestRequest;
use crate::compositor::app::SPYGLASS_CLIPBOARD_MIME;
use crate::compositor::fit::Fit;
use crate::compositor::guest::OverlayTextures;
use crate::compositor::host::presenter::{CursorImage, HostPresenter};
use crate::compositor::{APP_ID, app::HostEvent};
use crate::error::SpyglassError;
use crate::xkb_state::XkbState;

mod egui_state;
mod elements;
mod presenter;

trait Global: Proxy + 'static {
    const MIN_VERSION: u32 = 1;
}

impl Global for WlSeat {
    const MIN_VERSION: u32 = wl_pointer::REQ_RELEASE_SINCE;
}
impl Global for WlCompositor {
    // v4 is needed to forward wl_surface.damage_buffer to host surfaces
    // wl_surface.offset, v5, is never sent.
    const MIN_VERSION: u32 = 4;
}
impl Global for WlDataDeviceManager {
    // v2 is needed for wl_data_device.release
    const MIN_VERSION: u32 = 2;
}
impl Global for ZwpLinuxDmabufV1 {
    // todo: comment why 4 is needed
    const MIN_VERSION: u32 = 4;
}
impl Global for WlSubcompositor {}
impl Global for WpViewporter {}
impl Global for XdgWmBase {}
impl Global for ZwpPointerConstraintsV1 {}
impl Global for wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1 {}
impl Global for WpAlphaModifierV1 {}
impl Global for WlOutput {}
impl Global for WpCursorShapeManagerV1 {}
impl Global for WpLinuxDrmSyncobjManagerV1 {}
impl Global for WpTearingControlManagerV1 {}
impl Global for ZxdgDecorationManagerV1 {}
impl Global for WpPointerWarpV1 {}
impl Global for WpFractionalScaleManagerV1 {}

#[derive(Debug, Clone, Default)]
pub struct OutputInfo {
    pub scale: i32,
    pub mode: Option<Mode>,
    pub preferred: Option<Mode>,
    pub subpixel: Option<wl_output::Subpixel>,
    pub transform: Option<wl_output::Transform>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub make: String,
    pub model: String,
    pub physical: Size<i32, Physical>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Phase {
    /// Surfaces created
    Created,
    /// bufferless commit sent, waiting for the first configure
    Showing,
    /// window is visible
    Mapped {
        physical: Size<i32, Physical>,
        logical: Size<i32, Logical>,
    },
}

pub struct HostWindow {
    // pub xdg_surface: XdgSurface,
    pub xdg_toplevel: XdgToplevel,
    #[expect(dead_code)]
    pub xdg_decoration: Option<ZxdgToplevelDecorationV1>,

    // pending values from the latest xdg_toplevel.configure
    pub pending_size: Option<Size<i32, Logical>>,
    pub pending_states: Option<Vec<State>>,
    /// last logical size while not fullscreen
    pub last_windowed_logical: Option<Size<i32, Logical>>,
    pub is_fullscreen: bool,

    pub phase: Phase,
}
/// the outer window
#[expect(clippy::struct_excessive_bools)]
pub struct Host {
    events: Vec<(HostEvent, bool)>,
    pub window: HostWindow,

    pub dirty: bool,
    pub frame_pending: bool,
    pub pending_configure_commit: bool,
    pub connection: Connection,
    pub surface: WlSurface,

    pub viewport: WpViewport,
    wants_tearing: bool,
    bg_colour: Rgb<u8>,

    pub outputs: HashMap<WlOutput, Arc<Mutex<OutputInfo>>>,
    pub entered_output: Option<WlOutput>,

    pub presenter: HostPresenter,

    pub seat: Option<WlSeat>,
    pub pointer: Option<WlPointer>,
    pub keyboard: Option<WlKeyboard>,

    relative_pointer_manager: Option<ZwpRelativePointerManagerV1>,
    relative_pointer: Option<ZwpRelativePointerV1>,

    latest_wl_pointer_enter_serial: Option<u32>,
    latest_input_serial: Option<u32>,
    latest_pointer_pos: Option<Point<f64, Logical>>,

    pointer_locked: bool,
    locked_pointer: Option<ZwpLockedPointerV1>,
    pointer_constraints: Option<ZwpPointerConstraintsV1>,
    pub pointer_warp: Option<WpPointerWarpV1>,
    pointer_pending_unlock: bool,

    qh: QueueHandle<Self>,

    xkb_state: Rc<Mutex<XkbState>>,

    compositor: WlCompositor,

    fractional_scale_120: Option<i32>,
    scale_120: i32,

    cursor_config: CursorConfig,
    cursor_scale_120: i32,
    cursor_theme: xcursor::CursorTheme,
    cursor_icon: CursorIcon,

    data_device_manager: WlDataDeviceManager,
    data_device: Option<WlDataDevice>,
    clipboard_offer: Option<WlDataOffer>,
    active_source: Option<WlDataSource>,
    clipboard_sentinel: String,
}

impl Host {
    #[expect(clippy::too_many_lines)]
    pub(crate) fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Self>,
        connection: Connection,
        initial: &Initial,
        xkb_state: Rc<Mutex<XkbState>>,
    ) -> Result<Self, SpyglassError> {
        let compositor = bind::<WlCompositor>(globals, qh)?;
        let surface = compositor.create_surface(qh, ());

        let viewporter = bind::<WpViewporter>(globals, qh)?;
        let viewport = viewporter.get_viewport(&surface, qh, ());

        let preferred_presentation_hint = if initial.tearing {
            PresentationHint::Async
        } else {
            PresentationHint::Vsync
        };

        let tearing_control = bind::<WpTearingControlManagerV1>(globals, qh)
            .ok()
            .map(|manager| {
                let control = manager.get_tearing_control(&surface, qh, ());
                control.set_presentation_hint(preferred_presentation_hint);

                control
            });

        let xdg_wm_base = bind::<XdgWmBase>(globals, qh)?;
        let xdg_surface = xdg_wm_base.get_xdg_surface(&surface, qh, ());
        let xdg_toplevel = xdg_surface.get_toplevel(qh, ());

        xdg_toplevel.set_title(APP_ID.to_string());
        xdg_toplevel.set_app_id(APP_ID.to_string());

        let xdg_decoration_manager = bind::<ZxdgDecorationManagerV1>(globals, qh).ok();
        let xdg_decoration = xdg_decoration_manager.as_ref().map(|manager| {
            let decoration = manager.get_toplevel_decoration(&xdg_toplevel, qh, ());
            decoration.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
            decoration
        });

        let data_device_manager = bind::<WlDataDeviceManager>(globals, qh)?;

        let registry = globals.registry();
        let mut outputs = HashMap::new();
        let mut seat = None;
        let mut data_device = None;

        for global in globals.contents().clone_list() {
            if global.interface == WlOutput::interface().name {
                let info = Arc::new(Mutex::new(OutputInfo::default()));
                outputs.insert(
                    bind_output(registry, global.name, global.version, qh, &info),
                    info,
                );
            }

            if global.interface == WlSeat::interface().name {
                let new_seat =
                    registry.bind::<WlSeat, _, _>(global.name, global.version.min(5), qh, ());

                if let Some(old) =
                    data_device.replace(data_device_manager.get_data_device(&new_seat, qh, ()))
                {
                    old.release();
                }
                seat = Some(new_seat);
            }
        }

        let scale_120 = 120;

        let cursor_theme = load_xcursor_theme(&initial.cursor);
        let default_cursor_path =
            resolve_cursor_path(&initial.cursor, &cursor_theme, CursorIcon::Default)?;
        let default_cursor_image =
            load_cursor_from_path(&default_cursor_path, &initial.cursor, scale_120)?;

        let presenter = HostPresenter::new(
            &surface,
            &connection,
            default_cursor_path,
            default_cursor_image,
        )?;

        let relative_pointer_manager = bind::<ZwpRelativePointerManagerV1>(globals, qh).ok();
        let pointer_constraints = bind::<ZwpPointerConstraintsV1>(globals, qh).ok();
        let pointer_warp = bind::<WpPointerWarpV1>(globals, qh).ok();
        let fractional_scaling_manager = bind::<WpFractionalScaleManagerV1>(globals, qh).ok();

        if let Some(ref fm) = fractional_scaling_manager {
            fm.get_fractional_scale(&surface, qh, ());
        }

        Ok(Self {
            clipboard_sentinel: format!("{SPYGLASS_CLIPBOARD_MIME}-{}", std::process::id()),
            active_source: None,
            clipboard_offer: None,
            latest_input_serial: None,
            data_device,
            data_device_manager,
            wants_tearing: matches!(preferred_presentation_hint, PresentationHint::Async)
                && tearing_control.is_some(),
            compositor,
            frame_pending: false,
            pending_configure_commit: false,
            events: Vec::new(),
            window: HostWindow {
                pending_size: None,
                pending_states: None,
                last_windowed_logical: None,
                is_fullscreen: false,
                phase: Phase::Created,
                // xdg_surface,
                xdg_toplevel,
                xdg_decoration,
            },
            connection,
            surface,
            dirty: false,
            outputs,
            entered_output: None,
            viewport,
            // tearing_control,
            bg_colour: initial.background,
            presenter,
            seat,
            pointer: None,
            keyboard: None,
            relative_pointer_manager,
            relative_pointer: None,
            pointer_locked: false,
            locked_pointer: None,
            pointer_constraints,
            qh: qh.clone(),
            latest_wl_pointer_enter_serial: None,
            pointer_warp,
            latest_pointer_pos: None,
            pointer_pending_unlock: false,
            xkb_state,
            fractional_scale_120: None,
            scale_120,
            cursor_config: initial.cursor.clone(),
            cursor_scale_120: scale_120,
            cursor_theme,
            cursor_icon: CursorIcon::Default,
        })
    }

    pub(crate) fn dmabuf_formats(&self) -> FormatSet {
        self.presenter.renderer.dmabuf_formats()
    }

    pub(crate) const fn main_device(&self) -> Option<u64> {
        self.presenter.main_device
    }

    fn push_event(&mut self, event: HostEvent) {
        let locked = self.pointer_locked;
        self.events.push((event, locked));
    }

    pub(crate) fn drain_events(&mut self) -> Vec<(HostEvent, bool)> {
        std::mem::take(&mut self.events)
    }

    pub(crate) const fn is_created(&self) -> bool {
        matches!(self.window.phase, Phase::Created)
    }

    pub(crate) fn show(&mut self) {
        debug_assert_eq!(self.window.phase, Phase::Created);

        self.surface.attach(None, 0, 0);
        self.surface.commit();

        self.window.phase = Phase::Showing;
    }

    fn on_toplevel_configure(&mut self, width: i32, height: i32, states: &[u8]) {
        let states: Vec<State> = states
            .as_chunks::<4>()
            .0
            .iter()
            .filter_map(|chunk| {
                let raw = u32::from_ne_bytes(*chunk);
                State::try_from(raw).ok()
            })
            .collect();

        debug!(
            width,
            height,
            ?states,
            frame_pending = self.frame_pending,
            "host toplevel configure"
        );

        let is_fullscreen = states.contains(&State::Fullscreen);
        let pending_was_fullscreen = self
            .window
            .pending_states
            .as_ref()
            .map_or(self.window.is_fullscreen, |s| {
                s.contains(&State::Fullscreen)
            });
        let mapped_logical = match self.window.phase {
            Phase::Mapped { logical, .. } => Some(logical),
            _ => None,
        };

        let base = if is_fullscreen {
            self.window
                .pending_size
                .or(mapped_logical)
                .unwrap_or_else(|| Size::new(640, 480))
        } else if pending_was_fullscreen {
            // transitioning out of fullscreen with 0x0: ignore fullscreen sizes
            self.window
                .last_windowed_logical
                .unwrap_or_else(|| Size::new(640, 480))
        } else {
            self.window
                .pending_size
                .or(self.window.last_windowed_logical)
                .or(mapped_logical)
                .unwrap_or_else(|| Size::new(640, 480))
        };

        self.window.pending_size = Some(Size::new(
            if width > 0 { width } else { base.w },
            if height > 0 { height } else { base.h },
        ));
        self.window.pending_states = Some(states);
    }

    fn update_opaque_region(&self, size: Size<i32, Logical>) {
        let region = self.compositor.create_region(&self.qh, ());
        region.add(0, 0, size.w, size.h);
        self.surface.set_opaque_region(Some(&region));
        region.destroy();
    }

    // gets the correct scale, ignoring integer scale if we have received a fractional scale
    const fn get_scale_120(&self) -> i32 {
        if let Some(fractional) = self.fractional_scale_120 {
            fractional
        } else {
            self.scale_120
        }
    }

    fn apply_scale(&mut self) -> Result<(), SpyglassError> {
        if let Err(err) = self.set_cursor_config(self.cursor_config.clone()) {
            warn!(?err, "failed to reload cursor for new scale");
        }

        let Phase::Mapped { physical, logical } = self.window.phase else {
            return Ok(());
        };

        let new_physical = to_physical(logical, self.get_scale_120());

        if new_physical == physical {
            return Ok(());
        }

        self.window.phase = Phase::Mapped {
            physical: new_physical,
            logical,
        };
        self.dirty = true;
        self.push_event(HostEvent::Configure {
            size: new_physical,
            states: None,
        });
        self.presenter.resize(new_physical)?;

        Ok(())
    }

    fn on_xdg_surface_configure(&mut self, xdg_surface: &XdgSurface, serial: u32) {
        let logical = self
            .window
            .pending_size
            .take()
            .or(if let Phase::Mapped { logical, .. } = self.window.phase {
                Some(logical)
            } else {
                None
            })
            .unwrap_or_else(|| Size::new(640, 480));

        let states = self.window.pending_states.take();
        if let Some(ref states) = states {
            self.window.is_fullscreen = states.contains(&State::Fullscreen);
        }
        if !self.window.is_fullscreen {
            self.window.last_windowed_logical = Some(logical);
        }

        self.update_opaque_region(logical);

        xdg_surface.set_window_geometry(0, 0, logical.w, logical.h);
        self.viewport.set_destination(logical.w, logical.h);
        xdg_surface.ack_configure(serial);

        let (previous_physical, previous_logical) = match self.window.phase {
            Phase::Mapped { physical, logical } => (Some(physical), Some(logical)),
            _ => (None, None),
        };

        let physical = to_physical(logical, self.get_scale_120());

        self.window.phase = Phase::Mapped { physical, logical };

        // todo bubble this somehow
        let _ = self.presenter.resize(physical);

        if previous_physical != Some(physical) || states.is_some() {
            self.push_event(HostEvent::Configure {
                size: physical,
                states,
            });
        }

        if previous_physical == Some(physical) {
            // self.present already commits, so this is in the else branch to prevent double commit
            self.surface.commit();
            self.pending_configure_commit = false;
        } else if previous_physical.is_none() {
            // paint the background so the surface has something to show
            self.present(&[], OverlayTextures::default(), &[]);
        } else {
            self.pending_configure_commit = true;
        }

        if previous_physical != Some(physical) || previous_logical != Some(logical) {
            self.dirty = true;
        }
    }

    fn output_changed(&mut self, output: &WlOutput) {
        self.entered_output = Some(output.clone());

        if self.entered_output.as_ref() != Some(output) {
            return;
        }

        let info = match self.outputs.get(output) {
            Some(info) => info.lock().unwrap().clone(),
            None => return,
        };

        self.push_event(HostEvent::Output(info));
    }

    pub(crate) fn apply(&mut self, req: GuestRequest) {
        match req {
            GuestRequest::PointerLock { is_locked: true } => self.lock_pointer(),
            // unlocking is deferred until the end of the request batch
            GuestRequest::PointerLock { is_locked: false } => self.pointer_pending_unlock = true,
            GuestRequest::PointerWarp {
                guest_local,
                guest_size,
            } => self.warp_pointer(guest_local, guest_size),
            GuestRequest::Fullscreen => {
                debug!("requesting host fullscreen");
                self.window
                    .xdg_toplevel
                    .set_fullscreen(self.entered_output.as_ref());
            }
            GuestRequest::UnFullscreen => {
                debug!("requesting host unfullscreen");
                self.window.xdg_toplevel.unset_fullscreen();
            }
            GuestRequest::SetClipboard { mime_types } => {
                let (Some(data_device), Some(serial)) =
                    (&self.data_device, self.latest_input_serial)
                else {
                    return;
                };

                let source = self.data_device_manager.create_data_source(&self.qh, ());
                source.offer(self.clipboard_sentinel.clone());

                for mime_type in mime_types {
                    if mime_type != self.clipboard_sentinel {
                        source.offer(mime_type);
                    }
                }

                data_device.set_selection(Some(&source), serial);

                if let Some(old) = self.active_source.replace(source) {
                    old.destroy();
                }
            }
            GuestRequest::ClearClipboard => {
                if let Some(ref data_device) = self.data_device
                    && let Some(latest_input_serial) = self.latest_input_serial
                    && let Some(old) = self.active_source.take()
                {
                    data_device.set_selection(None, latest_input_serial);
                    old.destroy();
                }
            }
            GuestRequest::ReceiveClipboard { mime_type, fd } => {
                if let Some(ref offer) = self.clipboard_offer {
                    offer.receive(mime_type, fd.as_fd());
                }
            }
            GuestRequest::SetCursorIcon(icon) => {
                let _ = self.set_cursor_icon(icon).inspect_err(|err| {
                    error!(?err, "failed to set cursor icon after a guest requested it");
                });
            }
        }
    }

    /// Applies an unlock deferred by [`Self::apply`].
    ///
    /// Minecraft requests an unlock and a pointer move hint right afterwards, so we need to batch
    /// these two together otherwise [`Self::warp_pointer`] will fail to send a constraint position
    /// hint.
    pub(crate) fn flush_pending_unlock(&mut self) {
        if !self.pointer_pending_unlock {
            return;
        }

        self.pointer_pending_unlock = false;
        self.unlock_pointer();
    }

    fn warp_pointer(&mut self, pos: Point<f64, Logical>, guest_size: Size<i32, Logical>) {
        let Some(serial) = self.latest_wl_pointer_enter_serial else {
            error!("could not warp pointer: no serial");
            return;
        };

        let Some(ref pointer) = self.pointer else {
            error!("could not warp pointer: no pointer");
            return;
        };

        let Phase::Mapped { physical, logical } = self.window.phase else {
            error!("could not warp pointer: host window has not gotten a Mapped size yet");
            return;
        };

        let guest_phys: Size<i32, Physical> = crate::compositor::fit::retag(guest_size);
        let pos_phys = Fit::centred(physical, guest_phys).guest_to_host(Point::new(pos.x, pos.y));
        let x = (pos_phys.x * f64::from(logical.w) / f64::from(physical.w))
            .clamp(0.0, f64::from(logical.w));
        let y = (pos_phys.y * f64::from(logical.h) / f64::from(physical.h))
            .clamp(0.0, f64::from(logical.h));

        self.latest_pointer_pos = Some(Point::new(x, y));

        if let Some(ref warp) = self.pointer_warp {
            debug!("warped via WpPointerWarpV1");
            warp.warp_pointer(&self.surface, pointer, x, y, serial);
            return;
        }

        if let Some(ref lock) = self.locked_pointer {
            debug!("warped via set_cursor_position_hint");
            lock.set_cursor_position_hint(x, y);
            // the cursor position hint does not send unless surface is committed
            self.surface.commit();
            return;
        }

        error!("could not warp pointer: no locked pointer");
    }

    fn hide_cursor(&self) {
        let Some(ref pointer) = self.pointer else {
            debug!("could not hide cursor: no pointer");
            return;
        };

        let Some(serial) = self.latest_wl_pointer_enter_serial else {
            debug!("could not hide cursor: no previous wl_pointer enter serial");
            return;
        };

        pointer.set_cursor(serial, None, 0, 0);
    }

    const fn show_cursor(&mut self) {
        if !self.pointer_locked {
            self.dirty = true;
        }
    }

    fn lock_pointer(&mut self) {
        // a re-lock cancels any deferred lock
        self.pointer_pending_unlock = false;

        if self.pointer_locked && self.locked_pointer.is_some() {
            self.hide_cursor();
            return;
        }

        if let Some(old) = self.locked_pointer.take() {
            old.destroy();
        }

        let Some(pointer) = self.pointer.clone() else {
            error!("could not lock pointer, missing pointer global");
            return;
        };

        let Some(constraints) = self.pointer_constraints.clone() else {
            error!("could not lock pointer, missing pointer constraints global");
            return;
        };

        let locked = constraints.lock_pointer(
            &self.surface,
            &pointer,
            None,
            zwp_pointer_constraints_v1::Lifetime::Persistent,
            &self.qh,
            (),
        );

        debug!("locked cursor");

        self.locked_pointer = Some(locked);
        self.hide_cursor();
    }

    pub fn unlock_pointer(&mut self) {
        if let Some(locked) = self.locked_pointer.take() {
            locked.destroy();
            self.pointer_locked = false;
        }

        self.show_cursor();
    }

    pub(crate) fn pointer_enter_event(&self) -> Option<HostEvent> {
        let pos = self.latest_pointer_pos?;
        let (pos, host_size) = self.to_host_pointer_pos(pos);
        Some(HostEvent::PointerEnter { pos, host_size })
    }

    fn to_host_pointer_pos(
        &self,
        pos: Point<f64, Logical>,
    ) -> (Point<f64, Physical>, Option<Size<i32, Physical>>) {
        match self.window.phase {
            Phase::Mapped { logical, physical } => {
                let sx = f64::from(physical.w) / f64::from(logical.w);
                let sy = f64::from(physical.h) / f64::from(logical.h);
                (Point::new(pos.x * sx, pos.y * sy), Some(physical))
            }
            _ => (Point::new(pos.x, pos.y), None),
        }
    }

    pub(crate) fn set_cursor_config(&mut self, config: CursorConfig) -> Result<(), SpyglassError> {
        let scale = self.get_scale_120();

        if self.cursor_config == config && self.cursor_scale_120 == scale {
            return Ok(());
        }

        let theme = load_xcursor_theme(&config);
        let default_path = resolve_cursor_path(&config, &theme, CursorIcon::Default)?;
        let default_image = load_cursor_from_path(&default_path, &config, scale)?;

        let cache = self.presenter.cursor_cache_mut();
        cache.clear();
        cache.insert_path(default_path.clone(), default_image)?;
        cache.map_icon(CursorIcon::Default, default_path);

        self.cursor_config = config;
        self.cursor_scale_120 = scale;
        self.cursor_theme = theme;

        if self.cursor_icon != CursorIcon::Default
            && let Err(err) = self.ensure_cursor_loaded(self.cursor_icon)
        {
            warn!(?err, icon = ?self.cursor_icon, "failed to load active cursor icon, falling back to default");
        }

        self.presenter
            .cursor_cache_mut()
            .set_active(self.cursor_icon);

        if !self.pointer_locked {
            self.dirty = true;
        }

        Ok(())
    }

    pub(crate) fn set_cursor_icon(&mut self, icon: CursorIcon) -> Result<(), SpyglassError> {
        if self.cursor_icon == icon {
            return Ok(());
        }

        self.ensure_cursor_loaded(icon)?;
        self.cursor_icon = icon;
        self.presenter.cursor_cache_mut().set_active(icon);

        if !self.pointer_locked {
            self.dirty = true;
        }

        Ok(())
    }

    fn ensure_cursor_loaded(&mut self, icon: CursorIcon) -> Result<(), SpyglassError> {
        if self.presenter.cursor_cache().has_icon(icon) {
            return Ok(());
        }

        let path = match resolve_cursor_path(&self.cursor_config, &self.cursor_theme, icon) {
            Ok(path) => path,
            Err(_) if icon != CursorIcon::Default => {
                if let Some(default_path) = self
                    .presenter
                    .cursor_cache()
                    .icon_path(CursorIcon::Default)
                    .cloned()
                {
                    self.presenter
                        .cursor_cache_mut()
                        .map_icon(icon, default_path);
                }
                return Ok(());
            }
            Err(err) => return Err(err),
        };

        if !self.presenter.cursor_cache().has_path(&path) {
            let image = load_cursor_from_path(&path, &self.cursor_config, self.cursor_scale_120)?;
            self.presenter
                .cursor_cache_mut()
                .insert_path(path.clone(), image)?;
        }

        self.presenter.cursor_cache_mut().map_icon(icon, path);

        Ok(())
    }

    pub(crate) fn set_bg(&mut self, colour: Rgb<u8>) {
        self.bg_colour = colour;

        if let Phase::Mapped { logical, .. } = self.window.phase {
            self.update_opaque_region(logical);
        }
    }

    pub(crate) fn present(
        &mut self,
        objects: &[SceneObject],
        textures: OverlayTextures,
        egui_data: &[DebugWindow],
    ) {
        let Phase::Mapped {
            physical, logical, ..
        } = self.window.phase
        else {
            return;
        };

        let request_frame = !self.frame_pending;
        let cursor_position = self.latest_pointer_pos.filter(|_| !self.pointer_locked);

        let result = self.presenter.draw(
            &self.surface,
            &self.qh,
            request_frame,
            (physical, logical),
            objects,
            self.bg_colour,
            textures,
            egui_data,
            cursor_position,
        );
        self.finish_present(request_frame, result);
    }

    pub(crate) fn present_visual_edit(
        &mut self,
        objects: &[SceneObject],
        textures: OverlayTextures,
        build_ui: impl FnMut(&mut egui::Ui, egui::TextureId, Size<i32, Physical>),
    ) {
        let Phase::Mapped {
            physical, logical, ..
        } = self.window.phase
        else {
            return;
        };

        let request_frame = !self.frame_pending;
        let cursor_position = self.latest_pointer_pos.filter(|_| !self.pointer_locked);

        let result = self.presenter.draw_visual_edit(
            &self.surface,
            &self.qh,
            request_frame,
            (physical, logical),
            objects,
            self.bg_colour,
            textures,
            cursor_position,
            build_ui,
        );
        self.finish_present(request_frame, result);
    }

    fn finish_present(&mut self, request_frame: bool, result: Result<(), SpyglassError>) {
        if let Err(err) = result {
            error!(error = ?err, "failed to present frame");
            return;
        }

        if request_frame {
            self.frame_pending = true;
        }
        self.pending_configure_commit = false;
        self.dirty = false;
    }

    pub(crate) const fn wants_frame(&self) -> bool {
        if !matches!(self.window.phase, Phase::Mapped { .. }) {
            return false;
        }

        // when preferring tearing, we do not care for !frame_pending. just present anyway.
        if self.wants_tearing && self.window.is_fullscreen {
            return self.pending_configure_commit || self.dirty;
        }

        self.pending_configure_commit || (self.dirty && !self.frame_pending)
    }

    pub(crate) const fn is_pointer_locked(&self) -> bool {
        self.pointer_locked
    }
}

impl Dispatch<WlOutput, Arc<Mutex<OutputInfo>>> for Host {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: <WlOutput as Proxy>::Event,
        info: &Arc<Mutex<OutputInfo>>,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        let mut info = info.lock().unwrap();

        match event {
            wl_output::Event::Geometry {
                physical_width,
                physical_height,
                subpixel,
                make,
                model,
                transform,
                ..
            } => {
                info.physical = Size::new(physical_width, physical_height);
                info.subpixel = subpixel.into_result().ok();
                info.make = make;
                info.model = model;
                info.transform = transform.into_result().ok();
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                refresh,
            } => {
                let mode = Mode {
                    size: (width, height).into(),
                    refresh,
                };
                let flags = flags
                    .into_result()
                    .unwrap_or_else(|_| wl_output::Mode::empty());

                if flags.contains(wl_output::Mode::Current) {
                    info.mode = Some(mode);
                }
                if flags.contains(wl_output::Mode::Preferred) {
                    info.preferred = Some(mode);
                }
            }
            wl_output::Event::Scale { factor } => info.scale = factor,
            wl_output::Event::Name { name } => info.name = Some(name),
            wl_output::Event::Description { description } => info.description = Some(description),
            wl_output::Event::Done => {
                drop(info);
                state.output_changed(output);
            }
            _ => todo!(),
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Host {
    fn event(
        state: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => {
                state.on_toplevel_configure(width, height, &states);
            }
            xdg_toplevel::Event::Close => state.push_event(HostEvent::Close),
            _ => {}
        }
    }
}

impl Dispatch<XdgSurface, ()> for Host {
    fn event(
        state: &mut Self,
        proxy: &XdgSurface,
        event: <XdgSurface as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            state.on_xdg_surface_configure(proxy, serial);
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Host {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            trace!(?interface, "got global");
            if interface == WlOutput::interface().name {
                let info = Arc::new(Mutex::new(OutputInfo::default()));

                state
                    .outputs
                    .insert(bind_output(registry, name, version, qh, &info), info);

                debug!("hotplugged WlOutput");
            } else if interface == WlSeat::interface().name {
                let seat = registry.bind::<WlSeat, _, _>(name, version.min(5), qh, ());

                if let Some(old) = state.data_device.take() {
                    old.release();
                }
                if let Some(old) = state.clipboard_offer.take() {
                    old.destroy();
                }
                if let Some(old) = state.active_source.take() {
                    old.destroy();
                }
                state.latest_input_serial = None;

                state.data_device = Some(state.data_device_manager.get_data_device(&seat, qh, ()));

                debug!(?seat, "hotswapped to new seat");
                state.seat = Some(seat);
            }
        }
    }
}

impl Dispatch<WlSeat, ()> for Host {
    fn event(
        state: &mut Self,
        proxy: &WlSeat,
        event: <WlSeat as Proxy>::Event,
        (): &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capability),
        } = event
        {
            if capability.contains(wl_seat::Capability::Pointer) {
                let pointer = proxy.get_pointer(qh, ());

                if let Some(manager) = &state.relative_pointer_manager {
                    state.relative_pointer = Some(manager.get_relative_pointer(&pointer, qh, ()));
                }

                state.pointer = Some(pointer);
            }

            if capability.contains(wl_seat::Capability::Keyboard) {
                if state.keyboard.is_some() {
                    warn!("replaced keyboard");
                }

                state.keyboard = Some(proxy.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for Host {
    #[expect(clippy::too_many_lines)]
    fn event(
        state: &mut Self,
        pointer: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                serial,
                ..
            } => {
                pointer.set_cursor(serial, None, 0, 0);

                let logical_pos = Point::new(surface_x, surface_y);
                state.latest_wl_pointer_enter_serial = Some(serial);
                state.latest_pointer_pos = Some(logical_pos);
                state.presenter.egui_context.set_pos(Some(logical_pos));

                let (pos, host_size) = state.to_host_pointer_pos(logical_pos);

                state.push_event(HostEvent::PointerEnter { pos, host_size });

                if !state.pointer_locked {
                    state.dirty = true;
                }
            }
            wl_pointer::Event::Leave { .. } => {
                state.push_event(HostEvent::PointerLeave);
                state.presenter.egui_context.set_pos(None);
                state.latest_pointer_pos = None;
                if !state.pointer_locked {
                    state.dirty = true;
                }
            }
            wl_pointer::Event::Motion {
                time,
                surface_x,
                surface_y,
            } => {
                let logical_pos = Point::new(surface_x, surface_y);
                state.latest_pointer_pos = Some(logical_pos);
                state.presenter.egui_context.set_pos(Some(logical_pos));

                let (pos, host_size) = state.to_host_pointer_pos(logical_pos);

                state.push_event(HostEvent::PointerMotion {
                    time,
                    host_size,
                    pos,
                });

                if !state.pointer_locked {
                    state.dirty = true;
                }
            }
            wl_pointer::Event::Button {
                time,
                button,
                state: WEnum::Value(button_state),
                serial,
            } => {
                state.latest_input_serial = Some(serial);
                state.push_event(HostEvent::PointerButton {
                    time,
                    button,
                    state: button_state,
                });
                state.presenter.egui_context.push_button(
                    (button, button_state == ButtonState::Pressed),
                    state.xkb_state.lock().unwrap().held_modifiers(),
                );
            }
            wl_pointer::Event::Axis {
                time,
                axis: WEnum::Value(axis),
                value,
            } => {
                #[expect(clippy::cast_possible_truncation)]
                state
                    .presenter
                    .egui_context
                    .receive_scroll(axis, value as f32);

                state.push_event(HostEvent::PointerAxis {
                    axis,
                    value,
                    time,
                    steps: None,
                });
            }
            wl_pointer::Event::Frame => state.push_event(HostEvent::PointerFrame),
            wl_pointer::Event::AxisSource {
                axis_source: WEnum::Value(axis_source),
            } => state.push_event(HostEvent::PointerAxisSource { axis_source }),
            wl_pointer::Event::AxisStop {
                time,
                axis: WEnum::Value(axis),
            } => state.push_event(HostEvent::PointerAxisStop { time, axis }),
            wl_pointer::Event::AxisDiscrete {
                axis: WEnum::Value(axis),
                discrete,
            } => state.push_event(HostEvent::PointerAxis {
                axis,
                value: 0.0,
                time: 0,
                steps: Some(discrete * 120),
            }),
            wl_pointer::Event::AxisValue120 {
                axis: WEnum::Value(axis),
                value120,
            } => state.push_event(HostEvent::PointerAxis {
                axis,
                value: 0.0,
                time: 0,
                steps: Some(value120),
            }),
            wl_pointer::Event::AxisRelativeDirection {
                axis: WEnum::Value(axis),
                direction: WEnum::Value(direction),
            } => state.push_event(HostEvent::PointerAxisRelativeDirection { axis, direction }),
            wl_pointer::Event::Warp {
                surface_x: _,
                surface_y: _,
            }
            | _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Host {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(format),
                fd,
                size,
            } => {
                if format != wl_keyboard::KeymapFormat::XkbV1 {
                    return;
                }

                let keymap = state.xkb_state.lock().unwrap().set_keymap(fd, size);
                if let Some(keymap_string) = keymap {
                    state.push_event(HostEvent::KeyboardKeymap(keymap_string));
                }
            }
            wl_keyboard::Event::Enter { keys, serial, .. } => {
                state.push_event(HostEvent::KeyboardEnter { _keys: keys });
                state.latest_input_serial = Some(serial);
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(key_state),
                time,
                serial,
                ..
            } => {
                state.latest_input_serial = Some(serial);
                state.push_event(HostEvent::KeyboardKey {
                    key,
                    state: key_state,
                    time,
                });

                let (sym, mods, text) = {
                    let xkb = state.xkb_state.lock().unwrap();
                    (
                        xkb.key_get_one_sym(key),
                        xkb.held_modifiers(),
                        (key_state == KeyState::Pressed)
                            .then(|| xkb.key_get_utf8(key))
                            .flatten(),
                    )
                };

                if let Some(sym) = sym {
                    state.presenter.egui_context.push_key(
                        sym,
                        key_state == KeyState::Pressed,
                        mods,
                    );
                }

                if let Some(text) = text {
                    state.presenter.egui_context.push_text(text);
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                state.xkb_state.lock().unwrap().update_mods(
                    mods_depressed,
                    mods_latched,
                    mods_locked,
                    group,
                );

                state.push_event(HostEvent::KeyboardModifiers {
                    mods_depressed,
                    mods_latched,
                    mods_locked,
                    group,
                });

                let xkb_state = state.xkb_state.lock().unwrap();

                if let Some(mods) = xkb_state.held_modifiers() {
                    state.presenter.egui_context.set_modifiers(mods);
                }
            }
            wl_keyboard::Event::Leave {
                serial: _,
                surface: _,
            } => {
                if let Some(old) = state.clipboard_offer.take() {
                    old.destroy();
                }
                state.push_event(HostEvent::KeyboardLeave);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.push_event(HostEvent::RepeatInfo { rate, delay });
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSurface, ()> for Host {
    fn event(
        state: &mut Self,
        _surface: &WlSurface,
        event: wl_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::Enter { output } => {
                state.output_changed(&output);
            }
            wl_surface::Event::Leave { output }
                if state.entered_output.as_ref() == Some(&output) =>
            {
                state.entered_output = None;
            }
            wl_surface::Event::PreferredBufferScale { factor } if factor > 0 => {
                state.scale_120 = factor * 120;
                let _ = state.apply_scale();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpRelativePointerManagerV1, ()> for Host {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpRelativePointerManagerV1,
        _event: <ZwpRelativePointerManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        // todo
    }
}

impl Dispatch<ZwpRelativePointerV1, ()> for Host {
    fn event(
        state: &mut Self,
        _proxy: &ZwpRelativePointerV1,
        event: <ZwpRelativePointerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion {
            dx,
            dy,
            dx_unaccel,
            dy_unaccel,
            utime_hi,
            utime_lo,
        } = event
        {
            // combine two u32's
            let time = (u64::from(utime_hi) << 32) | u64::from(utime_lo);

            state.push_event(HostEvent::PointerRelativeMotion {
                delta: Point::new(dx, dy),
                delta_unaccel: Point::new(dx_unaccel, dy_unaccel),
                time,
            });
        }
    }
}

fn bind<I>(globals: &GlobalList, qh: &QueueHandle<Host>) -> Result<I, SpyglassError>
where
    I: Proxy + 'static + Global,
    Host: Dispatch<I, ()>,
{
    let name = I::interface().name;
    globals
        .bind(qh, I::MIN_VERSION..=I::interface().version, ())
        .map_err(|e| SpyglassError::HostBindError {
            name,
            min_version: I::MIN_VERSION,
            source: e,
        })
}

// binds a WlOutput with a minimum version of v4
fn bind_output(
    registry: &WlRegistry,
    name: u32,
    version: u32,
    qh: &QueueHandle<Host>,
    info: &Arc<Mutex<OutputInfo>>,
) -> WlOutput {
    registry.bind(
        name,
        // require minimum of wl_output v4 for name and description
        version.min(4),
        qh,
        Arc::clone(info),
    )
}

delegate_noop!(Host: WlCompositor);
delegate_noop!(Host: WlDataDeviceManager);
delegate_noop!(Host: WlSubcompositor);
delegate_noop!(Host: WpViewporter);
delegate_noop!(Host: WpViewport);
delegate_noop!(Host: ignore WpTearingControlV1);
delegate_noop!(Host: WpTearingControlManagerV1);
delegate_noop!(Host: WpAlphaModifierV1);
delegate_noop!(Host: WpCursorShapeManagerV1);
delegate_noop!(Host: WpLinuxDrmSyncobjManagerV1);
delegate_noop!(Host: ZxdgDecorationManagerV1);
delegate_noop!(Host: ignore ZwpLinuxDmabufV1);
delegate_noop!(Host: WpCursorShapeDeviceV1);
delegate_noop!(Host: WpPointerWarpV1);
delegate_noop!(Host: WlRegion);
delegate_noop!(Host: ignore ZxdgToplevelDecorationV1);
delegate_noop!(Host: WpFractionalScaleManagerV1);

impl Dispatch<XdgWmBase, ()> for Host {
    fn event(
        _: &mut Self,
        base: &XdgWmBase,
        event: xdg_wm_base::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<ZwpPointerConstraintsV1, ()> for Host {
    fn event(
        _state: &mut Self,
        _proxy: &ZwpPointerConstraintsV1,
        _event: <ZwpPointerConstraintsV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        // the manager object never emits events
    }
}

impl Dispatch<ZwpLockedPointerV1, ()> for Host {
    fn event(
        state: &mut Self,
        proxy: &ZwpLockedPointerV1,
        event: <ZwpLockedPointerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if state.locked_pointer.as_ref() != Some(proxy) {
            return;
        }

        match event {
            zwp_locked_pointer_v1::Event::Locked => {
                state.push_event(HostEvent::PointerLocked);
                state.pointer_locked = true;
                state.dirty = true;
            }
            zwp_locked_pointer_v1::Event::Unlocked => {
                if state.pointer_locked {
                    state.push_event(HostEvent::PointerUnlocked);
                }

                state.pointer_locked = false;
                state.dirty = true;
            }
            _ => {}
        }
    }
}

// currently only wl_surface::frame is using this
// replace () if more things need callbacks
impl Dispatch<WlCallback, ()> for Host {
    fn event(
        state: &mut Self,
        _proxy: &WlCallback,
        event: <WlCallback as Proxy>::Event,
        (): &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.frame_pending = false;
        }
    }
}

impl Dispatch<WpFractionalScaleV1, ()> for Host {
    fn event(
        state: &mut Self,
        _proxy: &WpFractionalScaleV1,
        event: <WpFractionalScaleV1 as Proxy>::Event,
        (): &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && scale > 0
        {
            state.fractional_scale_120 = Some(scale.cast_signed());
            let _ = state.apply_scale();
        }
    }
}

impl Dispatch<WlDataOffer, Mutex<Vec<String>>> for Host {
    fn event(
        _state: &mut Self,
        _proxy: &WlDataOffer,
        event: <WlDataOffer as Proxy>::Event,
        list: &Mutex<Vec<String>>,
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            list.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<WlDataDevice, ()> for Host {
    fn event(
        state: &mut Self,
        _proxy: &WlDataDevice,
        event: <WlDataDevice as Proxy>::Event,
        (): &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = state.clipboard_offer.take() {
                    old.destroy();
                }

                if let Some(offer) = id {
                    let mime_types = offer
                        .data::<Mutex<Vec<String>>>()
                        .map_or_default(|x| x.lock().unwrap().clone());

                    if mime_types.contains(&state.clipboard_sentinel) {
                        // ignore the host compositor echoing back our own selection
                        offer.destroy();
                        return;
                    }

                    state.clipboard_offer = Some(offer);
                    state.push_event(HostEvent::ClipboardSelection { mime_types });
                } else if state.active_source.is_none() {
                    state.push_event(HostEvent::ClipboardClear);
                }
            }
            wl_data_device::Event::Enter { id: Some(id), .. } => {
                // ignore dnd
                id.destroy();
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(Host, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Mutex::new(Vec::new())),
    ]);
}

impl Dispatch<WlDataSource, ()> for Host {
    fn event(
        state: &mut Self,
        proxy: &WlDataSource,
        event: <WlDataSource as Proxy>::Event,
        (): &(),
        _conn: &Connection,
        _qhandle: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if state.active_source.as_ref() == Some(proxy)
                    && mime_type != state.clipboard_sentinel
                {
                    state.push_event(HostEvent::ClipboardSend { mime_type, fd });
                }
            }
            wl_data_source::Event::Cancelled if state.active_source.as_ref() == Some(proxy) => {
                state.active_source = None;
                proxy.destroy();
            }
            _ => {}
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn to_physical(logical: Size<i32, Logical>, scale_120: i32) -> Size<i32, Physical> {
    let w = ((i64::from(logical.w) * i64::from(scale_120) + 60) / 120).max(1);
    let h = ((i64::from(logical.h) * i64::from(scale_120) + 60) / 120).max(1);
    Size::new(w as i32, h as i32)
}

const DEFAULT_CURSOR_SIZE: NonZeroU32 = NonZeroU32::new(24).unwrap();

fn cursor_theme_name(config: &CursorConfig) -> String {
    config
        .name
        .clone()
        .unwrap_or_else(|| std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".to_string()))
}

fn load_xcursor_theme(config: &CursorConfig) -> xcursor::CursorTheme {
    xcursor::CursorTheme::load(&cursor_theme_name(config))
}

fn resolve_cursor_path(
    config: &CursorConfig,
    cursor_theme: &xcursor::CursorTheme,
    icon: CursorIcon,
) -> Result<std::path::PathBuf, SpyglassError> {
    let theme_name = || cursor_theme_name(config);

    config
        .overrides
        .get(icon.name())
        .or(config.wildcard.as_ref())
        .map_or_else(
            || {
                std::iter::once(icon.name())
                    .chain(icon.alt_names().iter().copied())
                    .find_map(|x| cursor_theme.load_icon(x))
                    .ok_or_else(|| SpyglassError::InvalidCursorConfig {
                        field: "cursor-theme",
                        value: theme_name(),
                        reason: format!("theme has no `{}` cursor icon", icon.name()),
                    })
            },
            |icon| {
                Ok(cursor_theme
                    .load_icon(icon)
                    .unwrap_or_else(|| PathBuf::from(icon)))
            },
        )
}

/// "peeks" (not really) the ico file and returns it's bit depth
fn bits_per_pixel(entry: &ico::IconDirEntry) -> u16 {
    let data = Cursor::new(entry.data());
    let color = if entry.is_png() {
        PngDecoder::new(data).map(|d| d.original_color_type())
    } else {
        BmpDecoder::new_without_file_header(data).map(|d| d.original_color_type())
    };
    color.map_or(0, |c| c.bits_per_pixel())
}

fn load_cursor_from_path(
    icon_path: &std::path::Path,
    config: &CursorConfig,
    scale: i32,
) -> Result<CursorImage, SpyglassError> {
    let cursor_data = fs::read(icon_path).map_err(|error| SpyglassError::ImageReadError {
        error,
        path: icon_path.to_path_buf().into(),
    })?;
    let mut cursor = Cursor::new(cursor_data);

    let base_size = config.size.unwrap_or_else(|| {
        std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|val| val.parse().ok())
            .unwrap_or(DEFAULT_CURSOR_SIZE)
    });

    let target = base_size.get().saturating_mul(scale.max(1).cast_unsigned());

    let (w, h, size, data, xhot, yhot, pixels_type) =
        if let Ok(dir) = ico::IconDir::read(&mut cursor) {
            if dir.resource_type() != ResourceType::Cursor {
                return Err(SpyglassError::NonCursorIco(icon_path.to_path_buf().into()));
            }

            let nominal = |width: u32| width.saturating_mul(3) / 4;

            let (cursor_image, size, hotspot) = dir
                .entries()
                .iter()
                .filter(|entry| entry.width() == entry.height())
                .map(|entry| (entry, nominal(entry.width())))
                .min_by_key(|(entry, size)| {
                    (
                        size.saturating_mul(120).abs_diff(target),
                        Reverse(*size),
                        // a cur file can contain many bit depths of the same size, so tie break on the
                        // highest.
                        Reverse(bits_per_pixel(entry)),
                    )
                })
                .and_then(|(entry, size)| entry.cursor_hotspot().map(|hot| (entry, size, hot)))
                .ok_or_else(|| SpyglassError::NoCursorIconError {
                    config: config.clone(),
                    icon_path: icon_path.to_path_buf().into(),
                })?;

            (
                cursor_image.width(),
                cursor_image.height(),
                size,
                cursor_image
                    .decode()
                    .map_err(|err| SpyglassError::FailXcursorParseError {
                        config: config.clone(),
                        err,
                    })?
                    .into_rgba_data(),
                u32::from(hotspot.0),
                u32::from(hotspot.1),
                CursorImagePixelsType::StraightAlpha,
            )
        } else {
            cursor.set_position(0);

            let cursor_images = parse_xcursor_stream(&mut cursor).map_err(|err| {
                SpyglassError::FailXcursorParseError {
                    config: config.clone(),
                    err,
                }
            })?;

            let cursor_image = cursor_images
                .into_iter()
                .min_by_key(|x| (x.size.saturating_mul(120).abs_diff(target), Reverse(x.size)))
                .ok_or_else(|| SpyglassError::NoCursorIconError {
                    config: config.clone(),
                    icon_path: icon_path.to_path_buf().into(),
                })?;

            // apparently, this is actually bgra.
            let mut data = cursor_image.pixels_rgba;
            for px in data.chunks_exact_mut(4) {
                px.swap(0, 2);
            }

            (
                cursor_image.width,
                cursor_image.height,
                cursor_image.size as u32,
                data,
                cursor_image.xhot,
                cursor_image.yhot,
                CursorImagePixelsType::Premultiplied,
            )
        };

    let pixels = RgbaImage::from_raw(w, h, data).ok_or(SpyglassError::CursorRgbaImageLoadError)?;

    Ok(CursorImage {
        size: Size::new(w.cast_signed(), h.cast_signed()),
        hotspot: Point::new(xhot, yhot),
        base_size,
        loaded_size: size,
        pixels,
        pixels_type,
    })
}
