use std::time::Duration;

use calloop::channel::{self, Channel};
use tracing::error;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::Window;
use x11rb::protocol::{xproto, xtest};
use x11rb::rust_connection::RustConnection;

use crate::error::SpyglassError;

const CONNECT_RETRIES: u32 = 50;
const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(50);

pub struct X11Bridge {
    conn: RustConnection,
    root: Window,
}

/// This struct connects to xwayland-satellite and injects
/// evdev keys into the x server, because as a wayland client xwayland-satellite would never receive
/// them otherwise.
impl X11Bridge {
    /// Connects to `display` on a thread and runs the event loop.
    pub fn spawn(display: String) -> Result<Channel<Self>, SpyglassError> {
        let (tx, rx) = channel::channel();

        std::thread::Builder::new()
            .name("x11-bridge".to_owned())
            .spawn(move || {
                let bridge = match Self::connect_with_retry(&display) {
                    Ok(bridge) => bridge,
                    Err(err) => {
                        error!(?err, "failed to initialise x11 bridge");
                        return;
                    }
                };

                let _ = tx.send(bridge);
            })?;

        Ok(rx)
    }

    fn connect_with_retry(display: &str) -> Result<Self, SpyglassError> {
        let mut last_err = None;

        for _ in 0..CONNECT_RETRIES {
            match Self::connect(display) {
                Ok(bridge) => return Ok(bridge),
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(CONNECT_RETRY_DELAY);
                }
            }
        }

        Err(SpyglassError::X11BridgeConnectError {
            tries: CONNECT_RETRIES,
            errors: last_err.into_iter().collect(),
        })
    }

    fn connect(display: &str) -> Result<Self, SpyglassError> {
        let (conn, screen_num) = RustConnection::connect(Some(display))?;
        let root = conn.setup().roots[screen_num].root;

        Ok(Self { conn, root })
    }

    /// Copies an X11 keycode into Xwayland via `XTest`.
    pub fn fake_key_detail(&self, detail: u8, pressed: bool) -> Result<(), SpyglassError> {
        if detail < 8 {
            return Ok(());
        }

        let event_type = if pressed {
            xproto::KEY_PRESS_EVENT
        } else {
            xproto::KEY_RELEASE_EVENT
        };

        xtest::fake_input(&self.conn, event_type, detail, 0, self.root, 0, 0, 0)?;
        self.conn.flush()?;

        while self.conn.poll_for_event()?.is_some() {}

        Ok(())
    }
}
