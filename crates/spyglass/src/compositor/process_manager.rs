use std::ffi::OsString;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::{
    collections::HashMap,
    process::{Child, Command, Stdio},
};

use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use tracing::{debug, error, info, instrument, warn};

use crate::error::SpyglassError;

const MAX_LOG_LINE_BYTES: usize = 64 * 1024;
const LIBSPYGLASS_XKB_SHIM: Option<&str> = std::option_env!("SPYGLASS_XKB_SHIM");

pub struct ProcessManager {
    sender: calloop::channel::Sender<ProcessCmd>,
    handle: Option<JoinHandle<()>>,
}

#[derive(Debug, Eq, Hash, PartialEq, Clone)]
enum ChildKey {
    Counter(usize),
    Keyed(Arc<String>),
}

#[derive(Default)]
struct WorkerState {
    next_id: usize,
    keyed_children: HashMap<ChildKey, Child>,
}

impl Drop for WorkerState {
    fn drop(&mut self) {
        for (key, mut child) in self.keyed_children.drain() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    info!(?key, %status, "child exited before shutdown");
                    continue;
                }
                Ok(None) => {}
                Err(err) => {
                    warn!(?key, ?err, "failed to poll child status on shutdown");
                }
            }

            if let Err(err) = child.kill() {
                warn!(?key, ?err, "failed to kill child on shutdown");
            }
            if let Err(err) = child.wait() {
                warn!(?key, ?err, "failed to reap child on shutdown");
            }
        }
    }
}

#[derive(Debug)]
enum ProcessCmd {
    Quit,
    Spawn {
        command: String,
        arguments: Vec<String>,
        key: Option<Arc<String>>,
        wayland_display: OsString,
        x_display: String,
    },
}

#[derive(Clone, Copy, Debug)]
enum Stream {
    Stdout,
    Stderr,
}

impl WorkerState {
    fn child_log(stream: Stream, key: &ChildKey, data: &[u8]) {
        let line = String::from_utf8_lossy(data);
        let line = line.trim_end_matches(['\r', '\n']);

        match stream {
            Stream::Stdout => info!(?key, ?stream, "{line}"),
            Stream::Stderr => error!(?key, ?stream, "{line}"),
        }
    }

    #[instrument(level = "debug", skip(self))]
    fn event(&mut self, event: ProcessCmd, handle: &LoopHandle<Self>) {
        let ProcessCmd::Spawn {
            command,
            arguments,
            key,
            wayland_display,
            x_display,
        } = event
        else {
            return;
        };

        if let Some(key) = key.as_ref()
            && self
                .keyed_children
                .contains_key(&ChildKey::Keyed(key.clone()))
        {
            warn!(?key, "refusing to re-spawn child with key");
            return;
        }

        let key = key
            .map(ChildKey::Keyed)
            .unwrap_or(ChildKey::Counter(self.next_id));

        let mut cmd = Command::new(command);

        cmd.args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("WAYLAND_SOCKET")
            .env("DISPLAY", x_display)
            .env("WAYLAND_DISPLAY", wayland_display);

        if let Some(shim) = locate_xkb_shim() {
            cmd.env("LD_PRELOAD", ld_preload_value(&shim));
        } else {
            error!("No xkb shim found! This is likely a bug in the packaging of Spyglass.");
        }

        let child = cmd
            .spawn()
            .inspect_err(|err| error!(?err, "failed to spawn!"));

        let Ok(mut child) = child else {
            return;
        };

        let pidfd = match pidfd_open(Pid::from_child(&child), PidfdFlags::empty()) {
            Ok(pidfd) => pidfd,
            Err(err) => {
                error!(?err, ?key, "failed to open child pidfd");
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        };

        let source = Generic::new(pidfd, Interest::READ, Mode::Level);
        let child_key = key.clone();
        if let Err(err) = handle.insert_source(source, move |_, _, state| {
            if let Some(mut child) = state.keyed_children.remove(&child_key) {
                match child.wait() {
                    Ok(status) => info!(key = ?child_key, %status, "child exited"),
                    Err(err) => error!(key = ?child_key, ?err, "failed to reap child"),
                }
            }

            Ok::<_, std::io::Error>(PostAction::Remove)
        }) {
            error!(?err, ?key, "failed to watch child pidfd");
            let _ = child.kill();
            let _ = child.wait();
            return;
        }

        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();

        let _ = insert_watch_pipe(stdout, Stream::Stdout, handle, key.clone())
            .inspect_err(|err| error!(?err, ?key, "failed to watch stdout pipe!"));
        let _ = insert_watch_pipe(stderr, Stream::Stderr, handle, key.clone())
            .inspect_err(|err| error!(?err, ?key, "failed to watch stderr pipe!"));

        self.keyed_children.insert(key, child);
        self.next_id += 1;
    }
}

fn insert_watch_pipe(
    pipe: impl Into<OwnedFd>,
    stream: Stream,
    handle: &LoopHandle<WorkerState>,
    id: ChildKey,
) -> Result<(), SpyglassError> {
    let fd: OwnedFd = pipe.into();
    let flags = fcntl_getfl(&fd).map_err(std::io::Error::from)?;
    fcntl_setfl(&fd, flags | OFlags::NONBLOCK).map_err(std::io::Error::from)?;

    let source = Generic::new(File::from(fd), Interest::READ, Mode::Level);
    let mut pending = Vec::new();

    handle.insert_source(source, move |_, file, _| {
        let mut chunk = [0; 4096];
        let mut reader: &File = file;

        match reader.read(&mut chunk) {
            Ok(0) => {
                if !pending.is_empty() {
                    WorkerState::child_log(stream, &id, &pending);
                    pending.clear();
                }

                Ok::<_, std::io::Error>(PostAction::Remove)
            }
            Ok(n) => {
                pending.extend_from_slice(&chunk[..n]);

                while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                    WorkerState::child_log(stream, &id, &pending[..=end]);
                    pending.drain(..=end);
                }

                if pending.len() >= MAX_LOG_LINE_BYTES {
                    WorkerState::child_log(stream, &id, &pending);
                    pending.clear();
                }

                Ok(PostAction::Continue)
            }
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {
                Ok(PostAction::Continue)
            }
            Err(err) => {
                error!(?err, key = ?id, ?stream, "failed to read child pipe");
                if !pending.is_empty() {
                    WorkerState::child_log(stream, &id, &pending);
                    pending.clear();
                }
                Ok(PostAction::Remove)
            }
        }
    })?;

    Ok(())
}

impl ProcessManager {
    pub fn new() -> Result<Self, SpyglassError> {
        let (sender, recv) = calloop::channel::channel::<ProcessCmd>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), SpyglassError>>(1);

        let handle = std::thread::spawn(move || {
            let mut event_loop = match calloop::EventLoop::<WorkerState>::try_new() {
                Ok(event_loop) => event_loop,
                Err(err) => {
                    let _ = ready_tx.send(Err(SpyglassError::CalloopError(err)));
                    return;
                }
            };

            let signal = event_loop.get_signal();
            let loop_handle = event_loop.handle();

            if let Err(err) = event_loop
                .handle()
                .insert_source(recv, move |event, (), state| match event {
                    calloop::channel::Event::Msg(ProcessCmd::Quit)
                    | calloop::channel::Event::Closed => signal.stop(),
                    calloop::channel::Event::Msg(cmd) => state.event(cmd, &loop_handle),
                })
            {
                let _ = ready_tx.send(Err(err.into()));
                return;
            }

            let _ = ready_tx.send(Ok(()));

            let mut state = WorkerState::default();
            let _ = event_loop
                .run(None, &mut state, |_| {})
                .inspect_err(|err| error!(?err, "failed to run process manager"));
        });

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                sender,
                handle: Some(handle),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err(SpyglassError::IoError(std::io::Error::other(
                    "process manager thread exited before initialising",
                )))
            }
        }
    }

    pub fn spawn(
        &self,
        command: String,
        arguments: Vec<String>,
        key: Option<Arc<String>>,
        wayland_display: &OsString,
        x_display: &str,
    ) {
        let _ = self
            .sender
            .send(ProcessCmd::Spawn {
                command,
                arguments,
                key,
                wayland_display: wayland_display.clone(),
                x_display: x_display.to_string(),
            })
            .inspect_err(|err| error!(?err, "failed to send spawn request"));
    }
}

impl Drop for ProcessManager {
    fn drop(&mut self) {
        let _ = self.sender.send(ProcessCmd::Quit);

        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[instrument(ret)]
fn locate_xkb_shim() -> Option<PathBuf> {
    if let Some(loc) = LIBSPYGLASS_XKB_SHIM {
        let loc_path: PathBuf = loc.into();

        return loc_path.is_file().then_some(loc_path);
    }

    let exe = std::env::current_exe().ok()?;
    let cargo_target = exe.parent()?.join("libspyglass_xkb_shim.so");

    debug!(?cargo_target, "testing for xkb shim");

    if cargo_target.is_file() {
        return Some(cargo_target);
    }

    let lib_dir = exe.parent()?.parent()?.join("lib/libspyglass_xkb_shim.so");

    debug!(?lib_dir, "testing for xkb shim");

    if lib_dir.is_file() {
        return Some(lib_dir);
    }

    None
}

fn ld_preload_value(shim: &Path) -> OsString {
    let mut val = OsString::from(shim);

    if let Some(existing) = std::env::var_os("LD_PRELOAD")
        && !existing.is_empty()
    {
        val.push(":");
        val.push(existing);
    }

    val
}
