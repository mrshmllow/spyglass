use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::{
    collections::HashMap,
    process::{Child, Command, Stdio},
};

use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction};
use rustix::process::{PidfdFlags, pidfd_open};
use rustix::termios::Pid;
use tracing::{error, info, instrument, warn};

use crate::error::SpyglassError;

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
    #[instrument(skip(stream, data))]
    fn child_log(stream: Stream, key: &ChildKey, data: &[u8]) {
        let line = String::from_utf8_lossy(data);
        let line = line.trim_end_matches(['\r', '\n']);

        match stream {
            Stream::Stdout => info!(?key, ?stream, "{line}"),
            Stream::Stderr => error!(?key, ?stream, "{line}"),
        }
    }

    #[instrument(skip(self))]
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

        let child = Command::new(command)
            .args(arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("WAYLAND_SOCKET")
            .env("DISPLAY", x_display)
            .env("WAYLAND_DISPLAY", wayland_display)
            .spawn()
            .inspect_err(|err| error!(?err, "failed to spawn!"));

        let Ok(mut child) = child else {
            return;
        };

        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();

        let _ = insert_watch_pipe(stdout, Stream::Stdout, handle, key.clone())
            .inspect_err(|err| error!(?err, ?key, "failed to watch stdout pipe!"));
        let _ = insert_watch_pipe(stderr, Stream::Stderr, handle, key.clone())
            .inspect_err(|err| error!(?err, ?key, "failed to watch stderr pipe!"));

        let pidfd = pidfd_open(Pid::from_child(&child), PidfdFlags::empty());

        self.keyed_children.insert(key.clone(), child);
        self.next_id += 1;

        let pidfd = match pidfd {
            Ok(pidfd) => pidfd,
            Err(err) => {
                error!(?err, ?key, "failed to open child pidfd");
                return;
            }
        };

        let source = Generic::new(pidfd, Interest::READ, Mode::Level);
        let _ = handle
            .insert_source(source, move |_, _, state| {
                if let Some(mut child) = state.keyed_children.remove(&key) {
                    match child.wait() {
                        Ok(status) => info!(?key, %status, "child exited"),
                        Err(err) => error!(?key, ?err, "failed to reap child"),
                    }
                }

                Ok::<_, std::io::Error>(PostAction::Remove)
            })
            .inspect_err(|err| error!(?err, "failed to watch child pidfd"));
    }
}

fn insert_watch_pipe(
    pipe: impl Into<OwnedFd>,
    stream: Stream,
    handle: &LoopHandle<WorkerState>,
    id: ChildKey,
) -> Result<(), SpyglassError> {
    let source = Generic::new(File::from(pipe.into()), Interest::READ, Mode::Level);
    let mut pending = Vec::new();

    handle.insert_source(source, move |_, file, _| {
        let mut chunk = [0; 4096];
        let mut reader: &File = file;

        match reader.read(&mut chunk) {
            Ok(0) => {
                if !pending.is_empty() {
                    WorkerState::child_log(stream, &id, &pending);
                }

                Ok(PostAction::Remove)
            }
            Ok(n) => {
                pending.extend_from_slice(&chunk[..n]);

                while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                    WorkerState::child_log(stream, &id, &pending[..=end]);
                    pending.drain(..=end);
                }

                Ok(PostAction::Continue)
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(PostAction::Continue),
            Err(e) => Err(e),
        }
    })?;

    Ok(())
}

impl ProcessManager {
    pub fn new() -> Self {
        let (sender, recv) = calloop::channel::channel::<ProcessCmd>();
        let handle = std::thread::spawn(move || {
            let mut event_loop = calloop::EventLoop::<WorkerState>::try_new().unwrap();

            let signal = event_loop.get_signal();
            let loop_handle = event_loop.handle();

            let _ = event_loop
                .handle()
                .insert_source(recv, move |event, (), state| match event {
                    calloop::channel::Event::Msg(ProcessCmd::Quit)
                    | calloop::channel::Event::Closed => signal.stop(),
                    calloop::channel::Event::Msg(cmd) => state.event(cmd, &loop_handle),
                })
                .inspect_err(|err| error!(?err, "failed to insert process manager channel"));

            let _ = event_loop
                .run(None, &mut WorkerState::default(), |_| {})
                .inspect_err(|err| error!(?err, "failed to run process manager"));
        });

        Self {
            sender,
            handle: Some(handle),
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
