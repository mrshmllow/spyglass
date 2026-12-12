pub mod app;
pub mod colour;
mod fit;
mod guest;
mod host;
mod pointer;
mod satellite;

use std::collections::HashMap;
use std::process::{Command, Stdio};

use calloop::EventLoop;
use smithay::reexports::wayland_server::Display;
use tracing::info;
use wayland_client::{Connection, globals::registry_queue_init};

use crate::compositor::pointer::RelativeMotionScaler;
use crate::compositor::satellite::Satellite;
use crate::compositor::{app::App, guest::Guest, host::Host};
use crate::config::ConfigEngine;
use crate::error::SpyglassError;
use crate::image_thread::{ImageLoader, ImageLoaderMsg, LoadImagesRequest};

pub const APP_ID: &str = "spyglass";

// connect to the host compositor, and run the nested compositor
#[expect(clippy::significant_drop_tightening)]
pub fn run(mut config: ConfigEngine, arguments: &[String]) -> miette::Result<(), SpyglassError> {
    let mut event_loop: EventLoop<App> = EventLoop::try_new()?;
    let handle = event_loop.handle();

    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init::<Host>(&conn)?;
    let qh = queue.handle();

    let display: Display<Guest> = Display::new()?;
    let initial = config.init()?;
    let xwayland_satellite = initial.xwayland_satellite.clone();

    let mut host = Host::new(&globals, &qh, conn, initial, config.xkb_state.clone())?;
    let guest = Guest::new(
        &display.handle(),
        &host.dmabuf_formats(),
        host.main_device(),
        host.pointer_warp.is_some(),
    )?;

    host.show();

    let Some((first, rest)) = arguments.split_first() else {
        return Err(SpyglassError::MissingCommand);
    };

    let image_loader_sender = ImageLoader::create_loader_thread(&handle, &config.host_config_path)?;
    image_loader_sender.send(ImageLoaderMsg::Cmd(LoadImagesRequest::SetImages(
        config
            .get_images()
            .values()
            .map(|x| x.path.clone())
            .collect(),
    )))?;

    let mut app = App {
        host,
        guest,
        config,
        ui_active: false,
        host_size: None,
        resolution_override: None,
        remap_holds: HashMap::new(),
        image_loader_sender,
        motion_scaler: RelativeMotionScaler::default(),
        satellite: None,
    };

    let socket_name = app.init(display, queue, &handle)?;
    info!(socket = ?socket_name, "started server");

    let satellite = Satellite::spawn(&socket_name, xwayland_satellite)
        .map_err(SpyglassError::XWaylandSatelliteError)?;
    let display_name = satellite.display_name();
    info!(display_name = ?&display_name, pid = ?satellite.pid(), "satellite spawn");
    app.satellite = Some(satellite);

    info!(?arguments);

    let mut child = Command::new(first)
        .args(rest)
        .stdin(Stdio::inherit())
        .env_remove("WAYLAND_DISPLAY")
        // .env("WAYLAND_DISPLAY", socket_name)
        .env("DISPLAY", display_name)
        .spawn()?;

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
