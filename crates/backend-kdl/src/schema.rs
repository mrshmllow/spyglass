use bitflags::bitflags;
use indexmap::IndexMap;
use std::collections::HashMap;
use std::fmt::Display;
use std::num::NonZeroU32;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use hex_color::HexColor;
use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};
use regex::Regex;
pub use typed_floats::NonNaNFinite;

use crate::binding::{KeyTarget, WildCardBindingSpec};
use crate::de::{
    FromKdlValue, NodeReader, decode_value, from_kdl_str, missing_child, parse_flag_node,
    parse_scalar_node, set_once, undefined_layer, undefined_uses, unknown_node,
};
use crate::types::{COLOUR_KEY_MAX_MAPS, LocatedError};

const OPACITY_RANGE: RangeInclusive<f32> = 0.0..=1.0;
const CURSOR_SIZE_RANGE: RangeInclusive<NonZeroU32> =
    NonZeroU32::new(1).unwrap()..=NonZeroU32::new(512).unwrap();
pub const MAXIMUM_RESOLUTION_PX: u32 = 16384;

bitflags! {
    /// Modifiers ordered by specificity (number of set bits).
    #[derive(PartialEq, Eq, Hash, Debug, Clone, Copy)]
    pub struct State: u32 {
        const CURSOR_GRABBED = 1 << 0;
        const CURSOR_FREE = 1 << 1;
        const WORLD = 1 << 2;
        const NO_WORLD = 1 << 3;
    }
}

impl Default for State {
    fn default() -> Self {
        Self::CURSOR_FREE
    }
}

impl FromStr for State {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "cursor-grabbed" => Ok(Self::CURSOR_GRABBED),
            "cursor-free" => Ok(Self::CURSOR_FREE),
            "no-world" => Ok(Self::NO_WORLD),
            "world" => Ok(Self::WORLD),
            _ => Err(format!("unknown state `{s}`")),
        }
    }
}

impl FromKdlValue for State {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        from_kdl_str(value)
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct XkbLayout {
    pub layout: String,
    pub options: Option<String>,
}

impl Default for XkbLayout {
    fn default() -> Self {
        Self {
            layout: "default".into(),
            options: None,
        }
    }
}

#[derive(Debug, Hash, Default, Clone)]
pub struct PartialInput {
    pub layout: Option<Arc<XkbLayout>>,
    pub repeat_rate: Option<u32>,
    pub repeat_delay: Option<u32>,
    pub sensitivity: Option<NonNaNFinite>,
}

#[derive(Debug, Clone)]
pub struct Input {
    pub layout: Arc<XkbLayout>,
    pub repeat_rate: u32,
    pub repeat_delay: u32,
    pub sensitivity: NonNaNFinite,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            layout: XkbLayout::default().into(),
            repeat_rate: 40,
            repeat_delay: 300,
            sensitivity: 1.0.try_into().unwrap(),
        }
    }
}

#[derive(Debug, Hash, Default, Clone, PartialEq, Eq)]
pub struct PartialTheme {
    pub background: Option<HexColor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub background: HexColor,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: HexColor {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CursorConfig {
    pub name: Option<String>,
    pub size: Option<NonZeroU32>,
    pub wildcard: Option<String>,
    pub overrides: HashMap<String, String>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorPosition {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    BottomRight,
    Bottom,
    Center,
}

impl FromStr for AnchorPosition {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "top-left" => Ok(Self::TopLeft),
            "top" => Ok(Self::Top),
            "top-right" => Ok(Self::TopRight),
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            "bottom-left" => Ok(Self::BottomLeft),
            "bottom-right" => Ok(Self::BottomRight),
            "bottom" => Ok(Self::Bottom),
            "center" => Ok(Self::Center),
            _ => Err(format!("unknown anchor position `{s}`")),
        }
    }
}

impl FromKdlValue for AnchorPosition {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        from_kdl_str(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position<T = i32> {
    pub anchor: AnchorPosition,
    pub x: T,
    pub y: T,
}

#[derive(Debug, Clone)]
pub struct Rect<S = Scalar<u32>> {
    pub anchor: Option<AnchorPosition>,
    pub x: Scalar<i32>,
    pub y: Scalar<i32>,
    pub w: S,
    pub h: S,
}

pub type ColourKeys = IndexMap<HexColor, (Option<HexColor>, Option<u8>)>;

#[derive(Debug, Clone)]
pub struct Mirror {
    pub name: Arc<String>,
    pub depth: i32,
    pub src: Rect,
    pub dst: Rect<Option<Scalar<u32>>>,
    pub colour_keys: Arc<ColourKeys>,
}

#[derive(Debug, Clone)]
pub struct Image {
    pub name: Arc<String>,
    pub depth: i32,
    pub path: PathBuf,
    pub dst: Rect<Option<Scalar<u32>>>,
}

#[derive(Debug, Clone)]
pub struct WindowMatch {
    pub title: Regex,
    pub app_id: Regex,
}

#[derive(Debug, Clone)]
pub struct WindowRule {
    pub name: Arc<String>,
    pub r#match: WindowMatch,
    pub place: Position,
    pub opacity: f32,
    pub depth: i32,
}

#[derive(Debug, Clone, PartialEq, Hash, Eq)]
pub struct TextSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub colour: HexColor,
}

#[derive(Debug, Clone)]
pub struct Text {
    pub name: Arc<String>,
    pub place: Position<Scalar<i32>>,
    pub spans: Arc<Vec<TextSpan>>,
    pub depth: i32,
}

#[derive(Debug, Clone)]
pub struct Remap {
    pub original: KeyTarget,
    pub remapped: KeyTarget,
}

#[derive(Debug, Hash, Clone, Copy, PartialEq, Eq, Default)]
enum ScalarKind {
    #[default]
    Px,
    WPercent,
    HPercent,
}

impl Display for ScalarKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Px => write!(f, "Pixels"),
            Self::WPercent => write!(f, "Screen Width %"),
            Self::HPercent => write!(f, "Screen Height %"),
        }
    }
}

impl FromStr for ScalarKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "px" => Ok(Self::Px),
            "w%" => Ok(Self::WPercent),
            "h%" => Ok(Self::HPercent),
            _ => Err(format!("unknown unit `{s}`")),
        }
    }
}

#[derive(Debug, Hash, Clone, Copy, PartialEq, Eq)]
pub enum Scalar<P> {
    Px(P),
    WPercent(NonNaNFinite),
    HPercent(NonNaNFinite),
}

#[derive(Debug, Hash, Default, Clone)]
pub struct Resolution {
    pub w: Option<Scalar<u32>>,
    pub h: Option<Scalar<u32>>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum ActionStatement {
    EnableLayer {
        layer: LayerId,
        duration: Option<Duration>,
    },
    DisableLayer {
        layer: LayerId,
    },
    ToggleLayer {
        layer: LayerId,
    },
    Spawn {
        once_key: Option<Arc<String>>,
        command: String,
        arguments: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Action {
    pub source: WildCardBindingSpec,
    pub r#while: Option<State>,
    pub unless_held: Option<KeyTarget>,
    pub when_held: Option<KeyTarget>,
    pub passthrough: Option<bool>,
    pub statements: Vec<ActionStatement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Event {
    Startup,
    Enter(State),
    Leave(State),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnEvent {
    pub event: Event,
    pub statements: Vec<ActionStatement>,
}

#[derive(Debug, Hash, Default, Clone)]
pub struct LayerProps {
    pub uses: Vec<ComponentId>,
    pub input: Option<PartialInput>,
    pub theme: Option<PartialTheme>,
    pub resolution: Option<Resolution>,
    pub clear_remaps: bool,
}

#[derive(Debug, Hash, Clone)]
pub struct Layer {
    pub name: Arc<String>,
    pub group: Option<Arc<String>>,
    pub props: LayerProps,
}

#[derive(Debug, Clone)]
pub enum Component {
    Image(Image),
    Mirror(Mirror),
    WindowRule(WindowRule),
    Text(Text),
}

impl Component {
    pub const fn name(&mut self) -> &mut Arc<String> {
        match self {
            Self::Image(image) => &mut image.name,
            Self::Mirror(mirror) => &mut mirror.name,
            Self::WindowRule(window_rule) => &mut window_rule.name,
            Self::Text(text) => &mut text.name,
        }
    }

    #[must_use]
    pub const fn depth(&self) -> i32 {
        match self {
            Self::Image(image) => image.depth,
            Self::Mirror(mirror) => mirror.depth,
            Self::WindowRule(window_rule) => window_rule.depth,
            Self::Text(text) => text.depth,
        }
    }

    pub const fn set_depth(&mut self, depth: i32) {
        match self {
            Self::Image(image) => image.depth = depth,
            Self::Mirror(mirror) => mirror.depth = depth,
            Self::WindowRule(window_rule) => window_rule.depth = depth,
            Self::Text(text) => text.depth = depth,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ComponentId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerId(pub usize);

pub type GroupId = Arc<String>;

#[derive(Debug, Default, Clone)]
pub struct ConfigDoc {
    pub base: LayerProps,
    pub cursor_theme: Option<CursorConfig>,
    pub xwayland_satellite: Option<PathBuf>,
    pub debug: bool,
    pub tearing: bool,
    pub remaps: Vec<Remap>,
    pub layers: Vec<Layer>,
    pub while_layers: Vec<(State, LayerProps)>,
    pub actions: Vec<Action>,
    pub on_events: Vec<OnEvent>,
    pub components: Vec<Component>,
}

fn parse_xkb_layout(node: &KdlNode) -> Result<XkbLayout, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let layout = r.opt_arg()?.unwrap_or_else(|| XkbLayout::default().layout);
    let options = r.opt_prop("options")?;
    r.finish()?;
    Ok(XkbLayout { layout, options })
}

fn parse_partial_input(node: &KdlNode) -> Result<PartialInput, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let mut layout = None;
    let mut repeat_rate = None;
    let mut repeat_delay = None;
    let mut sensitivity = None;

    for child in r.children() {
        match child.name().value() {
            "layout" => set_once(&mut layout, child, parse_xkb_layout(child)?)?,
            "repeat-rate" => set_once(&mut repeat_rate, child, parse_scalar_node(child, "rate")?)?,
            "repeat-delay" => {
                set_once(&mut repeat_delay, child, parse_scalar_node(child, "delay")?)?;
            }
            "sensitivity" => set_once(
                &mut sensitivity,
                child,
                parse_scalar_node(child, "sensitivity")?,
            )?,
            _ => return Err(unknown_node(child)),
        }
    }

    r.finish()?;
    Ok(PartialInput {
        layout: layout.map(Arc::new),
        repeat_rate,
        repeat_delay,
        sensitivity,
    })
}

fn parse_partial_theme(node: &KdlNode) -> Result<PartialTheme, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let background = r.opt_prop("background")?;
    r.finish()?;

    Ok(PartialTheme { background })
}

fn parse_cursor_override(node: &KdlNode) -> Result<String, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let entry = r.arg_entry("override")?;
    let value: String = decode_value(entry)?;
    let span = entry.span();
    r.finish()?;

    if value.trim().is_empty() {
        return Err(LocatedError::new(
            format!("cursor override {value:?} is empty"),
            span,
        ));
    }

    Ok(value)
}

fn parse_cursor_theme(node: &KdlNode) -> Result<CursorConfig, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let name = if let Some(entry) = r.opt_prop_entry("name") {
        let name: String = decode_value(entry)?;
        if name.trim().is_empty() {
            return Err(LocatedError::new(
                format!("cursor theme name {name:?} is empty"),
                entry.span(),
            ));
        }
        Some(name)
    } else {
        None
    };

    let size = if let Some(entry) = r.opt_prop_entry("size") {
        let size: NonZeroU32 = decode_value(entry)?;
        if !CURSOR_SIZE_RANGE.contains(&size) {
            return Err(LocatedError::new(
                format!("cursor size must be within range {CURSOR_SIZE_RANGE:?}"),
                entry.span(),
            ));
        }
        Some(size)
    } else {
        None
    };

    let mut wildcard = None;
    let mut overrides = HashMap::new();

    for child in r.children() {
        let key = child.name().value();
        if key.trim().is_empty() {
            return Err(LocatedError::new(
                format!("cursor icon name {key:?} is empty"),
                child.name().span(),
            ));
        }

        let target = parse_cursor_override(child)?;
        if key == "*" {
            set_once(&mut wildcard, child, target)?;
        } else {
            insert_unique(
                &mut overrides,
                key.to_string(),
                target,
                "cursor override",
                child,
            )?;
        }
    }

    r.finish()?;
    Ok(CursorConfig {
        name,
        size,
        wildcard,
        overrides,
    })
}

fn parse_position(node: &KdlNode) -> Result<Position, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let anchor = r.opt_prop("anchor")?.unwrap_or_default();
    let x = r.prop("x")?;
    let y = r.prop("y")?;

    r.finish()?;
    Ok(Position { anchor, x, y })
}

fn parse_scalar_position(node: &KdlNode) -> Result<Position<Scalar<i32>>, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let anchor = r.opt_prop("anchor")?.unwrap_or_default();
    let x = parse_dimension(r.prop_entry("x")?)?;
    let y = parse_dimension(r.prop_entry("y")?)?;

    r.finish()?;
    Ok(Position { anchor, x, y })
}

trait RectSize: Sized {
    fn parse_w_h(r: &mut NodeReader<'_>) -> Result<(Self, Self), LocatedError>;
}

impl RectSize for Scalar<u32> {
    fn parse_w_h(r: &mut NodeReader<'_>) -> Result<(Self, Self), LocatedError> {
        Ok((
            parse_dimension(r.prop_entry("w")?)?,
            parse_dimension(r.prop_entry("h")?)?,
        ))
    }
}

impl RectSize for Option<Scalar<u32>> {
    fn parse_w_h(r: &mut NodeReader<'_>) -> Result<(Self, Self), LocatedError> {
        Ok((
            r.opt_prop_entry("w").map(parse_dimension).transpose()?,
            r.opt_prop_entry("h").map(parse_dimension).transpose()?,
        ))
    }
}

fn parse_rect<S: RectSize>(node: &KdlNode) -> Result<Rect<S>, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let anchor = r.opt_prop("anchor")?;
    let x = parse_dimension(r.prop_entry("x")?)?;
    let y = parse_dimension(r.prop_entry("y")?)?;
    let (width, height) = S::parse_w_h(&mut r)?;

    r.finish()?;
    Ok(Rect {
        anchor,
        x,
        y,
        w: width,
        h: height,
    })
}

struct ParsedColourKey {
    input: HexColor,
    output: Option<HexColor>,
    tolerance: Option<u8>,
}

fn parse_colour_key(node: &KdlNode) -> Result<ParsedColourKey, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let input = r.arg::<HexColor>("in")?.with_a(255);
    let output = r.opt_arg()?;
    let tolerance = if let Some(entry) = r.opt_prop_entry("tolerance") {
        let tolerance: u8 = decode_value(entry)?;

        Some(tolerance)
    } else {
        None
    };

    r.finish()?;
    Ok(ParsedColourKey {
        input,
        output,
        tolerance,
    })
}

fn parse_mirror(node: &KdlNode) -> Result<Mirror, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let name = r.arg("name")?;
    let depth = r.opt_prop("depth")?.unwrap_or(0);
    let mut src = None;
    let mut dst = None;
    let mut colour_keys = IndexMap::new();

    for child in r.children() {
        match child.name().value() {
            "src" => set_once(&mut src, child, parse_rect(child)?)?,
            "dst" => set_once(&mut dst, child, parse_rect(child)?)?,
            "key" => {
                let key = parse_colour_key(child)?;

                if colour_keys.contains_key(&key.input) {
                    return Err(LocatedError::new(
                        format!(
                            "mirror {name} has duplicated colour key {:}",
                            key.input.display_rgb()
                        ),
                        child.span(),
                    ));
                }

                if colour_keys.len() >= COLOUR_KEY_MAX_MAPS {
                    return Err(LocatedError::new(
                        format!(
                            "there may only be {COLOUR_KEY_MAX_MAPS} colour keys in a single mirror",
                        ),
                        child.span(),
                    ));
                }

                colour_keys.insert(key.input, (key.output, key.tolerance));
            }
            _ => return Err(unknown_node(child)),
        }
    }

    r.finish()?;
    Ok(Mirror {
        name,
        depth,
        src: src.ok_or_else(|| missing_child(node, "src"))?,
        dst: dst.ok_or_else(|| missing_child(node, "dst"))?,
        colour_keys: colour_keys.into(),
    })
}

fn parse_image(node: &KdlNode) -> Result<Image, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let name = r.arg("name")?;
    let depth = r.opt_prop("depth")?;
    let mut path = None;
    let mut dst = None;

    for child in r.children() {
        match child.name().value() {
            "path" => set_once(&mut path, child, parse_scalar_node(child, "path")?)?,
            "dst" => set_once(&mut dst, child, parse_rect(child)?)?,
            _ => return Err(unknown_node(child)),
        }
    }

    r.finish()?;
    Ok(Image {
        name,
        depth: depth.unwrap_or(0),
        path: path.ok_or_else(|| missing_child(node, "path"))?,
        dst: dst.ok_or_else(|| missing_child(node, "dst"))?,
    })
}

fn parse_window_match(node: &KdlNode) -> Result<WindowMatch, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let title = r.prop("title")?;
    let app_id = r.prop("app-id")?;

    r.finish()?;
    Ok(WindowMatch { title, app_id })
}

fn parse_window_rule(node: &KdlNode) -> Result<WindowRule, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let name = r.arg("name")?;
    let depth = r.opt_prop("depth")?.unwrap_or(0);
    let mut r#match = None;
    let mut anchor = None;
    let mut opacity = None;

    for child in r.children() {
        match child.name().value() {
            "match" => set_once(&mut r#match, child, parse_window_match(child)?)?,
            "place" => set_once(&mut anchor, child, parse_position(child)?)?,
            "opacity" => {
                let mut child_reader = NodeReader::new(child)?;
                let entry = child_reader.arg_entry("opacity")?;
                let value: f32 = decode_value(entry)?;
                let span = entry.span();
                child_reader.finish()?;

                if !OPACITY_RANGE.contains(&value) {
                    return Err(LocatedError::new(
                        format!("{value:?} was not within range {OPACITY_RANGE:?}"),
                        span,
                    ));
                }

                set_once(&mut opacity, child, value)?;
            }
            _ => return Err(unknown_node(child)),
        }
    }

    r.finish()?;
    Ok(WindowRule {
        name,
        depth,
        r#match: r#match.ok_or_else(|| missing_child(node, "match"))?,
        place: anchor.ok_or_else(|| missing_child(node, "place"))?,
        opacity: opacity.unwrap_or(1.0),
    })
}

fn parse_text_span(node: &KdlNode) -> Result<TextSpan, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let text = r.arg("text")?;
    let bold = r.opt_prop("bold")?.unwrap_or(false);
    let italic = r.opt_prop("italic")?.unwrap_or(false);
    let colour = r.opt_prop("color")?.unwrap_or(HexColor {
        r: 0xFF,
        g: 0xFF,
        b: 0xFF,
        a: 0xFF,
    });

    r.finish()?;
    Ok(TextSpan {
        text,
        bold,
        italic,
        colour,
    })
}

fn parse_text(node: &KdlNode) -> Result<Text, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let name = r.arg("name")?;
    let depth = r.opt_prop("depth")?.unwrap_or(0);
    let mut spans = Vec::new();
    let mut place = None;

    for child in r.children() {
        match child.name().value() {
            "span" => spans.push(parse_text_span(child)?),
            "place" => set_once(&mut place, child, parse_scalar_position(child)?)?,
            _ => return Err(unknown_node(child)),
        }
    }

    r.finish()?;
    Ok(Text {
        name,
        depth,
        spans: spans.into(),
        place: place.ok_or_else(|| missing_child(node, "place"))?,
    })
}

fn parse_remap(node: &KdlNode) -> Result<Remap, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let original = r.arg("original")?;
    let remapped = r.arg("remapped")?;
    r.finish()?;
    Ok(Remap { original, remapped })
}

trait ScalarPixel: FromKdlValue {
    const ALLOW_NEGATIVE: bool;
}

impl ScalarPixel for u32 {
    const ALLOW_NEGATIVE: bool = false;
}

impl Scalar<u32> {
    // this is later checked clamped at runtime so this error is just to check pixel values at parse
    // time and relative units will be checked later.
    const fn known_above_max_resolution(self) -> bool {
        if let Self::Px(px) = self {
            return px > MAXIMUM_RESOLUTION_PX;
        }

        false
    }
}

impl ScalarPixel for i32 {
    const ALLOW_NEGATIVE: bool = true;
}

fn parse_percent(entry: &KdlEntry, allow_negative: bool) -> Result<NonNaNFinite, LocatedError> {
    let value = decode_value::<NonNaNFinite>(entry)?;
    if !allow_negative && value.get() < 0.0 {
        return Err(LocatedError::new(
            format!("expected non-negative number, got {}", value.get()),
            entry.span(),
        ));
    }
    Ok(value)
}

fn parse_dimension<P: ScalarPixel>(entry: &KdlEntry) -> Result<Scalar<P>, LocatedError> {
    let kind = match entry.ty() {
        Some(ty) => ty
            .value()
            .parse()
            .map_err(|msg| LocatedError::new(msg, ty.span()))?,
        None => ScalarKind::Px,
    };

    match kind {
        ScalarKind::Px => Ok(Scalar::Px(decode_value(entry)?)),
        ScalarKind::WPercent => Ok(Scalar::WPercent(parse_percent(entry, P::ALLOW_NEGATIVE)?)),
        ScalarKind::HPercent => Ok(Scalar::HPercent(parse_percent(entry, P::ALLOW_NEGATIVE)?)),
    }
}

fn parse_resolution(node: &KdlNode) -> Result<Resolution, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let mut res = Resolution::default();

    if let Some(entry) = r.opt_prop_entry("w") {
        res.w = Some(parse_dimension(entry)?);

        if res.w.is_some_and(Scalar::<u32>::known_above_max_resolution) {
            return Err(LocatedError::new(
                format!("width above {MAXIMUM_RESOLUTION_PX} is not allowed."),
                entry.span(),
            ));
        }
    }

    if let Some(entry) = r.opt_prop_entry("h") {
        res.h = Some(parse_dimension(entry)?);

        if res.h.is_some_and(Scalar::<u32>::known_above_max_resolution) {
            return Err(LocatedError::new(
                format!("height above {MAXIMUM_RESOLUTION_PX} is not allowed."),
                entry.span(),
            ));
        }
    }

    r.finish()?;
    Ok(res)
}

fn parse_layer_ref(
    r: &mut NodeReader<'_>,
    node: &KdlNode,
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<LayerId, LocatedError> {
    let name: Arc<String> = r.arg("layer")?;
    layer_ids
        .get(&name)
        .copied()
        .ok_or_else(|| undefined_layer(node, &name))
}

fn parse_enable_layer(
    node: &KdlNode,
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<ActionStatement, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let layer = parse_layer_ref(&mut r, node, layer_ids)?;
    let duration = r.opt_prop("duration")?;
    r.finish()?;
    Ok(ActionStatement::EnableLayer { layer, duration })
}

fn parse_disable_layer(
    node: &KdlNode,
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<ActionStatement, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let layer = parse_layer_ref(&mut r, node, layer_ids)?;
    r.finish()?;
    Ok(ActionStatement::DisableLayer { layer })
}

fn parse_toggle_layer(
    node: &KdlNode,
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<ActionStatement, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let layer = parse_layer_ref(&mut r, node, layer_ids)?;
    r.finish()?;
    Ok(ActionStatement::ToggleLayer { layer })
}

fn parse_spawn(node: &KdlNode) -> Result<ActionStatement, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let command = r.arg("command")?;
    let mut arguments = Vec::new();
    while let Some(arg) = r.opt_arg()? {
        arguments.push(arg);
    }
    let once_key = r.opt_prop("key")?;
    r.finish()?;
    Ok(ActionStatement::Spawn {
        once_key,
        command,
        arguments,
    })
}

fn parse_action_statements(
    children: &[KdlNode],
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<Vec<ActionStatement>, LocatedError> {
    let mut statements = Vec::new();

    for child in children {
        match child.name().value() {
            "enable-layer" => statements.push(parse_enable_layer(child, layer_ids)?),
            "disable-layer" => statements.push(parse_disable_layer(child, layer_ids)?),
            "toggle-layer" => statements.push(parse_toggle_layer(child, layer_ids)?),
            "spawn" => statements.push(parse_spawn(child)?),
            _ => return Err(unknown_node(child)),
        }
    }

    Ok(statements)
}

fn parse_action(
    node: &KdlNode,
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<Action, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let source = r.arg("source")?;
    let r#while = r.opt_prop("while")?;
    let unless_held = r.opt_prop("unless-held")?;
    let when_held = r.opt_prop("when-held")?;
    let passthrough = r.opt_prop("passthrough")?;
    let statements = parse_action_statements(r.children(), layer_ids)?;

    r.finish()?;
    Ok(Action {
        source,
        r#while,
        unless_held,
        when_held,
        passthrough,
        statements,
    })
}

enum EventKind {
    Startup,
    Enter,
    Leave,
}

impl FromStr for EventKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "startup" => Ok(Self::Startup),
            "enter" => Ok(Self::Enter),
            "leave" => Ok(Self::Leave),
            _ => Err(format!("unknown event `{s}`")),
        }
    }
}

impl FromKdlValue for EventKind {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        from_kdl_str(value)
    }
}

fn parse_on(
    node: &KdlNode,
    layer_ids: &HashMap<Arc<String>, LayerId>,
) -> Result<OnEvent, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let kind: EventKind = r.arg("event")?;
    let event = match kind {
        EventKind::Startup => Event::Startup,
        EventKind::Enter => Event::Enter(r.arg("state")?),
        EventKind::Leave => Event::Leave(r.arg("state")?),
    };
    let statements = parse_action_statements(r.children(), layer_ids)?;

    r.finish()?;
    Ok(OnEvent { event, statements })
}

fn parse_layer_props(
    children: &[KdlNode],
    component_ids: &HashMap<Arc<String>, ComponentId>,
) -> Result<LayerProps, LocatedError> {
    let mut uses = Vec::new();
    let mut input = None;
    let mut theme = None;
    let mut resolution = None;
    let mut clear_remaps = None;

    for child in children {
        match child.name().value() {
            "use" => {
                let name: String = parse_scalar_node(child, "use")?;

                let Some(id) = component_ids.get(&name) else {
                    return Err(undefined_uses(child, &name));
                };

                uses.push(*id);
            }
            "input" => set_once(&mut input, child, parse_partial_input(child)?)?,
            "theme" => set_once(&mut theme, child, parse_partial_theme(child)?)?,
            "resolution" => set_once(&mut resolution, child, parse_resolution(child)?)?,
            "clear-remaps" => set_once(&mut clear_remaps, child, parse_flag_node(child)?)?,
            _ => return Err(unknown_node(child)),
        }
    }

    Ok(LayerProps {
        uses,
        input,
        theme,
        resolution,
        clear_remaps: clear_remaps.unwrap_or(false),
    })
}

fn parse_layer(
    node: &KdlNode,
    component_ids: &HashMap<Arc<String>, ComponentId>,
) -> Result<Layer, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let name = r.arg("name")?;
    let group = r.opt_prop("group")?;
    let props = parse_layer_props(r.children(), component_ids)?;

    r.finish()?;
    Ok(Layer { name, group, props })
}

fn parse_while(
    node: &KdlNode,
    component_ids: &HashMap<Arc<String>, ComponentId>,
) -> Result<(State, LayerProps), LocatedError> {
    let mut r = NodeReader::new(node)?;
    let state = r.arg("state")?;
    let props = parse_layer_props(r.children(), component_ids)?;

    r.finish()?;
    Ok((state, props))
}

fn insert_unique<K: Eq + std::hash::Hash + std::fmt::Display, V>(
    map: &mut HashMap<K, V>,
    key: K,
    value: V,
    kind: &str,
    node: &KdlNode,
) -> Result<(), LocatedError> {
    if map.contains_key(&key) {
        return Err(LocatedError::new(
            format!("duplicate {kind} `{key}`"),
            node.name().span(),
        ));
    }
    map.insert(key, value);
    Ok(())
}

#[derive(Default)]
struct TopLevelNodes<'a> {
    input: Option<PartialInput>,
    theme: Option<PartialTheme>,
    cursor_theme: Option<CursorConfig>,
    resolution: Option<Resolution>,
    xwayland_satellite: Option<PathBuf>,
    debug: Option<bool>,
    tearing: Option<bool>,
    remaps: Vec<Remap>,
    components: Vec<Component>,
    component_ids: HashMap<Arc<String>, ComponentId>,
    layer_nodes: Vec<&'a KdlNode>,
    while_nodes: Vec<&'a KdlNode>,
    use_nodes: Vec<&'a KdlNode>,
    action_nodes: Vec<&'a KdlNode>,
    on_nodes: Vec<&'a KdlNode>,
}

fn collect_top_level_nodes(doc: &KdlDocument) -> Result<TopLevelNodes<'_>, LocatedError> {
    let mut top = TopLevelNodes::default();
    let mut push_component = |name: Arc<String>, component: Component, node: &KdlNode| {
        insert_unique(
            &mut top.component_ids,
            name,
            ComponentId(top.components.len()),
            "component",
            node,
        )?;
        top.components.push(component);
        Ok::<_, LocatedError>(())
    };

    for node in doc.nodes() {
        match node.name().value() {
            "input" => set_once(&mut top.input, node, parse_partial_input(node)?)?,
            "theme" => set_once(&mut top.theme, node, parse_partial_theme(node)?)?,
            "cursor-theme" => set_once(&mut top.cursor_theme, node, parse_cursor_theme(node)?)?,
            "resolution" => set_once(&mut top.resolution, node, parse_resolution(node)?)?,
            "xwayland-satellite" => {
                set_once(
                    &mut top.xwayland_satellite,
                    node,
                    parse_scalar_node::<PathBuf>(node, "path")?,
                )?;
            }
            "debug" => set_once(&mut top.debug, node, parse_flag_node(node)?)?,
            "tearing" => set_once(&mut top.tearing, node, parse_flag_node(node)?)?,
            "remap" => top.remaps.push(parse_remap(node)?),
            "image" => {
                let image = parse_image(node)?;
                push_component(image.name.clone(), Component::Image(image), node)?;
            }
            "mirror" => {
                let mirror = parse_mirror(node)?;
                push_component(mirror.name.clone(), Component::Mirror(mirror), node)?;
            }
            "window-rule" => {
                let rule = parse_window_rule(node)?;
                push_component(rule.name.clone(), Component::WindowRule(rule), node)?;
            }
            "text" => {
                let text = parse_text(node)?;
                push_component(text.name.clone(), Component::Text(text), node)?;
            }
            "layer" => top.layer_nodes.push(node),
            "while" => top.while_nodes.push(node),
            "use" => top.use_nodes.push(node),
            "action" => top.action_nodes.push(node),
            "on" => top.on_nodes.push(node),
            _ => return Err(unknown_node(node)),
        }
    }

    Ok(top)
}

pub fn parse_config_doc(doc: &KdlDocument) -> Result<ConfigDoc, LocatedError> {
    let top = collect_top_level_nodes(doc)?;

    let mut layers = Vec::with_capacity(top.layer_nodes.len());
    let mut layer_ids = HashMap::<Arc<String>, LayerId>::new();
    for node in top.layer_nodes {
        let layer = parse_layer(node, &top.component_ids)?;
        insert_unique(
            &mut layer_ids,
            layer.name.clone(),
            LayerId(layers.len()),
            "layer",
            node,
        )?;
        layers.push(layer);
    }

    let while_layers = top
        .while_nodes
        .into_iter()
        .map(|node| parse_while(node, &top.component_ids))
        .collect::<Result<Vec<_>, _>>()?;

    let mut uses = Vec::with_capacity(top.use_nodes.len());
    for node in top.use_nodes {
        let name: String = parse_scalar_node(node, "use")?;
        let Some(id) = top.component_ids.get(&name) else {
            return Err(undefined_uses(node, &name));
        };
        uses.push(*id);
    }

    let actions = top
        .action_nodes
        .into_iter()
        .map(|node| parse_action(node, &layer_ids))
        .collect::<Result<Vec<_>, _>>()?;

    let on_events = top
        .on_nodes
        .into_iter()
        .map(|node| parse_on(node, &layer_ids))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(ConfigDoc {
        base: LayerProps {
            uses,
            input: top.input,
            theme: top.theme,
            resolution: top.resolution,
            clear_remaps: false,
        },
        cursor_theme: top.cursor_theme,
        xwayland_satellite: top.xwayland_satellite,
        debug: top.debug.unwrap_or(false),
        tearing: top.tearing.unwrap_or(false),
        remaps: top.remaps,
        layers,
        while_layers,
        actions,
        on_events,
        components: top.components,
    })
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;
    use crate::de::parse_config;
    use crate::types::ConfigError;

    #[test]
    fn single_layer_with_resolution_types_and_flags() {
        let src = r#"
xwayland-satellite "/nix/store/qca7r00kckvdjyklfiabs4wi7k5gqa99-xwayland-satellite-0.8.3/bin/xwayland-satellite"

debug

tearing

layer "thin" group="mode" {
    resolution h=(h%)28 w=(w%)100
}
"#;

        let doc: ConfigDoc = parse_config(src, "config.kdl".into()).unwrap();
        assert_matches!(
            doc.xwayland_satellite.as_ref(),
            Some(path) if path == &PathBuf::from("/nix/store/qca7r00kckvdjyklfiabs4wi7k5gqa99-xwayland-satellite-0.8.3/bin/xwayland-satellite")
        );
        assert!(doc.debug);
        assert!(doc.tearing);
        let nf = |v: f64| NonNaNFinite::try_from(v).unwrap();
        assert_matches!(
            doc.layers.as_slice(),
            [Layer {
                name,
                group: Some(group),
                props: LayerProps {
                    resolution: Some(Resolution {
                        w: Some(Scalar::WPercent(w)),
                        h: Some(Scalar::HPercent(h)),
                    }),
                    ..
                },
            }] if **name == "thin" && **group == "mode" && *w == nf(100.0) && *h == nf(28.0)
        );
    }

    #[test]
    fn multiple_layers_uses_clear_remaps_and_nested_input() {
        let src = r#"
layer "base" {
    input {
        layout "us"
        sensitivity 1
    }
}

image "pie-hud" {
    path "/tmp/a.png"
    dst anchor="bottom-left" x=0 y=0 w=100 h=200
}
image "background" {
    path "/tmp/a.png"
    dst anchor="bottom-left" x=0 y=0 w=100 h=200
}

layer "one-use" {
    use "pie-hud"
    clear-remaps
}

layer "two-uses" group="mode" {
    use "pie-hud"
    use "background"
    resolution w=(px)1920 h=1080
    input {
        sensitivity 0.08
    }
}
"#;

        let doc: ConfigDoc = parse_config(src, "config.kdl".into()).unwrap();
        assert_matches!(
            doc.layers.as_slice(),
            [
                Layer {
                    name: n0,
                    group: None,
                    props: LayerProps {
                        input: Some(PartialInput { layout: Some(layout), .. }),
                        clear_remaps: false,
                        ..
                    },
                },
                Layer {
                    name: n1,
                    group: None,
                    props: LayerProps {
                        uses: u1,
                        clear_remaps: true,
                        ..
                    },
                },
                Layer {
                    name: n2,
                    group: Some(g2),
                    props: LayerProps {
                        uses: u2,
                        input: Some(_),
                        resolution: Some(Resolution {
                            w: Some(Scalar::Px(1920)),
                            h: Some(Scalar::Px(1080)),
                        }),
                        clear_remaps: false,
                        ..
                    },
                },
            ] if **n0 == "base"
                && **layout == XkbLayout { layout: "us".to_string(), options: None }
                && **n1 == "one-use"
                && **n2 == "two-uses"
                && **g2 == "mode"
                && u1.as_slice() == [ComponentId(0)]
                && u2.as_slice() == [ComponentId(0), ComponentId(1)]
        );
    }

    #[test]
    fn defaults_partial_input_false_flag_and_single_remap() {
        let empty: ConfigDoc = parse_config("", "empty.kdl".into()).unwrap();
        assert_matches!(
            &empty,
            ConfigDoc {
                base: LayerProps {
                    input: None,
                    theme: None,
                    resolution: None,
                    uses,
                    clear_remaps: false,
                },
                cursor_theme: None,
                xwayland_satellite: None,
                debug: false,
                tearing: false,
                remaps,
                layers,
                while_layers,
                actions,
                on_events,
                components
            } if remaps.is_empty()
                && layers.is_empty()
                && while_layers.is_empty()
                && actions.is_empty()
                && on_events.is_empty()
                && uses.is_empty()
                && components.is_empty()
        );

        let src = r#"
debug #false
input {
    layout options="caps:none"
    repeat-rate 60
}
remap "MB5" "F3"
"#;

        let doc: ConfigDoc = parse_config(src, "partial.kdl".into()).unwrap();
        assert!(!doc.debug);
        assert_matches!(
            &doc.base.input,
            Some(PartialInput {
                layout: Some(layout),
                repeat_rate: Some(60),
                repeat_delay: None,
                sensitivity: None,
            }) if **layout == XkbLayout { layout: "default".into(), options: Some("caps:none".to_string()) }
        );
        assert_matches!(
            doc.remaps.as_slice(),
            [Remap { original, remapped }]
                if *original == crate::binding::parse_binding("MB5").unwrap().inner.key
                    && *remapped == crate::binding::parse_binding("F3").unwrap().inner.key
        );
    }

    #[test]
    fn theme_mirror_and_image() {
        let src = r##"
theme background="#11223344"

mirror "eye" depth=2 {
    src x=1 y=2 w=3 h=4
    dst anchor="top-right" x=-10 y=5
}

image "overlay" {
    path "/tmp/a.png"
    dst anchor="bottom-left" x=0 y=0 w=100 h=200
}
"##;

        let doc: ConfigDoc = parse_config(src, "media.kdl".into()).unwrap();

        assert_matches!(
            &doc.base.theme,
            Some(PartialTheme {
                background: Some(HexColor {
                    r: 0x11,
                    g: 0x22,
                    b: 0x33,
                    a: 0x44
                }),
            })
        );

        assert_matches!(
            doc.components.as_slice(),
            [
                Component::Mirror(Mirror {
                    name: m_name,
                    depth: 2,
                    src: Rect { anchor: None, x: Scalar::Px(1), y: Scalar::Px(2), w: Scalar::Px(3), h: Scalar::Px(4) },
                    dst: Rect {
                        anchor: Some(AnchorPosition::TopRight),
                        x: Scalar::Px(-10),
                        y: Scalar::Px(5),
                        w: None,
                        h: None,
                    },
                    colour_keys,
                }),
                Component::Image(Image {
                    name: i_name,
                    depth: 0,
                    path,
                    dst: Rect {
                        anchor: Some(AnchorPosition::BottomLeft),
                        x: Scalar::Px(0),
                        y: Scalar::Px(0),
                        w: Some(Scalar::Px(100)),
                        h: Some(Scalar::Px(200)),
                    },
                }),
            ] if **m_name == "eye"
                && colour_keys.is_empty()
                && **i_name == "overlay"
                && path == &PathBuf::from("/tmp/a.png")
        );
    }

    #[test]
    fn window_rule_and_placement() {
        let anchors: Vec<_> = [
            "top-left",
            "top",
            "top-right",
            "left",
            "right",
            "bottom-left",
            "bottom-right",
        ]
        .into_iter()
        .map(str::parse::<AnchorPosition>)
        .collect::<Result<_, _>>()
        .unwrap();
        assert_matches!(
            anchors.as_slice(),
            [
                AnchorPosition::TopLeft,
                AnchorPosition::Top,
                AnchorPosition::TopRight,
                AnchorPosition::Left,
                AnchorPosition::Right,
                AnchorPosition::BottomLeft,
                AnchorPosition::BottomRight,
            ]
        );

        let rule_doc: KdlDocument = r#"
window-rule "ninb" depth=10 {
    match title="^Ninjabrain" app-id="java$"
    place anchor="bottom-right" x=-10 y=-20
    opacity 0.9
}
"#
        .parse()
        .unwrap();
        let rule = parse_window_rule(&rule_doc.nodes()[0]).unwrap();
        assert_matches!(
            &rule,
            WindowRule {
                name,
                r#match: WindowMatch { title, app_id },
                place: Position {
                    anchor: AnchorPosition::BottomRight,
                    x: -10,
                    y: -20,
                },
                opacity: 0.9,
                depth: 10
            } if **name == *"ninb"
                && title.is_match("Ninjabrain Bot")
                && app_id.is_match("foojava")
        );
    }

    #[test]
    fn action_with_layer_statements() {
        let src = r#"
action "a" { }
action "b" while="cursor-grabbed" unless-held="F3" { toggle-layer "thin" }
action "c" when-held="F3" passthrough=#true {
    enable-layer "ninb" duration=10
    disable-layer "wide"
    enable-layer "thin"
}

layer "thin" { }
layer "ninb" { }
layer "wide" { }
"#;

        let doc: ConfigDoc = parse_config(src, "actions.kdl".into()).unwrap();

        assert_matches!(
            doc.actions.as_slice(),
            [
                Action {
                    source: s0,
                    r#while: None,
                    unless_held: None,
                    when_held: None,
                    passthrough: None,
                    ..
                },
                Action {
                    source: s1,
                    r#while: Some(State::CURSOR_GRABBED),
                    unless_held: Some(uh1),
                    when_held: None,
                    passthrough: None,
                    ..
                },
                Action {
                    source: s2,
                    r#while: None,
                    unless_held: None,
                    when_held: Some(wh2),
                    passthrough: Some(true),
                    ..
                },
            ] if *s0 == crate::binding::parse_binding("a").unwrap()
                && *s1 == crate::binding::parse_binding("b").unwrap()
                && *uh1 == crate::binding::parse_binding("F3").unwrap().inner.key
                && *s2 == crate::binding::parse_binding("c").unwrap()
                && *wh2 == crate::binding::parse_binding("F3").unwrap().inner.key
        );

        assert_matches!(doc.actions[0].statements.as_slice(), []);
        assert_matches!(
            doc.actions[1].statements.as_slice(),
            [ActionStatement::ToggleLayer { layer: LayerId(0) }]
        );
        assert_matches!(
            doc.actions[2].statements.as_slice(),
            [
                ActionStatement::EnableLayer { layer: LayerId(1), duration: Some(d) },
                ActionStatement::DisableLayer { layer: LayerId(2) },
                ActionStatement::EnableLayer { layer: LayerId(0), duration: None },
            ] if *d == Duration::from_secs(10)
        );
    }

    #[test]
    fn rejects_invalid_configs_with_located_error() {
        let cases = [
            "bogus",
            r#"layer "thin" bogus=1"#,
            r#"layer "thin" group="a" group="b""#,
            r#"remap "a" "b" "c""#,
            r#"remap "a" "b" { child }"#,
            "debug\ndebug",
            "layer {}",
            r#"mirror "m" {}"#,
            r#"layer "thin" { resolution h=(bad)10 }"#,
            r#"layer "thin" { resolution w=(w%)-1.5 }"#,
            r#"layer "thin" { resolution h=(h%)-10 }"#,
            r#"layer "thin" { resolution w=(w%)#nan }"#,
            r#"layer "thin" { resolution h=(h%)#inf }"#,
            r#"layer "thin" { resolution w=10.5 }"#,
            r#"layer "thin" { resolution w=(px)10.5 }"#,
            "image \"bad\" {\n    path \"/tmp/a.png\"\n    dst x=1.5 y=0\n}",
            "image \"bad\" {\n    path \"/tmp/a.png\"\n    dst x=(w%)#-inf y=0\n}",
            r#"action "a" while="hi" { }"#,
            r#"remap "*-a" "b""#,
            r#"remap "a" "*-b""#,
            r#"remap "Ctrl-a" "b""#,
            r#"remap "a" "Shift-F3""#,
            r#"remap "not_a_real_key_xyz" "b""#,
            r#"action "a" when-held="Ctrl-F3" { }"#,
            r#"action "a" unless-held="Shift-F3" { }"#,
            "layer \"thin\" {}\naction \"a\" { toggle-layer \"thin\" duration=5 }",
            "layer \"thin\" {}\naction \"a\" { disable-layer \"thin\" duration=5 }",
            "layer \"thin\" {}\naction \"a\" { activate-layer \"thin\" }",
            r#"while "hi" { }"#,
            r"while { }",
            "layer \"thin\" {}\nlayer \"thin\" {}",
            "image \"dup\" {\n    path \"/tmp/a.png\"\n    dst x=0 y=0\n}\nmirror \"dup\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n}",
            "on {}",
            r#"on "bogus" {}"#,
            r#"on "startup" "cursor-grabbed" {}"#,
            r#"on "enter" {}"#,
            r#"on "leave" {}"#,
            r#"on "enter" "bogus" {}"#,
            r#"on "leave" "cursor-grabbed" "extra" {}"#,
            r#"on "startup" { bogus }"#,
            r#"on "startup" { enable-layer "missing" }"#,
            r#"on "startup" { spawn }"#,
            r#"on "startup" { spawn key="ninb" }"#,
            r#"on "startup" { spawn 123 }"#,
            r#"on "startup" { spawn "java" 123 }"#,
            r#"on "startup" { spawn "java" key=123 }"#,
            r#"on "startup" { spawn "java" bogus="x" }"#,
            r#"on "startup" { spawn "java" key="a" key="b" }"#,
            r#"on "startup" { spawn "java" { child } }"#,
            r"resolution w=1920 h=16385",
            r"resolution w=16385 h=1080",
            r#"text "bad" { span "hi" }"#,
            "text \"bad\" {\n    place x=0 y=0\n    place x=1 y=1\n}",
            r#"text "bad" { place x=0 y=0 w=10 }"#,
            r#"text "bad" { span "hi" color="nope"; place x=0 y=0 }"#,
            r#"text "bad" { span bold=#true; place x=0 y=0 }"#,
            r#"text "bad" { bogus; place x=0 y=0 }"#,
            r#"theme cursor-icon="default""#,
            r"theme cursor-size=24",
            r#"cursor-theme name="""#,
            r#"cursor-theme name="   ""#,
            "cursor-theme size=0",
            "cursor-theme size=1000",
            r#"cursor-theme "Adwaita""#,
            r#"cursor-theme { default "" }"#,
            r#"cursor-theme { default "   " }"#,
            "cursor-theme { default }",
            r#"cursor-theme { default "a" "b" }"#,
            r#"cursor-theme { default "a"; default "b" }"#,
            r#"cursor-theme { * "a"; * "b" }"#,
            r#"cursor-theme { "" "crosshair" }"#,
            "cursor-theme name=\"Adwaita\"\ncursor-theme name=\"Breeze\"",
            r#"layer "thin" { cursor-theme name="Adwaita" size=24 }"#,
            r#"while "cursor-free" { cursor-theme name="Adwaita" }"#,
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"nope\"\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" \"nope\"\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" \"#FFC0CB\" \"#000000\"\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" tolerance=-1\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" tolerance=256\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" tolerance=\"100\"\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" tolerance=100 tolerance=200\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" bogus=255\n}",
            "mirror \"m\" {\n    src x=0 y=0 w=1 h=1\n    dst x=0 y=0\n    key \"#C11800\" { child }\n}",
        ];

        for src in cases {
            assert_matches!(
                parse_config(src, "err.kdl".into()),
                Err(ConfigError::LocError(_)),
                "expected error for input:\n{src}"
            );
        }
    }

    #[test]
    fn layer_ids_track() {
        let config = parse_config(
            r#"
layer "thin" { }
layer "ninb" { }
layer "wide" { }

action "a" { toggle-layer "thin" }
action "b" { enable-layer "ninb" }
action "c" { disable-layer "wide"; toggle-layer "thin"; }
"#,
            "err.kdl".into(),
        )
        .unwrap();

        let id = |name: &str| {
            LayerId(
                config
                    .layers
                    .iter()
                    .enumerate()
                    .find_map(|(id, x)| (*x.name == name).then_some(id))
                    .unwrap(),
            )
        };

        assert_matches!(
            config.actions.as_slice(),
            [a, b, c]
                if a.statements == vec![ActionStatement::ToggleLayer { layer: id("thin") }]
                    && b.statements == vec![ActionStatement::EnableLayer { layer: id("ninb"), duration: None }]
                    && c.statements == vec![
                        ActionStatement::DisableLayer { layer: id("wide") },
                        ActionStatement::ToggleLayer { layer: id("thin") },
                    ]
        );
    }

    #[test]
    fn while_layers() {
        let doc = parse_config(
            r#"
image "hud" {
    path "/tmp/hud.png"
    dst x=0 y=0
}

while "cursor-grabbed" {
    use "hud"
    resolution w=384 h=16384
}

while "cursor-free" {
    input { layout "us" }
    clear-remaps
}
"#,
            "while.kdl".into(),
        )
        .unwrap();

        assert_matches!(
            doc.while_layers.as_slice(),
            [
                (
                    State::CURSOR_GRABBED,
                    LayerProps {
                        uses,
                        resolution: Some(Resolution {
                            w: Some(Scalar::Px(384)),
                            h: Some(Scalar::Px(16384)),
                        }),
                        clear_remaps: false,
                        ..
                    },
                ),
                (
                    State::CURSOR_FREE,
                    LayerProps {
                        input: Some(PartialInput { layout: Some(layout), .. }),
                        clear_remaps: true,
                        ..
                    },
                ),
            ] if uses.as_slice() == [ComponentId(0)]
                && **layout == XkbLayout { layout: "us".to_string(), options: None }
        );
    }

    #[test]
    fn on_events_with_layer_statements() {
        let src = r#"
layer "thin" {}
layer "ninb" {}
layer "chat-mode" {}

on "startup" {
    enable-layer "thin" duration=5
}

on "enter" "cursor-grabbed" {
    disable-layer "chat-mode"
}

on "leave" "world" {
    enable-layer "ninb"
}
"#;

        let doc: ConfigDoc = parse_config(src, "on.kdl".into()).unwrap();

        assert_matches!(
            doc.on_events.as_slice(),
            [
                OnEvent {
                    event: Event::Startup,
                    statements: s0,
                },
                OnEvent {
                    event: Event::Enter(State::CURSOR_GRABBED),
                    statements: s1,
                },
                OnEvent {
                    event: Event::Leave(State::WORLD),
                    statements: s2,
                },
            ] if s0.as_slice() == [ActionStatement::EnableLayer { layer: LayerId(0), duration: Some(Duration::from_secs(5)) }]
                && s1.as_slice() == [ActionStatement::DisableLayer { layer: LayerId(2) }]
                && s2.as_slice() == [ActionStatement::EnableLayer { layer: LayerId(1), duration: None }]
        );
    }

    #[test]
    fn float_relative_units() {
        let src = r#"
mirror "eye" {
    src x=(w%)-2.5 y=(h%)12.25 w=(w%)33.33 h=(h%)50.5
    dst anchor="center" x=(w%)1.5 y=(h%)-0.75 w=(w%)42.5 h=(h%)55.25
}

image "overlay" {
    path "/tmp/a.png"
    dst x=(w%)-1.25 y=(h%)0.5 w=(w%)100 h=(h%)28.5
}

layer "thin" {
    resolution w=(h%)28.5 h=(h%)99.5
}
"#;

        let doc: ConfigDoc = parse_config(src, "floats.kdl".into()).unwrap();

        let nf = |v: f64| NonNaNFinite::try_from(v).unwrap();

        assert_matches!(
            doc.components.as_slice(),
            [
                Component::Mirror(Mirror {
                    src: Rect {
                        anchor: None,
                        x: Scalar::WPercent(sx),
                        y: Scalar::HPercent(sy),
                        w: Scalar::WPercent(sw),
                        h: Scalar::HPercent(sh),
                    },
                    dst: Rect {
                        anchor: Some(AnchorPosition::Center),
                        x: Scalar::WPercent(dx),
                        y: Scalar::HPercent(dy),
                        w: Some(Scalar::WPercent(dw)),
                        h: Some(Scalar::HPercent(dh)),
                    },
                    ..
                }),
                Component::Image(Image {
                    dst: Rect {
                        anchor: None,
                        x: Scalar::WPercent(ix),
                        y: Scalar::HPercent(image_y),
                        w: Some(Scalar::WPercent(iw)),
                        h: Some(Scalar::HPercent(ih)),
                    },
                    ..
                }),
            ] if *sx == nf(-2.5)
                && *sy == nf(12.25)
                && *sw == nf(33.33)
                && *sh == nf(50.5)
                && *dx == nf(1.5)
                && *dy == nf(-0.75)
                && *dw == nf(42.5)
                && *dh == nf(55.25)
                && *ix == nf(-1.25)
                && *image_y == nf(0.5)
                && *iw == nf(100.0)
                && *ih == nf(28.5)
        );

        assert_matches!(
            doc.layers.as_slice(),
            [Layer {
                props: LayerProps {
                    resolution: Some(Resolution {
                        w: Some(Scalar::HPercent(rw)),
                        h: Some(Scalar::HPercent(rh)),
                    }),
                    ..
                },
                ..
            }] if *rw == nf(28.5) && *rh == nf(99.5)
        );
    }

    #[test]
    fn cursor_theme_overrides() {
        let src = r#"
cursor-theme name="Adwaita" size=24 {
    default "crosshair"
    * "left_ptr"
}
"#;
        let doc: ConfigDoc = parse_config(src, "cursor.kdl".into()).unwrap();
        assert_matches!(
            &doc.cursor_theme,
            Some(CursorConfig {
                name: Some(name),
                size: Some(size),
                wildcard: Some(wc),
                overrides,
            }) if name == "Adwaita"
                && size.get() == 24
                && wc == "left_ptr"
                && overrides.len() == 1
                && overrides.get("default") == Some(&"crosshair".to_string())
        );

        let props_only_src = r#"cursor-theme name="Adwaita" size=32"#;
        let doc: ConfigDoc = parse_config(props_only_src, "cursor-props.kdl".into()).unwrap();
        assert_matches!(
            &doc.cursor_theme,
            Some(CursorConfig {
                name: Some(name),
                size: Some(size),
                wildcard: None,
                overrides,
            }) if name == "Adwaita" && size.get() == 32 && overrides.is_empty()
        );
    }

    #[test]
    fn spawn_statements() {
        let src = r#"
on "startup" {
    spawn "ninjabrain-bot"
    spawn "java" "-jar" "ninb.jar" key="ninb"
}

action "a" {
    spawn key="echo" "echo" "hello" "world"
}
"#;

        let doc: ConfigDoc = parse_config(src, "spawn.kdl".into()).unwrap();

        assert_matches!(
            doc.on_events.as_slice(),
            [OnEvent {
                event: Event::Startup,
                statements,
            }] if statements.as_slice() == [
                ActionStatement::Spawn {
                    once_key: None,
                    command: "ninjabrain-bot".to_string(),
                    arguments: vec![],
                },
                ActionStatement::Spawn {
                    once_key: Some(Arc::new("ninb".to_string())),
                    command: "java".to_string(),
                    arguments: vec!["-jar".to_string(), "ninb.jar".to_string()],
                },
            ]
        );

        assert_matches!(
            doc.actions.as_slice(),
            [Action { statements, .. }] if statements.as_slice() == [
                ActionStatement::Spawn {
                    once_key: Some(Arc::new("echo".to_string())),
                    command: "echo".to_string(),
                    arguments: vec!["hello".to_string(), "world".to_string()],
                },
            ]
        );
    }

    #[test]
    fn text_component() {
        let src = r##"
text "some-text" depth=1 {
    span "Title: " bold=#true
    span "42%" color="#ff8800"
    span " (italic text)" italic=#true

    place anchor="bottom-right" x=-10 y=(h%)-10
}

use "some-text"
"##;

        let doc: ConfigDoc = parse_config(src, "text.kdl".into()).unwrap();
        let nf = |v: f64| NonNaNFinite::try_from(v).unwrap();

        assert_matches!(
            doc.components.as_slice(),
            [Component::Text(Text {
                name,
                depth: 1,
                place: Position {
                    anchor: AnchorPosition::BottomRight,
                    x: Scalar::Px(-10),
                    y: Scalar::HPercent(y),
                },
                spans,
            })] if **name == "some-text"
                && *y == nf(-10.0)
                && spans.as_slice() == [
                    TextSpan {
                        text: "Title: ".to_string(),
                        bold: true,
                        italic: false,
                        colour: HexColor {
                            r: 0xFF,
                            g: 0xFF,
                            b: 0xFF,
                            a: 0xFF,
                        },
                    },
                    TextSpan {
                        text: "42%".to_string(),
                        bold: false,
                        italic: false,
                        colour: HexColor {
                            r: 0xFF,
                            g: 0x88,
                            b: 0x00,
                            a: 0xFF,
                        },
                    },
                    TextSpan {
                        text: " (italic text)".to_string(),
                        bold: false,
                        italic: true,
                        colour: HexColor {
                            r: 0xFF,
                            g: 0xFF,
                            b: 0xFF,
                            a: 0xFF,
                        },
                    },
                ]
        );
        assert_matches!(doc.base.uses.as_slice(), [ComponentId(0)]);
    }

    #[test]
    fn mirror_colour_keys() {
        let hex = |s: &str| HexColor::from_str(s).unwrap();

        let src = r##"
mirror "pie-chart" depth=2 {
    src anchor="bottom-right" x=0 y=-180 w=320 h=170
    dst anchor="right" x=-20 y=0 w=(px)320 h=(px)170

    key "#C11800"
    key "#C11801" "#FFC0CB"
    key "#C11802" "#FFC0CB" tolerance=100
}
"##;

        let doc: ConfigDoc = parse_config(src, "keys.kdl".into()).unwrap();
        assert_matches!(
            doc.components.as_slice(),
            [Component::Mirror(Mirror { name, colour_keys, .. })]
                if **name == "pie-chart"
                    && matches!(
                        colour_keys.iter().collect::<Vec<_>>().as_slice(),
                        [
                            (k0, (None, None)),
                            (k1, (Some(o1), None)),
                            (k2, (Some(o2), Some(t2))),
                        ] if **k0 == hex("#C11800")
                            && **k1 == hex("#C11801") && *o1 == hex("#FFC0CB")
                            && **k2 == hex("#C11802") && *o2 == hex("#FFC0CB") && *t2 == 100
                    )
        );

        let all_forms_src = r##"
mirror "forms" {
    src x=0 y=0 w=10 h=10
    dst x=0 y=0

    key "#C11800"
    key "#00FF00" "#FFC0CB"
    key "#0000FF" "#11223344" tolerance=100
    key "#FFFFFF" tolerance=0
    key "#000000" tolerance=255
}
"##;

        let doc: ConfigDoc = parse_config(all_forms_src, "forms.kdl".into()).unwrap();
        assert_matches!(
            doc.components.as_slice(),
            [Component::Mirror(Mirror { colour_keys, .. })]
                if matches!(
                    colour_keys.iter().collect::<Vec<_>>().as_slice(),
                    [
                        (k0, (None, None)),
                        (k1, (Some(o1), None)),
                        (k2, (Some(o2), Some(t2))),
                        (k3, (None, Some(t3))),
                        (k4, (None, Some(t4))),
                    ] if **k0 == hex("#C11800")
                        && **k1 == hex("#00FF00") && *o1 == hex("#FFC0CB")
                        && **k2 == hex("#0000FF") && *o2 == hex("#11223344") && *t2 == 100
                        && **k3 == hex("#FFFFFF") && *t3 == 0
                        && **k4 == hex("#000000") && *t4 == 255
                )
        );
    }
}
