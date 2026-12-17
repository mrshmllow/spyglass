use std::{
    fs::{self, File},
    io::BufReader,
    path::PathBuf,
};
use tracing::info;

use calloop::LoopHandle;
use hermes::{InstanceInfo, State, get_pid_instance_directory};
use notify::{RecommendedWatcher, RecursiveMode, Watcher, recommended_watcher};
use tracing::error;

use crate::{compositor::app::App, error::SpyglassError};

pub struct HermesWatcher {
    pid: u32,

    pid_instance_dir: PathBuf,

    watcher: RecommendedWatcher,

    info: Option<InstanceInfo>,
    last_state: Option<hermes::State>,
}

impl HermesWatcher {
    pub fn new(pid: u32, handle: &LoopHandle<App>) -> Result<Option<Self>, SpyglassError> {
        let (tx, rx) = calloop::channel::channel::<Result<notify::Event, notify::Error>>();

        let mut watcher = recommended_watcher(move |res| {
            let _ = tx.send(res);
        })?;

        let pid_instance_dir = get_pid_instance_directory()?;

        watcher.watch(&pid_instance_dir, RecursiveMode::NonRecursive)?;

        handle.insert_source(rx, |msg, (), c| match msg {
            calloop::channel::Event::Msg(Ok(event)) => {
                let res = c
                    .hermes_watcher
                    .as_mut()
                    .map(|watcher| watcher.event(&event));
                match res {
                    Some(Ok(Some(state))) => {
                        if let Err(err) = c.handle_hermes_state(&state) {
                            error!(?err, "failed to apply hermes state update");
                        }
                    }
                    Some(Ok(None)) | None => {}
                    Some(Err(err)) => {
                        error!(?err, "error reading hermes state filesystem event");
                    }
                }
            }
            calloop::channel::Event::Msg(Err(err)) => error!(?err, "error in hermes state watcher"),
            calloop::channel::Event::Closed => {}
        })?;

        Ok(Some(Self {
            pid,
            watcher,
            info: None,
            last_state: None,
            pid_instance_dir,
        }))
    }

    fn get_pid_json(&self) -> PathBuf {
        self.pid_instance_dir.join(format!("{}.json", self.pid))
    }

    pub fn event(&mut self, event: &notify::Event) -> Result<Option<State>, SpyglassError> {
        if !event.kind.is_create() && !event.kind.is_modify() {
            return Ok(None);
        }

        let pid_path = self.get_pid_json();

        if event.paths.contains(&pid_path) && fs::exists(&pid_path)? {
            let file = File::open(&pid_path)?;
            let reader = BufReader::new(file);
            let next_info = InstanceInfo::from_reader(reader)?;

            if let Some(ref info) = next_info {
                let should_watch = self
                    .info
                    .as_ref()
                    .is_none_or(|prev| prev.get_state_path() != info.get_state_path());
                if should_watch {
                    self.watcher
                        .watch(&info.get_state_path(), RecursiveMode::NonRecursive)?;
                }
            }

            self.info = next_info;
        }

        if let Some(ref info) = self.info {
            let state_path = info.get_state_path();
            if (event.paths.contains(&pid_path) || event.paths.contains(&state_path))
                && fs::exists(&state_path)?
            {
                let state = State::parse_state(info)?;
                self.last_state = Some(state);
                info!(state = ?self.last_state);
                return Ok(self.last_state.clone());
            }
        }

        Ok(None)
    }
}
