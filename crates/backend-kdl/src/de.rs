use std::collections::{HashSet, VecDeque};
use std::fmt::Display;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use hex_color::HexColor;
use kdl::{KdlDocument, KdlEntry, KdlNode, KdlValue};
use regex::Regex;
use typed_floats::NonNaNFinite;

use crate::schema::{ConfigDoc, parse_config_doc};
use crate::types::{ConfigError, LocatedError};

pub fn parse_config(src: &str, name: String) -> Result<ConfigDoc, ConfigError> {
    let doc: KdlDocument = src.parse().map_err(|source| ConfigError::KdlSyntax {
        path: name.clone(),
        source,
    })?;

    parse_config_doc(&doc).map_err(|err| err.with_source(name, src).into())
}

const fn value_kind(value: &KdlValue) -> &'static str {
    match value {
        KdlValue::String(_) => "string",
        KdlValue::Integer(_) => "integer",
        KdlValue::Float(_) => "float",
        KdlValue::Bool(_) => "bool",
        KdlValue::Null => "null",
    }
}

pub trait FromKdlValue: Sized {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String>;
}

pub fn from_kdl_str<T: FromStr>(value: &KdlValue) -> Result<T, String>
where
    T::Err: Display,
{
    match value {
        KdlValue::String(s) => s.parse::<T>().map_err(|err| err.to_string()),
        other => Err(format!("expected string, got {}", value_kind(other))),
    }
}

macro_rules! impl_from_kdl_str {
    ($($ty:ty),* $(,)?) => {
        $(
            impl FromKdlValue for $ty {
                fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
                    from_kdl_str(value)
                }
            }
        )*
    };
}

macro_rules! impl_from_kdl_int {
    ($($ty:ty),* $(,)?) => {
        $(
            impl FromKdlValue for $ty {
                fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
                    match value {
                        KdlValue::Integer(n) => Self::try_from(*n)
                            .map_err(|err| format!(concat!("invalid ", stringify!($ty), ": {}"), err)),
                        other => Err(format!("expected integer, got {}", value_kind(other))),
                    }
                }
            }
        )*
    };
}

impl FromKdlValue for String {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        match value {
            KdlValue::String(s) => Ok(s.clone()),
            other => Err(format!("expected string, got {}", value_kind(other))),
        }
    }
}

impl FromKdlValue for Arc<String> {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        String::from_kdl_value(value).map(Self::from)
    }
}

impl FromKdlValue for PathBuf {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        String::from_kdl_value(value).map(Self::from)
    }
}

impl FromKdlValue for bool {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        match value {
            KdlValue::Bool(b) => Ok(*b),
            other => Err(format!("expected bool, got {}", value_kind(other))),
        }
    }
}

impl_from_kdl_int!(u32, u64, i32, u8);
impl_from_kdl_str!(HexColor, Regex);

impl FromKdlValue for Duration {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        Ok(Self::from_secs(u64::from_kdl_value(value)?))
    }
}

impl FromKdlValue for f64 {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        match value {
            KdlValue::Float(f) => Ok(*f),
            KdlValue::Integer(n) => {
                #[expect(clippy::cast_precision_loss)]
                let f = *n as Self;
                Ok(f)
            }
            other => Err(format!("expected number, got {}", value_kind(other))),
        }
    }
}

impl FromKdlValue for f32 {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        match value {
            KdlValue::Float(f) => {
                #[expect(clippy::cast_possible_truncation)]
                let v = *f as Self;
                if f.is_finite() && !v.is_finite() {
                    return Err(format!("float out of range for f32: {f}"));
                }
                Ok(v)
            }
            KdlValue::Integer(n) => {
                #[expect(clippy::cast_precision_loss)]
                let v = *n as Self;
                if !v.is_finite() {
                    return Err(format!("integer out of range for f32: {n}"));
                }
                Ok(v)
            }
            other => Err(format!("expected number, got {}", value_kind(other))),
        }
    }
}

impl FromKdlValue for NonZeroU32 {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        match value {
            KdlValue::Integer(n) => {
                Self::try_from(u32::try_from(*n).map_err(|err| format!("invalid u32: {err}"))?)
                    .map_err(|err| format!("invalid non-zero integer: {err}"))
            }
            other => Err(format!(
                "expected non-zero integer, got {}",
                value_kind(other)
            )),
        }
    }
}

impl FromKdlValue for NonNaNFinite {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        let f = f64::from_kdl_value(value)?;
        Self::try_from(f).map_err(|err| format!("expected finite number: {err}"))
    }
}

impl FromKdlValue for NonNaNFinite<f32> {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        let f = f32::from_kdl_value(value)?;
        Self::try_from(f).map_err(|err| format!("expected finite number: {err}"))
    }
}

pub fn decode_value<T: FromKdlValue>(entry: &KdlEntry) -> Result<T, LocatedError> {
    T::from_kdl_value(entry.value()).map_err(|msg| LocatedError::new(msg, entry.span()))
}

pub struct NodeReader<'a> {
    node: &'a KdlNode,
    args: VecDeque<&'a KdlEntry>,
    props: Vec<(&'a str, &'a KdlEntry)>,
    children_taken: bool,
}

impl<'a> NodeReader<'a> {
    pub fn new(node: &'a KdlNode) -> Result<Self, LocatedError> {
        let mut args = VecDeque::new();
        let mut props: Vec<(&'a str, &'a KdlEntry)> = Vec::new();
        let mut seen_props = HashSet::new();

        for entry in node.entries() {
            if let Some(name) = entry.name() {
                let key = name.value();
                if !seen_props.insert(key) {
                    return Err(LocatedError::new(
                        format!("duplicate property `{key}` on `{}`", node.name().value()),
                        entry.span(),
                    ));
                }
                props.push((key, entry));
            } else {
                args.push_back(entry);
            }
        }

        Ok(Self {
            node,
            args,
            props,
            children_taken: false,
        })
    }

    pub fn arg_entry(&mut self, name: &str) -> Result<&'a KdlEntry, LocatedError> {
        self.args.pop_front().ok_or_else(|| {
            LocatedError::new(
                format!(
                    "missing argument `{name}` on `{}`",
                    self.node.name().value()
                ),
                self.node.name().span(),
            )
        })
    }

    pub fn arg<T: FromKdlValue>(&mut self, name: &str) -> Result<T, LocatedError> {
        let entry = self.arg_entry(name)?;
        decode_value(entry)
    }

    pub fn opt_arg<T: FromKdlValue>(&mut self) -> Result<Option<T>, LocatedError> {
        self.args.pop_front().map(decode_value).transpose()
    }

    pub fn opt_prop_entry(&mut self, name: &str) -> Option<&'a KdlEntry> {
        let idx = self.props.iter().position(|(k, _)| *k == name)?;
        Some(self.props.remove(idx).1)
    }

    pub fn prop_entry(&mut self, name: &str) -> Result<&'a KdlEntry, LocatedError> {
        self.opt_prop_entry(name).ok_or_else(|| {
            LocatedError::new(
                format!(
                    "missing property `{name}` on `{}`",
                    self.node.name().value()
                ),
                self.node.name().span(),
            )
        })
    }

    pub fn prop<T: FromKdlValue>(&mut self, name: &str) -> Result<T, LocatedError> {
        let entry = self.prop_entry(name)?;
        decode_value(entry)
    }

    pub fn opt_prop<T: FromKdlValue>(&mut self, name: &str) -> Result<Option<T>, LocatedError> {
        self.opt_prop_entry(name).map(decode_value).transpose()
    }

    pub fn children(&mut self) -> &'a [KdlNode] {
        self.children_taken = true;
        self.node.children().map_or(&[], KdlDocument::nodes)
    }

    pub fn finish(self) -> Result<(), LocatedError> {
        let node_name = self.node.name().value();
        if let Some(entry) = self.args.front() {
            return Err(LocatedError::new(
                format!("unexpected argument on `{node_name}`"),
                entry.span(),
            ));
        }
        if let Some((key, entry)) = self.props.first() {
            return Err(LocatedError::new(
                format!("unknown property `{key}` on `{node_name}`"),
                entry.span(),
            ));
        }
        if !self.children_taken
            && let Some(children) = self.node.children()
        {
            let span = children
                .nodes()
                .first()
                .map_or_else(|| self.node.span(), KdlNode::span);
            return Err(LocatedError::new(
                format!("unexpected children block on `{node_name}`"),
                span,
            ));
        }
        Ok(())
    }
}

pub fn parse_scalar_node<T: FromKdlValue>(
    node: &KdlNode,
    arg_name: &str,
) -> Result<T, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let val = r.arg(arg_name)?;
    r.finish()?;
    Ok(val)
}

pub fn parse_flag_node(node: &KdlNode) -> Result<bool, LocatedError> {
    let mut r = NodeReader::new(node)?;
    let val = r.opt_arg::<bool>()?.unwrap_or(true);
    r.finish()?;
    Ok(val)
}

pub fn set_once<T>(slot: &mut Option<T>, node: &KdlNode, value: T) -> Result<(), LocatedError> {
    if slot.is_some() {
        return Err(LocatedError::new(
            format!("duplicate `{}` node", node.name().value()),
            node.name().span(),
        ));
    }

    *slot = Some(value);
    Ok(())
}

#[must_use]
pub fn unknown_node(node: &KdlNode) -> LocatedError {
    LocatedError::new(
        format!("unknown node `{}`", node.name().value()),
        node.name().span(),
    )
}

#[must_use]
pub fn missing_child(parent: &KdlNode, name: &str) -> LocatedError {
    LocatedError::new(
        format!("missing child node `{name}` in `{}`", parent.name().value()),
        parent.name().span(),
    )
}

#[must_use]
pub fn undefined_uses(parent: &KdlNode, component_name: &str) -> LocatedError {
    LocatedError::new(
        format!(
            "`use` node referenced unknown component `{component_name}` in `{}`",
            parent.name().value()
        ),
        parent.name().span(),
    )
}

#[must_use]
pub fn undefined_layer(parent: &KdlNode, layer_name: &str) -> LocatedError {
    LocatedError::new(
        format!(
            "`{}` node referenced unknown layer `{layer_name}`",
            parent.name().value()
        ),
        parent.name().span(),
    )
}
