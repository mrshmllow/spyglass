use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::Point,
    wayland::{
        compositor::with_states,
        shell::xdg::{ToplevelSurface, XdgToplevelSurfaceData},
    },
};
use wayland_protocols::xdg::shell::server::xdg_toplevel;

use crate::compositor::guest::ConfiguredState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestRole {
    /// Minecraft, displayed full screen and recieves most altered events
    Minecraft,
    /// Role given to ninjabrainbot and any spawned programs
    Overlay,
}

/// Represents a client window, which may be minecraft, ninjabrainbot, or something else
pub struct GuestWindow {
    pub placement_role: GuestRole,

    top_level: ToplevelSurface,
    last_configured: Option<ConfiguredState>,

    app_id: String,

    pub(crate) position: Point<i32, smithay::utils::Physical>,
}

impl GuestWindow {
    pub const fn new(top_level: ToplevelSurface, placement_role: GuestRole) -> Self {
        Self {
            placement_role,
            top_level,
            last_configured: None,
            app_id: String::new(),
            position: Point::new(0, 0),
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

            if desired.maximized {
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

    pub(crate) fn sync_xdg_metadata(&mut self) {
        with_states(self.top_level.wl_surface(), |states| {
            if let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>()
                && let Ok(guard) = data.lock()
                && let Some(ref app_id) = guard.app_id
            {
                self.app_id.clone_from(app_id);
            }
        });
    }

    pub(crate) const fn initial_configure_sent(&self) -> bool {
        self.last_configured.is_some()
    }
}
