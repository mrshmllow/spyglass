use std::{path::PathBuf, sync::Arc};

use hex_color::HexColor;

#[derive(Default, Clone, Debug, PartialEq, knus::Decode)]
pub struct Sensitivity {
    #[knus(argument, default = 1.0)]
    pub value: f64,

    #[knus(property, default)]
    pub raw: Option<f64>,
}

#[derive(Default, Debug, PartialEq, knus::Decode)]
pub struct Input {
    /// Will override the parent wayland session's value.
    #[knus(child, unwrap(argument))]
    pub layout: Option<Arc<String>>,
    /// Will override the parent wayland session's value.
    #[knus(child, unwrap(argument))]
    pub repeat_rate: Option<i32>,
    /// Will override the parent wayland session's value.
    #[knus(child, unwrap(argument))]
    pub repeat_delay: Option<i32>,

    #[knus(child)]
    pub sensitivity: Option<Sensitivity>,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, knus::DecodeScalar)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    #[default]
    Left,
    Right,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Default, PartialEq, Eq, knus::DecodeScalar, Clone, Hash, Copy)]
pub enum Gamestate {
    #[default]
    Always,
    InGame,
}

#[derive(Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct Bind {
    #[knus(argument)]
    pub key: Arc<String>,

    /// Only apply when game is in given state
    #[knus(property, default)]
    pub when: Gamestate,

    #[knus(property)]
    pub toggle_scene: Option<Arc<String>>,

    #[knus(property, default)]
    pub toggle_floating: bool,
}

#[derive(Debug, PartialEq, Eq, knus::Decode)]
pub struct Remap {
    #[knus(argument, str)]
    pub original: String,
    #[knus(argument, str)]
    pub remapped: String,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, knus::DecodeScalar)]
pub enum CursorShapeValue {
    #[default]
    Default,
    Crosshair,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, knus::Decode)]
pub struct NinbAnchor {
    #[knus(argument, default)]
    pub anchor: Anchor,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, knus::Decode)]
pub struct CursorShape {
    #[knus(argument, default)]
    pub shape: CursorShapeValue,
}

#[derive(Default, Debug, PartialEq, Eq, knus::Decode)]
pub struct Theme {
    #[knus(property, str, default=Some(HexColor::default()))]
    pub background: Option<HexColor>,

    #[knus(child)]
    pub ninb_anchor: Option<NinbAnchor>,

    #[knus(child)]
    pub cursor_shape: Option<CursorShape>,
}

#[derive(Default, Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct Dimensions {
    #[knus(property)]
    pub x: u32,
    #[knus(property)]
    pub y: u32,
    #[knus(property)]
    pub w: u32,
    #[knus(property)]
    pub h: u32,
}

#[derive(Default, Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct ColourKey {
    #[knus(argument, str)]
    pub input: HexColor,
    #[knus(argument, str)]
    pub output: HexColor,
}

#[derive(Default, Debug, PartialEq, Eq, knus::Decode)]
pub struct Image {
    #[knus(argument)]
    pub path: PathBuf,

    #[knus(child)]
    pub dst: Dimensions,
}

#[derive(Default, Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct Mirror {
    #[knus(argument)]
    pub name: Arc<String>,

    #[knus(child)]
    pub src: Dimensions,
    #[knus(child)]
    pub dst: Dimensions,

    #[knus(children(name = "colour-key"))]
    pub colour_keys: Vec<ColourKey>,
}

#[derive(Debug, Hash, PartialEq, Eq, Default, knus::Decode, Clone)]
pub struct Resolution(#[knus(argument)] pub u32, #[knus(argument)] pub u32);

#[derive(Debug, PartialEq, Default, knus::Decode)]
pub struct Scene {
    #[knus(argument)]
    pub name: Arc<String>,

    #[knus(child)]
    pub resolution: Option<Resolution>,

    #[knus(children(name = "extend"), unwrap(argument))]
    pub extends: Vec<Arc<String>>,

    #[knus(child, default)]
    pub input: Input,

    #[knus(child)]
    pub theme: Theme,

    #[knus(children(name = "action"))]
    pub actions: Vec<Arc<Bind>>,
    #[knus(children(name = "remap"))]
    pub remaps: Vec<Arc<Remap>>,
    #[knus(children(name = "mirror"))]
    pub mirrors: Vec<Arc<Mirror>>,
    #[knus(children(name = "image"))]
    pub images: Vec<Arc<Image>>,
}

#[derive(Debug, PartialEq, Default, knus::Decode)]
pub struct Profile {
    #[knus(argument)]
    pub name: Arc<String>,

    #[knus(property)]
    pub default_scene: Arc<String>,

    #[knus(children(name = "scene"))]
    pub scenes: Vec<Arc<Scene>>,

    #[knus(child, default)]
    pub input: Input,
}

#[derive(Debug, PartialEq, Default, knus::Decode)]
pub struct KdlConfig {
    #[knus(children(name = "profile"))]
    pub profiles: Vec<Arc<Profile>>,

    #[knus(child, unwrap(argument))]
    pub default_profile: Arc<String>,

    #[knus(child, default = false)]
    pub debug: bool,
}
