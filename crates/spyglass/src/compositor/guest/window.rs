use std::sync::atomic::{AtomicU32, Ordering};

use backend_kdl::schema::Position;
use smithay::{
    backend::renderer::{
        Texture,
        element::{
            Kind,
            surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
        },
        glow::GlowRenderer,
        utils::with_renderer_surface_state,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Physical, Point, Rectangle, Size},
    wayland::{
        compositor::with_states,
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};
use wayland_protocols::xdg::shell::server::xdg_toplevel;

use crate::compositor::{
        fit::{self, Align, retag},
        guest::ConfiguredState,
    };

static GLOBAL_COUNT: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestRole {
    /// Minecraft, displayed full screen and receives most altered events
    Minecraft,
    /// Role given to ninjabrainbot and any spawned programs
    Overlay,
}

/// Represents a client window, which may be minecraft, ninjabrainbot, or something else
pub struct GuestWindow {
    // config engine window id
    pub id: u32,

    pub placement_role: GuestRole,

    top_level: ToplevelSurface,
    last_configured: Option<ConfiguredState>,
    pub(crate) initial_commit_received: bool,

    pub app_id: Option<String>,
    pub title: Option<String>,

    pub(crate) position: Point<i32, smithay::utils::Physical>,
    pub(crate) hidden: bool,

    /// the last handed out texture size
    last_rect: Option<Rectangle<i32, Physical>>,

    anchor: Option<Position>,
}

impl GuestWindow {
    pub fn new(top_level: ToplevelSurface, placement_role: GuestRole) -> Self {
        Self {
            id: GLOBAL_COUNT.fetch_add(1, Ordering::Relaxed),
            placement_role,
            top_level,
            last_configured: None,
            initial_commit_received: false,
            app_id: None,
            title: None,
            position: Point::new(20, 20),
            hidden: false,
            last_rect: None,
            anchor: None,
        }
    }

    pub fn surface(&self) -> &WlSurface {
        self.top_level.wl_surface()
    }

    #[expect(dead_code)]
    pub const fn top_level(&self) -> &ToplevelSurface {
        &self.top_level
    }

    pub fn send_xdg_close(&self) {
        self.top_level.send_close();
    }

    pub const fn invalidate_configure(&mut self) {
        self.last_configured = None;
    }

    pub fn configure_top_level(&mut self, desired: ConfiguredState) {
        // dont reconfigure over and over
        if self.last_configured == Some(desired) {
            return;
        }

        self.top_level.with_pending_state(|state| {
            state.size = desired.size;

            if desired.fullscreen {
                state.states.set(xdg_toplevel::State::Fullscreen);
            } else {
                state.states.unset(xdg_toplevel::State::Fullscreen);
            }

            if desired.maximised {
                state.states.set(xdg_toplevel::State::Maximized);
            } else {
                state.states.unset(xdg_toplevel::State::Maximized);
            }

            if desired.activated {
                state.states.set(xdg_toplevel::State::Activated);
            } else {
                state.states.unset(xdg_toplevel::State::Activated);
            }
        });

        self.top_level.send_configure();
        self.last_configured = Some(desired);
    }

    /// Returns true if the given surface matches the stored `top_level` `wl_surface`
    pub fn is_surface(&self, surface: &WlSurface) -> bool {
        self.top_level.wl_surface() == surface
    }

    /// Pulls `app_id` and `title` from the xdg toplevel state.
    ///
    /// Returns true if either of them changed.
    pub(crate) fn sync_xdg_metadata(&mut self) -> bool {
        with_states(self.top_level.wl_surface(), |states| {
            let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() else {
                return false;
            };
            let Ok(guard) = data.lock() else {
                return false;
            };

            let app_id_changed = if guard.app_id.is_some() && guard.app_id != self.app_id {
                self.app_id.clone_from(&guard.app_id);
                true
            } else {
                false
            };

            let title_changed = if guard.title.is_some() && guard.title != self.title {
                self.title.clone_from(&guard.title);
                true
            } else {
                false
            };

            app_id_changed || title_changed
        })
    }

    pub(crate) const fn initial_configure_sent(&self) -> bool {
        self.last_configured.is_some()
    }

    pub(crate) fn get_overlay_quad(
        &mut self,
        renderer: &mut GlowRenderer,
        alpha: f32,
        host_size: Option<Size<i32, Physical>>,
    ) -> Option<Vec<WaylandSurfaceRenderElement<GlowRenderer>>> {
        let surface = self.surface().clone();

        let Some((location, size)) = with_renderer_surface_state(&surface, |s| {
            if let Some(surface_size) = s.surface_size() {
                let surface_size = retag(surface_size);
                return Some((self.resolve_position(host_size, surface_size), surface_size));
            }

            None
        })
        .flatten() else {
            self.last_rect = None;

            return None;
        };

        self.last_rect = Some(Rectangle::new(location, size));

        let elements: Vec<WaylandSurfaceRenderElement<GlowRenderer>> =
            render_elements_from_surface_tree(
                renderer,
                &surface,
                location,
                1.0,
                alpha,
                Kind::Unspecified,
            );

        Some(elements)
    }

    // resolves the window position taking into account anchoring and anchor offsets.
    fn resolve_position(
        &self,
        host: Option<Size<i32, Physical>>,
        size: Size<i32, Physical>,
    ) -> Point<i32, Physical> {
        match (self.anchor, host) {
            (Some(pos), Some(host)) => {
                let align = Align::from_anchor(pos.anchor);
                fit::anchor(align, Rectangle::from_size(host), size).loc + Point::new(pos.x, pos.y)
            }
            (Some(pos), None) => Point::new(pos.x, pos.y),
            (None, _) => self.position,
        }
    }

    /// sets the position of the window.
    /// discards the request if it has been configured with some anchor
    pub(crate) const fn set_position(&mut self, position: Point<i32, Physical>) {
        if self.anchor.is_some() {
            return;
        }

        self.position = position;
        if let Some(ref mut rect) = self.last_rect {
            rect.loc = position;
        }
    }

    pub(crate) const fn set_anchor(&mut self, anchor: Option<Position>) {
        self.anchor = anchor;
    }

    pub(crate) const fn last_rect(&self) -> Option<Rectangle<i32, Physical>> {
        self.last_rect
    }
}
