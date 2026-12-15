use std::{path::PathBuf, str::FromStr, sync::Arc};

use hex_color::HexColor;
use knus::{
    DecodeScalar,
    ast::{Literal, TypeName},
    decode::Context,
    errors::DecodeError,
    span::Spanned,
    traits::ErrorSpan,
};
use ordered_float::NotNan;
use regex::Regex;
use smithay::utils::{Point, Rectangle, Size};

use crate::types::{self, ConfigError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NotNanFloat(pub NotNan<f64>);

#[derive(Debug, Clone)]
pub struct Pattern(pub Regex);

#[derive(Clone, Debug, PartialEq, knus::Decode, Eq)]
pub struct Sensitivity {
    #[knus(argument)]
    pub value: NotNanFloat,
}

impl Default for Sensitivity {
    fn default() -> Self {
        Self {
            value: NotNanFloat(NotNan::new(1.0).unwrap()),
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq, knus::Decode)]
pub struct Input {
    /// Will override the parent wayland session's value.
    #[knus(child, unwrap(argument))]
    pub layout: Option<Arc<String>>,
    /// Will override the parent wayland session's value.
    #[knus(child, unwrap(argument))]
    pub repeat_rate: Option<u32>,
    /// Will override the parent wayland session's value.
    #[knus(child, unwrap(argument))]
    pub repeat_delay: Option<u32>,

    #[knus(child)]
    pub sensitivity: Option<Sensitivity>,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, knus::DecodeScalar)]
pub enum AnchorPosition {
    TopLeft,
    Top,
    TopRight,
    #[default]
    Left,
    Right,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct Anchor {
    #[knus(argument)]
    pub position: AnchorPosition,

    #[knus(property)]
    pub x: Option<i32>,

    #[knus(property)]
    pub y: Option<i32>,
}

#[derive(Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct WindowMatch {
    #[knus(property, str)]
    pub title: Option<Pattern>,

    #[knus(property, str)]
    pub app_id: Option<Pattern>,
}

#[derive(Debug, PartialEq, Eq, knus::Decode, Clone)]
pub struct WindowRule {
    #[knus(children(name = "match"))]
    pub matches: Vec<WindowMatch>,

    #[knus(child, unwrap(argument))]
    pub opacity: NotNanFloat,

    #[knus(child)]
    pub anchor: Option<Anchor>,

    #[knus(child)]
    pub hide: bool,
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

#[derive(Default, Debug, PartialEq, Eq, knus::Decode)]
#[expect(clippy::struct_field_names)]
pub struct Theme {
    #[knus(property, str)]
    pub background: Option<HexColor>,

    #[knus(property)]
    pub cursor_theme: Option<Arc<String>>,
    #[knus(property)]
    pub cursor_icon: Option<Arc<String>>,
    #[knus(property)]
    pub cursor_size: Option<u32>,
}

#[derive(Default, Copy, Debug, PartialEq, Eq, knus::Decode, Clone)]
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
    #[knus(child)]
    pub src: Dimensions,
    #[knus(child)]
    pub dst: Dimensions,

    #[knus(children(name = "colour-key"))]
    pub colour_keys: Vec<ColourKey>,
}

#[derive(Debug, Hash, PartialEq, Eq, Default, knus::Decode, Clone)]
pub struct Resolution(#[knus(argument)] pub u32, #[knus(argument)] pub u32);

#[derive(Debug, PartialEq, Eq, Default, knus::Decode)]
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
    pub theme: Option<Theme>,

    #[knus(children(name = "action"))]
    pub actions: Vec<Arc<Bind>>,
    #[knus(children(name = "remap"))]
    pub remaps: Vec<Arc<Remap>>,
    #[knus(children(name = "mirror"))]
    pub mirrors: Vec<Arc<Mirror>>,
    #[knus(children(name = "image"))]
    pub images: Vec<Arc<Image>>,
    #[knus(children(name = "window-rule"))]
    pub window_rule: Vec<Arc<WindowRule>>,
}

#[derive(Debug, PartialEq, Eq, Default, knus::Decode)]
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

#[derive(Debug, PartialEq, Eq, Default, knus::Decode)]
pub struct KdlConfig {
    #[knus(children(name = "profile"))]
    pub profiles: Vec<Arc<Profile>>,

    #[knus(child, unwrap(argument))]
    pub default_profile: Arc<String>,

    #[knus(child, default = false)]
    pub debug: bool,

    #[knus(child, default = false)]
    pub tearing: bool,

    #[knus(child, unwrap(argument))]
    pub xwayland_satellite: Option<String>,
}

impl<S: ErrorSpan> DecodeScalar<S> for NotNanFloat {
    fn type_check(type_name: &Option<Spanned<TypeName, S>>, ctx: &mut Context<S>) {
        <f64 as DecodeScalar<S>>::type_check(type_name, ctx);
    }

    fn raw_decode(
        value: &Spanned<Literal, S>,
        ctx: &mut Context<S>,
    ) -> Result<Self, DecodeError<S>> {
        let f = <f64 as DecodeScalar<S>>::raw_decode(value, ctx)?;

        NotNan::new(f)
            .map(NotNanFloat)
            .map_err(|e| DecodeError::conversion(value, e))
    }
}

impl Eq for Pattern {}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl FromStr for Pattern {
    type Err = regex::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Regex::new(s).map(Pattern)
    }
}

impl From<AnchorPosition> for types::AnchorPosition {
    fn from(value: AnchorPosition) -> Self {
        match value {
            AnchorPosition::TopLeft => Self::TopLeft,
            AnchorPosition::Top => Self::Top,
            AnchorPosition::TopRight => Self::TopRight,
            AnchorPosition::Left => Self::Left,
            AnchorPosition::Right => Self::Right,
            AnchorPosition::BottomLeft => Self::BottomLeft,
            AnchorPosition::BottomRight => Self::BottomRight,
        }
    }
}

impl<H> From<Dimensions> for Rectangle<u32, H> {
    fn from(value: Dimensions) -> Self {
        Self::new(Point::new(value.x, value.y), Size::new(value.w, value.h))
    }
}

impl<H> TryFrom<Dimensions> for Rectangle<i32, H> {
    type Error = ConfigError;

    fn try_from(value: Dimensions) -> Result<Self, Self::Error> {
        Ok(Self::new(
            Point::new(i32::try_from(value.x)?, i32::try_from(value.y)?),
            Size::new(i32::try_from(value.w)?, i32::try_from(value.h)?),
        ))
    }
}
