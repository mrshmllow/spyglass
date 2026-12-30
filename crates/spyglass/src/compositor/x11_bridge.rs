use std::io::IoSlice;
use std::sync::Arc;
use std::time::Duration;

use calloop::channel::{self, Channel};
use tracing::{debug, error, warn};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ConnectionError;
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::protocol::{Event, xfixes, xkb, xproto, xtest};
use x11rb::rust_connection::RustConnection;

use crate::error::SpyglassError;

const XKB_SET_GEOMETRY_OPCODE: u8 = 20;
const CONNECT_RETRIES: u32 = 50;
const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(50);

pub enum X11BridgeEvent {
    Connected(X11Bridge),
    CursorChanged(Option<String>),
}

#[derive(Clone)]
pub struct X11Bridge {
    conn: Arc<RustConnection>,
    root: Window,
    xkb_major_opcode: u8,
    name_atom: u32,
}

/// This struct connects to xwayland-satellite and does two things. On every remap reload, it
/// applies a small but valid geometry so Ninjabrainbot can actually use it. Secondly, it injects
/// evdev keys into the x server, because as a wayland client xwayland-satellite would never receive
/// them otherwise.
impl X11Bridge {
    /// Connects to `display` on a thread and runs the event loop.
    pub fn spawn(display: String) -> Result<Channel<X11BridgeEvent>, SpyglassError> {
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

                if let Err(err) = bridge.set_minimal_geometry() {
                    error!(?err, "failed to set initial minimal xkb geometry");
                }

                if tx.send(X11BridgeEvent::Connected(bridge.clone())).is_err() {
                    return;
                }

                bridge.run_event_loop(&tx);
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

        xkb::use_extension(&conn, 1, 0)?.reply()?;

        let xkb_major_opcode = conn
            .extension_information(xkb::X11_EXTENSION_NAME)?
            .ok_or(ConnectionError::UnsupportedExtension)?
            .major_opcode;

        let name_atom = conn.intern_atom(false, b"NORM")?.reply()?.atom;

        let nkn_mask = xkb::NKNDetail::KEYCODES | xkb::NKNDetail::DEVICE_ID;
        let details = xkb::SelectEventsAux::new().new_keyboard_notify(
            xkb::SelectEventsAuxNewKeyboardNotify {
                affect_new_keyboard: nkn_mask,
                new_keyboard_details: nkn_mask,
            },
        );

        xkb::select_events(
            &conn,
            x11rb::protocol::xkb::ID::USE_CORE_KBD.into(),
            xkb::EventType::from(0u16),
            xkb::EventType::MAP_NOTIFY,
            xkb::MapPart::from(0u16),
            xkb::MapPart::from(0u16),
            &details,
        )?
        .check()?;

        if xfixes::query_version(&conn, 2, 0).is_ok_and(|cookie| cookie.reply().is_ok()) {
            match xfixes::select_cursor_input(&conn, root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)
            {
                Ok(cookie) => {
                    if let Err(err) = cookie.check() {
                        warn!(?err, "failed to subscribe to xfixes cursor notifications");
                    }
                }
                Err(err) => warn!(?err, "failed to send xfixes select_cursor_input"),
            }
        } else {
            warn!("xfixes extension unavailable! x11 cursor icons will not update");
        }

        Ok(Self {
            conn: Arc::new(conn),
            root,
            xkb_major_opcode,
            name_atom,
        })
    }

    fn run_event_loop(&self, tx: &channel::Sender<X11BridgeEvent>) {
        loop {
            let event = match self.conn.wait_for_event() {
                Ok(event) => event,
                Err(err) => {
                    debug!(?err, "x11 bridge event loop exited");
                    return;
                }
            };

            let mut needs_geometry = should_reapply_geometry(&event);
            let mut cursor_atom = cursor_notify_atom(&event);

            // Combine many notifications into a single iteration of the outer loop
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(extra)) => {
                        needs_geometry |= should_reapply_geometry(&extra);
                        if let Some(atom) = cursor_notify_atom(&extra) {
                            cursor_atom = Some(atom);
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        debug!(?err, "x11 bridge event loop exited while draining");
                        return;
                    }
                }
            }

            if needs_geometry {
                debug!("re-applying minimal xkb geometry");

                let _ = self
                    .set_minimal_geometry()
                    .inspect_err(|err| warn!(?err, "failed to re-apply minimal xkb geometry"));
            }

            if let Some(atom) = cursor_atom {
                let name = self.resolve_atom_name(atom);
                if tx.send(X11BridgeEvent::CursorChanged(name)).is_err() {
                    return;
                }
            }
        }
    }

    fn resolve_atom_name(&self, atom: u32) -> Option<String> {
        if atom == 0 {
            return None;
        }

        let cookie = match self.conn.get_atom_name(atom) {
            Ok(cookie) => cookie,
            Err(err) => {
                warn!(?err, atom, "failed to request x11 cursor atom name");
                return None;
            }
        };

        let reply = match cookie.reply() {
            Ok(reply) => reply,
            Err(err) => {
                warn!(?err, atom, "failed to get x11 cursor atom name");
                return None;
            }
        };

        let name = String::from_utf8_lossy(&reply.name);
        if name.is_empty() {
            None
        } else {
            Some(name.into_owned())
        }
    }

    /// uploads a small, valid XKB geometry.
    pub fn set_minimal_geometry(&self) -> Result<(), SpyglassError> {
        let bytes = &encode_minimal_set_geometry(self.xkb_major_opcode, self.name_atom);

        self.conn
            .send_request_without_reply(&[IoSlice::new(bytes)], Vec::new())?
            .check()?;

        Ok(())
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

        xtest::fake_input(&*self.conn, event_type, detail, 0, self.root, 0, 0, 0)?;
        self.conn.flush()?;

        Ok(())
    }
}

const fn cursor_notify_atom(event: &Event) -> Option<u32> {
    match event {
        Event::XfixesCursorNotify(ev) => Some(ev.name),
        _ => None,
    }
}

fn should_reapply_geometry(event: &Event) -> bool {
    match event {
        Event::XkbMapNotify(_) => true,
        Event::XkbNewKeyboardNotify(ev) => {
            ev.request_minor != XKB_SET_GEOMETRY_OPCODE
                && (ev.changed.contains(xkb::NKNDetail::KEYCODES)
                    || ev.changed.contains(xkb::NKNDetail::DEVICE_ID))
        }
        _ => false,
    }
}

// https://xorg.freedesktop.org/archive/current/doc/kbproto/xkbproto.html#:~:text=in%20Keyboard%20Geometry-,XkbSetGeometry,-deviceSpec%3A%20KB_DEVICESPEC
// I would not have known how to write this function myself without the assistance of an LLM, so this was
// written by one.
#[expect(clippy::cast_possible_truncation)]
fn encode_minimal_set_geometry(major_opcode: u8, name: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(68);

    buf.extend_from_slice(&[major_opcode, XKB_SET_GEOMETRY_OPCODE]);
    // length in 4-byte words
    buf.extend_from_slice(&17u16.to_ne_bytes());
    buf.extend_from_slice(&u16::from(xkb::ID::USE_CORE_KBD).to_ne_bytes());
    // n_shapes = 1, n_sections = 0
    buf.extend_from_slice(&[1, 0]);
    buf.extend_from_slice(&name.to_ne_bytes());
    for v in [1u16, 1, 0, 2, 0, 0] {
        // width_mm, height_mm, n_props, n_colors, n_doodads, n_aliases
        buf.extend_from_slice(&v.to_ne_bytes());
    }

    // base_color_ndx, label_color_ndx, pad
    buf.extend_from_slice(&[0, 1, 0, 0]);
    // empty label_font (counted string16)
    buf.extend_from_slice(&[0; 4]);
    for color in [b"white", b"black"] {
        buf.extend_from_slice(&(color.len() as u16).to_ne_bytes());
        buf.extend_from_slice(color);
        // pad to 4-byte boundary (2 + 5 + 1 = 8)
        buf.push(0);
    }

    // shape0.name
    buf.extend_from_slice(&name.to_ne_bytes());
    // n_outlines=1, primary=0, approx=0, pad
    buf.extend_from_slice(&[1, 0, 0, 0]);
    // n_points=2, corner_radius=0, pad
    buf.extend_from_slice(&[2, 0, 0, 0]);

    for pt in [0i16, 0, 1, 1] {
        buf.extend_from_slice(&pt.to_ne_bytes());
    }

    debug_assert_eq!(buf.len(), 68);
    buf
}
