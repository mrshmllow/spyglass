pub mod app;
pub mod colour;
pub mod fit;
mod guest;
mod host;
mod pointer;
mod process_manager;
mod satellite;
mod x11_bridge;

use crate::compositor::app::AppMode;
use crate::compositor::process_manager::ProcessManager;
use backend_kdl::schema::XkbLayout;
use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};

use calloop::EventLoop;
use smithay::reexports::wayland_server::Display;
use tracing::{debug, info, instrument};
use wayland_client::{Connection, globals::registry_queue_init};

use crate::compositor::pointer::RelativeMotionScaler;
use crate::compositor::satellite::Satellite;
use crate::compositor::x11_bridge::{X11Bridge, X11BridgeEvent};
use crate::compositor::{app::App, guest::Guest, host::Host};
use crate::config::ConfigEngine;
use crate::error::SpyglassError;
use crate::image_thread::ImageLoader;
use crate::ui::visual_edit::VisualEditor;

pub const APP_ID: &str = "spyglass";

#[derive(Debug, PartialEq, Eq)]
enum SessionType {
    Wayland,
    X11,
}

// connect to the host compositor, and run the nested compositor
#[expect(clippy::significant_drop_tightening)]
pub fn run(config: ConfigEngine, arguments: &[String]) -> miette::Result<(), SpyglassError> {
    let mut event_loop: EventLoop<App> = EventLoop::try_new()?;
    let handle = event_loop.handle();

    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init::<Host>(&conn)?;
    let qh = queue.handle();

    let display: Display<Guest> = Display::new()?;
    let initial = config.init();
    let xwayland_satellite = initial.xwayland_satellite.clone();

    let host = Host::new(&globals, &qh, conn, &initial, config.xkb_state.clone())?;
    let guest = Guest::new(
        &display.handle(),
        &host.dmabuf_formats(),
        host.main_device(),
        host.pointer_warp.is_some(),
        &initial.repeat_values,
    )?;

    let Some((first, rest)) = arguments.split_first() else {
        return Err(SpyglassError::MissingCommand);
    };

    let image_loader_sender = ImageLoader::create_loader_thread(&handle)?;

    let mut app = App {
        host,
        guest,
        config,
        loop_handle: handle.clone(),
        wakeup_timer: None,
        wakeup_deadline: None,
        ui_active: false,
        host_size: None,
        resolution_override: None,
        remap_holds: HashMap::new(),
        active_actions: HashMap::new(),
        egui_swallowed: HashSet::new(),
        last_background: initial.background,
        last_repeat_values: initial.repeat_values,
        last_layout: XkbLayout::default(),
        last_images: HashSet::new(),
        pointer_frame_forwarded: false,
        image_loader_sender,
        motion_scaler: RelativeMotionScaler::default(),
        satellite: None,
        minecraft_pid: None,
        hermes_watcher: None,
        mode: AppMode::Playing,
        visual_editor: VisualEditor::default(),
        process_manager: ProcessManager::new()?,
        socket_name: None,
        xserver_name: None,
    };

    app.startup()?;

    let socket_name = app.init(display, queue, &handle)?;
    info!(socket = ?socket_name, "started server");

    let satellite =
        Satellite::spawn(&socket_name, xwayland_satellite.as_deref()).map_err(|source| {
            SpyglassError::XWaylandSatelliteError {
                source,
                path: xwayland_satellite,
            }
        })?;
    let display_name = satellite.display_name();
    info!(display_name = ?&display_name, pid = ?satellite.pid(), "satellite spawn");

    app.set_display_name(&display_name);

    let x11_channel = X11Bridge::spawn(satellite.display_name())?;
    handle.insert_source(x11_channel, handle_x11_bridge_event)?;

    app.satellite = Some(satellite);

    debug!(?arguments);

    let mut command = Command::new(first);
    command.args(rest).stdin(Stdio::inherit());

    // force minecraft into XDG_SESSION_TYPE
    if get_session_type() == SessionType::Wayland {
        command
            .env_remove("DISPLAY")
            .env("WAYLAND_DISPLAY", socket_name);
    } else {
        command
            .env_remove("WAYLAND_DISPLAY")
            .env("DISPLAY", display_name);
    }

    let mut child = command.spawn()?;

    app.set_minecraft_pid(child.id(), &handle)?;

    let (ping, ping_source) = calloop::ping::make_ping()?;
    let signal = event_loop.get_signal();
    handle.insert_source(ping_source, move |(), (), _| signal.stop())?;

    std::thread::spawn(move || {
        let status = child.wait();
        info!(?status, "wrapped process exited");
        ping.ping();
    });

    event_loop.run(None, &mut app, app::App::after_dispatch)?;

    Ok(())
}

fn handle_x11_bridge_event(
    event: calloop::channel::Event<X11BridgeEvent>,
    (): &mut (),
    app: &mut app::App,
) {
    if let calloop::channel::Event::Msg(msg) = event {
        match msg {
            X11BridgeEvent::Connected(bridge) => {
                info!("x11 bridge connected");
                app.guest.set_x11_bridge(bridge);
            }
            X11BridgeEvent::CursorChanged(name) => {
                app.guest.handle_x11_cursor_changed(name.as_deref());
            }
        }
    }
}

/// Gets `XDG_SESSION_TYPE` and falls back to wayland if it's unknown
#[instrument(level = "debug", ret)]
fn get_session_type() -> SessionType {
    if let Ok(session) = std::env::var("XDG_SESSION_TYPE") {
        match session.to_lowercase().as_str() {
            "x11" => return SessionType::X11,
            _ => return SessionType::Wayland,
        }
    }

    return SessionType::Wayland;
}
