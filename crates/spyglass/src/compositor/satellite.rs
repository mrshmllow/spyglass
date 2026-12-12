use std::io::Write;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::sync::Arc;
use std::{
    fs,
    os::{
        fd::{AsRawFd, BorrowedFd, OwnedFd},
        unix::{net::UnixListener, process::CommandExt},
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use rustix::{
    fs::OFlags,
    io::{FdFlags, fcntl_setfd},
};
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::wayland::compositor::CompositorClientState;
use tracing::warn;

use crate::compositor::guest::ServerClient;
use crate::error::XWaylandError;

static DEFAULT_PROGRAM_NAME: &str = "xwayland-satellite";

pub struct Satellite {
    display: u32,
    lock_path: PathBuf,
    unix_path: PathBuf,
    _lock_fd: OwnedFd,
    child: Child,
}
struct X11Sockets {
    display: u32,
    lock_path: PathBuf,
    unix_path: PathBuf,
    lock_fd: OwnedFd,
    unix_listener: UnixListener,
    abstract_listener: UnixListener,
}

impl Satellite {
    /// Spawns and inserts the client manually into the display, marking xwayland as true.
    pub fn spawn(
        provided_path: Option<String>,
        display: &mut DisplayHandle,
    ) -> Result<Self, XWaylandError> {
        let (server_end, client_end) = UnixStream::pair()?;
        server_end.set_nonblocking(true)?;

        let sockets = bind_x11_sockets(0)?;
        let display_arg = format!(":{}", sockets.display);

        let unix_fd = sockets.unix_listener.as_raw_fd();
        let abstract_fd = sockets.abstract_listener.as_raw_fd();

        let mut process = Command::new(
            provided_path.map_or_else(|| PathBuf::from(DEFAULT_PROGRAM_NAME), PathBuf::from),
        );

        let wayland_fd = client_end.as_raw_fd();

        process
            .args([
                display_arg.as_str(),
                "-listenfd",
                &unix_fd.to_string(),
                "-listenfd",
                &abstract_fd.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // keep stderr visible while bringing this up (or Stdio::null() later)
            .stderr(Stdio::inherit())
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .env("WAYLAND_SOCKET", wayland_fd.to_string());

        unsafe {
            process.pre_exec(move || {
                // https://github.com/niri-wm/niri/pull/1728/changes#diff-fd6f71804e1257ced6a57164a46beb83b1ed7e6435127854cc25b8cfd2f134ccR275
                for raw in [unix_fd, abstract_fd, wayland_fd] {
                    let fd = BorrowedFd::borrow_raw(raw);
                    fcntl_setfd(fd, FdFlags::empty()).map_err(std::io::Error::from)?;
                }

                Ok(())
            });
        }

        let child = process.spawn()?;

        display.insert_client(
            server_end,
            Arc::new(ServerClient {
                is_xwayland: true,
                pid: i32::try_from(child.id()).ok(),
                compositor_state: CompositorClientState::default(),
            }),
        )?;

        drop(sockets.unix_listener);
        drop(sockets.abstract_listener);
        drop(client_end);

        Ok(Self {
            display: sockets.display,
            lock_path: sockets.lock_path,
            unix_path: sockets.unix_path,
            _lock_fd: sockets.lock_fd,
            child,
        })
    }

    pub(crate) fn display_name(&self) -> String {
        format!(":{}", self.display)
    }
}

impl Drop for Satellite {
    fn drop(&mut self) {
        if let Err(err) = self.child.kill() {
            warn!(?err, "failed to kill xwayland-satellite");
        }
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.unix_path);
        let _ = fs::remove_file(&self.lock_path);
    }
}

fn bind_x11_sockets(start: u32) -> Result<X11Sockets, XWaylandError> {
    for n in start..start + 50 {
        let lock_path = PathBuf::from(format!("/tmp/.X{n}-lock"));
        let flags = OFlags::WRONLY | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL;
        let Ok(lock_fd) = rustix::fs::open(&lock_path, flags, 0o444.into()) else {
            continue;
        };

        // write our process id to file
        // https://github.com/niri-wm/niri/pull/1728/changes#diff-67b80aa709d846592ea63095e689ee716ded1bc948fb18805afac495cb8a6e19R117
        let mut lock_file = fs::File::from(lock_fd);
        let _ = writeln!(lock_file, "{:>10}", std::process::id());

        let lock_fd: OwnedFd = lock_file.into();
        let unix_path = PathBuf::from(format!("/tmp/.X11-unix/X{n}"));

        // safe once we hold the lockfile
        let _ = fs::remove_file(&unix_path);

        let Ok(unix_listener) = UnixListener::bind(&unix_path) else {
            let _ = fs::remove_file(&lock_path);
            continue;
        };

        let abstract_name = format!("/tmp/.X11-unix/X{n}");
        let abstract_addr = SocketAddr::from_abstract_name(&abstract_name)?;

        let Ok(abstract_listener) = UnixListener::bind_addr(&abstract_addr) else {
            let _ = fs::remove_file(&unix_path);
            let _ = fs::remove_file(&lock_path);
            continue;
        };

        return Ok(X11Sockets {
            display: n,
            lock_path,
            unix_path,
            lock_fd,
            unix_listener,
            abstract_listener,
        });
    }

    Err(XWaylandError::X11NoDisplayError)
}
