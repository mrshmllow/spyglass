use std::{collections::HashMap, fs, path::PathBuf};

use rgb::Rgb;
use smithay::utils::{Physical, Scale, Size};

use crate::{
    config::Config,
    schema::KdlConfig,
    types::{
        BindingId, ConfigError, CursorConfig, Disposition, Element, Image, Initial, Keystate,
        Mirror, RepeatValues, Window, WindowId, WindowInfo, WindowState,
    },
};

mod config;
mod schema;
pub mod types;

fn get_config_dir() -> Result<PathBuf, ConfigError> {
    let xdg_dirs = xdg::BaseDirectories::with_prefix("spyglass");
    xdg_dirs.get_config_home().ok_or(ConfigError::HomeError)
}

#[expect(clippy::unnecessary_wraps)]
fn write_default_kdl() -> Result<KdlConfig, ConfigError> {
    Ok(KdlConfig::default())
}

pub struct KdlBackend {
    config: Config,
    debug_enabled: bool,
}

impl KdlBackend {
    pub fn load() -> Result<Self, ConfigError> {
        let config_dir = get_config_dir()?;
        let config_path = config_dir.join("config.kdl");
        let name = config_path.to_string_lossy();

        let kdl_config = if config_path.exists() {
            let string = fs::read_to_string(&config_path)?;
            knus::parse(&name, &string)?
        } else {
            write_default_kdl()?
        };

        let debug_enabled = kdl_config.debug;
        let config = Config::new(kdl_config, &config_dir)?;

        Ok(Self {
            config,
            debug_enabled,
        })
    }

    #[must_use]
    pub fn init(&self) -> Initial {
        self.config.init()
    }

    #[must_use]
    pub fn tick(&self) -> Vec<Window> {
        if !self.debug_enabled {
            return Vec::new();
        }

        vec![Window {
            title: "KDL Config Backend Debug".to_string(),
            size: (300.0, 200.0),
            elements: vec![
                Element::Text(format!(
                    "overridden resolution: {:?}",
                    self.get_resolution()
                )),
                Element::Text(format!("actions: {:?}", self.get_actions())),
                Element::Text(format!("remaps: {:?}", self.get_remap_table())),
                Element::Text(format!("mirrors: {:?}", self.get_mirrors())),
                Element::Text(format!("background: {:?}", self.get_background())),
                Element::Text(format!("images: {:?}", self.get_images())),
                Element::Text(format!("sensitivity: {:?}", self.get_sensitivity())),
                Element::Text(format!("repeat: {:?}", self.get_repeat_values())),
            ],
        }]
    }

    pub fn action_callback(
        &mut self,
        id: BindingId,
        s: Keystate,
    ) -> Result<(Disposition, bool), ConfigError> {
        self.config.action_callback(id, s)
    }

    pub fn window_opened(&mut self, id: WindowId, info: WindowInfo) -> bool {
        self.config.window_opened(id, info)
    }

    pub fn window_updated(&mut self, id: WindowId, info: WindowInfo) -> bool {
        self.config.window_updated(id, info)
    }

    pub fn window_closed(&mut self, id: WindowId) -> bool {
        self.config.window_closed(id)
    }

    #[must_use]
    pub fn get_mirrors(&self) -> &[Mirror] {
        self.config.get_mirrors()
    }

    #[must_use]
    pub fn get_background(&self) -> Rgb<u8> {
        self.config.get_background()
    }

    #[must_use]
    pub fn get_images(&self) -> &[Image] {
        self.config.get_images()
    }

    #[must_use]
    pub fn get_remap_table(&self) -> &[(String, String)] {
        self.config.get_remap_table()
    }

    #[must_use]
    pub fn get_resolution(&self) -> Option<Size<i32, Physical>> {
        self.config.get_resolution()
    }

    #[must_use]
    pub fn get_actions(&self) -> &[(BindingId, String)] {
        self.config.get_actions()
    }

    #[must_use]
    pub fn get_sensitivity(&self) -> Scale<f64> {
        self.config.get_sensitivity()
    }

    #[must_use]
    pub fn get_cursor_config(&self) -> CursorConfig {
        self.config.get_cursor_config()
    }

    #[must_use]
    pub const fn get_windows(&self) -> &HashMap<WindowId, WindowState> {
        self.config.get_windows()
    }

    pub fn all_action_keys(&self) -> impl Iterator<Item = &str> {
        self.config.all_action_keys()
    }

    pub fn all_remaps(&self) -> impl Iterator<Item = (&str, &str)> {
        self.config.all_remaps_keys()
    }

    /// returns the repeat delay and repeat rate
    #[must_use]
    pub fn get_repeat_values(&self) -> RepeatValues {
        self.config.get_repeat_values()
    }
}
