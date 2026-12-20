use std::{fs, path::PathBuf};

use crate::{de::parse_config, schema::ConfigDoc, types::ConfigError};

pub mod binding;
mod de;
pub mod schema;
pub mod types;

fn get_config_dir() -> Result<PathBuf, ConfigError> {
    let xdg_dirs = xdg::BaseDirectories::with_prefix("spyglass");
    xdg_dirs.get_config_home().ok_or(ConfigError::HomeError)
}

pub fn load() -> Result<ConfigDoc, ConfigError> {
    let config_dir = get_config_dir()?;
    let config_path = config_dir.join("config.kdl");
    let name = config_path.to_string_lossy();

    let source = fs::read_to_string(&config_path).map_err(|source| ConfigError::IoError {
        path: config_path.clone(),
        source,
    })?;

    let doc: ConfigDoc = parse_config(&source, name.to_string())?;

    Ok(doc)
}
