use std::path::PathBuf;

use miette::Diagnostic;
use rgb::Rgb;
use smithay::utils::{Logical, Physical, Point, Rectangle};
use thiserror::Error;

pub type BindingString = String;
pub type BindingId = u32;
pub type WindowId = u32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepeatValues {
    pub rate: Option<i32>,
    pub delay: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disposition {
    Consume,
    PassThrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Keystate {
    Released,
    Pressed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mirror {
    pub src: Rectangle<u32, Logical>,
    pub dst: Rectangle<u32, Logical>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub path: PathBuf,
    pub dst: Rectangle<i32, Physical>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Initial {
    pub background: Rgb<u8>,
    pub cursor: CursorConfig,
    pub tearing: bool,
    pub xwayland_satellite: Option<String>,
    pub repeat_values: RepeatValues,
}

#[derive(Debug, Clone, Default, Eq)]
pub struct CursorConfig {
    pub theme: Option<String>,
    pub icon: Option<String>,
    pub size: Option<u32>,
}

impl PartialEq for CursorConfig {
    fn eq(&self, other: &Self) -> bool {
        self.theme == other.theme && self.icon == other.icon && self.size == other.size
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub title: String,
    pub size: (f32, f32),
    pub elements: Vec<Element>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorPosition {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    BottomRight,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Anchor {
    Anchored(AnchorPosition, (i32, i32)),
    Free,
}

impl<H> From<Anchor> for Point<i32, H> {
    fn from(value: Anchor) -> Self {
        match value {
            Anchor::Anchored(_, offset) => Self::from(offset),
            Anchor::Free => Self::new(0, 0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub app_id: Option<String>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowState {
    pub visible: bool,
    pub opacity: f32,
    pub anchor: Anchor,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            visible: true,
            opacity: 1.0,
            anchor: Anchor::Free,
        }
    }
}

#[derive(Debug, Error, Diagnostic)]
pub enum ConfigError {
    #[error("invalid resolution ({0}x{1})")]
    InvalidResolution(u32, u32),
    #[error("invalid sensitivity ({0})")]
    InvalidSensitivity(f64),
    #[error("invalid opacity ({0})")]
    InvalidOpacity(f64),

    #[error(transparent)]
    #[diagnostic()]
    IoError(#[from] std::io::Error),

    #[error(transparent)]
    #[diagnostic(transparent)]
    KDLError(#[from] knus::errors::Error),

    #[error("default-profile {0:} not found")]
    #[diagnostic()]
    DefaultProfileNotFound(String),

    #[error("default-scene {0:} not found in profile {1:?}")]
    #[diagnostic()]
    DefaultSceneNotFound(String, String),

    #[error("scene {0:?} extends unknown scene {1:?} in profile {2:?}")]
    #[diagnostic(help("double check your spelling and that this scene exists"))]
    ExtendsUnknownScene(String, String, String),

    #[error("in profile {0:?} there is a dependency cycle involving scene {1:?}")]
    #[diagnostic(help(
        "there is a scene that depends on itself. You should check your `extend` keywords."
    ))]
    SceneCycle(String, String),

    #[error("attempt to switch to scene {0:?} which does not exist in profile {1:?}")]
    #[diagnostic()]
    SwitchToNonexistentScene(String, String),

    #[error("duplicate scene {0:?} in profile {1:?}")]
    #[diagnostic()]
    DuplicateScene(String, String),

    #[error("could not get HOME")]
    #[diagnostic()]
    HomeError,

    #[error("tried casting a value")]
    #[diagnostic()]
    TryFromIntError(#[from] std::num::TryFromIntError),
}
