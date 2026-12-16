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
                if let Some(watcher) = c.hermes_watcher.as_mut()
                    && let Err(err) = watcher.event(&event)
                {
                    error!(?err, "error reading hermes state filesystem event");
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

    pub fn event(&mut self, event: &notify::Event) -> Result<(), SpyglassError> {
        if !event.kind.is_create() && !event.kind.is_modify() {
            return Ok(());
        }

        let pid_path = self.get_pid_json();

        if event.paths.contains(&pid_path) && fs::exists(&pid_path)? {
            let file = File::open(pid_path)?;

            let reader = BufReader::new(file);

            self.info = InstanceInfo::from_reader(reader)?;

            if let Some(ref info) = self.info {
                self.watcher
                    .watch(&info.get_state_path(), RecursiveMode::NonRecursive)?;
            }
        }

        if let Some(ref info) = self.info {
            self.last_state = Some(State::parse_state(info)?);

            info!(state = ?self.last_state);
        }

        Ok(())
    }
}
