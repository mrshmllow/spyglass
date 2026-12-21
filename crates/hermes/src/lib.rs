use std::{
    fs::{self, File},
    io::{BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use tracing::instrument;

use crate::error::HermesError;

pub mod error;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Screen {
    // WhichFabricVariantAmIOn
    #[serde(rename = "wfvaio")]
    pub fabric_variant: Option<String>,

    pub is_pause: bool,

    pub class: Option<String>,

    pub title: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    pub last_world_joined: Option<PathRef>,
    pub world: Option<PathRef>,
    pub open_to_lan: Option<bool>,
    pub screen: Screen,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceInfo {
    /// Omitted when the Java side has pid == -1
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_log: Option<PathRef>,

    pub is_server: bool,
    pub game_dir: PathBuf,
    pub game_version: String,
    pub disabled_features: Vec<String>,
    pub mods: Vec<ModInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModInfo {
    pub name: String,
    pub id: String,
    pub version: String,
    pub origin: Origin,
}

/// Output of HermesCore.pathToJsonObject
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathRef {
    /// If true, `path` is relative to the game directory
    pub relative: bool,
    /// Always uses forward slashes
    pub path: PathBuf,
}

impl PathRef {
    #[must_use]
    pub fn resolve(&self, game_dir: &Path) -> PathBuf {
        if self.relative {
            game_dir.join(&self.path)
        } else {
            self.path.clone()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "UPPERCASE")]
pub enum Origin {
    Path(PathOrigin),
    Nested(String),
    Unknown(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PathOrigin {
    Single(PathRef),
    /// `origin.toString()`, used when there isn't exactly one path
    Other(String),
}

#[instrument(level = "debug", ret)]
pub fn get_pid_instance_directory() -> Result<PathBuf, HermesError> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
        .map(|base| base.join("MCSRHermes/instances"))
        .ok_or(HermesError::NoRuntimeDirError)
}

#[derive(Debug, Clone, Copy)]
pub struct Alive {
    pub pid: i64,

    /// `None` after a clean shutdown
    pub heartbeat: Option<SystemTime>,
}

impl Alive {
    pub fn read<R: Read>(reader: &mut R) -> Result<Self, HermesError> {
        let mut buf = [0u8; 16];

        reader.read_exact(&mut buf)?;

        let [pid, millis] = bytemuck::cast::<[u8; 16], [i64; 2]>(buf).map(i64::from_be);

        let pid = i64::from_be(pid);
        let millis = i64::from_be(millis);

        Ok(Self {
            pid,

            heartbeat: u64::try_from(millis)
                .ok()
                .map(|ms| std::time::UNIX_EPOCH + Duration::from_millis(ms)),
        })
    }
}

impl InstanceInfo {
    // returns None if there was no hermes mod running.
    pub fn from_reader<R: Read>(reader: R) -> Result<Option<Self>, HermesError> {
        Ok(Some(serde_json::from_reader(reader)?))
    }

    #[must_use]
    pub fn get_state_path(&self) -> PathBuf {
        self.game_dir.join("hermes/state.json")
    }
}

impl State {
    pub fn parse_state(info: &InstanceInfo) -> Result<Self, HermesError> {
        let state_path = info.get_state_path();

        if !fs::exists(&state_path)? {
            return Err(HermesError::NoStateJsonError);
        }

        let file = File::open(state_path)?;
        let reader = BufReader::new(file);

        Ok(serde_json::from_reader(reader)?)
    }
}
