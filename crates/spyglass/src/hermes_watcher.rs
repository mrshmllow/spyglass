use std::{
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
};
use tracing::info;

use calloop::LoopHandle;
use hermes::{InstanceInfo, State, get_pid_instance_directory};
use notify::{RecommendedWatcher, RecursiveMode, Watcher, recommended_watcher};
use tracing::error;

use crate::{compositor::app::App, error::SpyglassError};

pub enum HermesUpdate {
    State(State),
    Cleared,
}

pub struct HermesWatcher {
    pid: u32,

    pid_instance_dir: PathBuf,
    watched_state_dir: Option<PathBuf>,

    watcher: RecommendedWatcher,

    info: Option<InstanceInfo>,
    last_state: Option<hermes::State>,
}

impl HermesWatcher {
    pub fn new(pid: u32, handle: &LoopHandle<App>) -> Result<Option<Self>, SpyglassError> {
        let (tx, rx) = calloop::channel::channel::<Result<notify::Event, notify::Error>>();
        let init_tx = tx.clone();

        let mut watcher = recommended_watcher(move |res| {
            let _ = tx.send(res);
        })?;

        let pid_instance_dir = get_pid_instance_directory()?;
        fs::create_dir_all(&pid_instance_dir)?;

        watcher.watch(&pid_instance_dir, RecursiveMode::NonRecursive)?;

        handle.insert_source(rx, |msg, (), c| match msg {
            calloop::channel::Event::Msg(Ok(event)) => {
                let res = c
                    .hermes_watcher
                    .as_mut()
                    .map(|watcher| watcher.event(&event));
                match res {
                    Some(Ok(Some(HermesUpdate::State(state)))) => {
                        if let Err(err) = c.handle_hermes_state(Some(&state)) {
                            error!(?err, "failed to apply hermes state update");
                        }
                    }
                    Some(Ok(Some(HermesUpdate::Cleared))) => {
                        if let Err(err) = c.handle_hermes_state(None) {
                            error!(?err, "failed to clear hermes state");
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

        let hermes_watcher = Self {
            pid,
            watcher,
            info: None,
            last_state: None,
            pid_instance_dir,
            watched_state_dir: None,
        };

        let pid_path = hermes_watcher.get_pid_json();
        if fs::exists(&pid_path)? {
            let _ = init_tx.send(Ok(notify::Event::new(notify::EventKind::Modify(
                notify::event::ModifyKind::Any,
            ))
            .add_path(pid_path)));
        }

        Ok(Some(hermes_watcher))
    }

    fn get_pid_json(&self) -> PathBuf {
        self.pid_instance_dir.join(format!("{}.json", self.pid))
    }

    fn unwatch_state_dir(&mut self) {
        if let Some(old_dir) = self.watched_state_dir.take()
            && old_dir != self.pid_instance_dir
        {
            let _ = self.watcher.unwatch(&old_dir);
        }
    }

    pub fn event(&mut self, event: &notify::Event) -> Result<Option<HermesUpdate>, SpyglassError> {
        if !event.kind.is_create() && !event.kind.is_modify() && !event.kind.is_remove() {
            return Ok(None);
        }

        let pid_path = self.get_pid_json();

        if event.paths.contains(&pid_path) {
            if fs::exists(&pid_path)? {
                let file = File::open(&pid_path)?;
                let reader = BufReader::new(file);
                let next_info = InstanceInfo::from_reader(reader)?;

                if let Some(ref info) = next_info {
                    let state_path = info.get_state_path();
                    let watch_target = state_path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map_or_else(|| state_path.clone(), Path::to_path_buf);

                    if self.watched_state_dir.as_ref() != Some(&watch_target) {
                        self.unwatch_state_dir();
                        self.watcher
                            .watch(&watch_target, RecursiveMode::NonRecursive)?;
                        self.watched_state_dir = Some(watch_target);
                    }
                } else {
                    self.unwatch_state_dir();
                }

                self.info = next_info;
            } else {
                self.unwatch_state_dir();
                self.info = None;
                if self.last_state.take().is_some() {
                    info!("hermes pid file removed! clearing game state");
                    return Ok(Some(HermesUpdate::Cleared));
                }
            }
        }

        if let Some(ref info) = self.info {
            let state_path = info.get_state_path();
            if event.paths.contains(&pid_path) || event.paths.contains(&state_path) {
                if fs::exists(&state_path)? {
                    match State::parse_state(info) {
                        Ok(state) => {
                            self.last_state = Some(state.clone());
                            info!(state = ?self.last_state);

                            return Ok(Some(HermesUpdate::State(state)));
                        }
                        Err(err) => {
                            if self.last_state.take().is_some() {
                                error!(?err, "failed to parse hermes state! clearing game state");
                                return Ok(Some(HermesUpdate::Cleared));
                            }

                            return Err(err.into());
                        }
                    }
                } else if self.last_state.take().is_some() {
                    info!("hermes state file removed! clearing game state");
                    return Ok(Some(HermesUpdate::Cleared));
                }
            }
        } else if self.last_state.take().is_some() {
            return Ok(Some(HermesUpdate::Cleared));
        }

        Ok(None)
    }
}
