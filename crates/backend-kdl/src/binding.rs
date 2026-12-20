use bitflags::bitflags;
use kdl::KdlValue;
use xkbcommon::xkb::{self, Keysym};

use crate::de::FromKdlValue;

bitflags! {
    /// Modifiers ordered by specificity (number of set bits).
    #[derive(PartialEq, Eq, Hash, Debug, Clone, Copy)]
    pub struct Modifiers: u32 {
        const CTRL = 1 << 0;
        const ALT = 1 << 1;
        const SHIFT = 1 << 2;
        const LOGO = 1 << 3;
        const ALTGR = 1 << 4;
    }
}

impl Modifiers {
    const fn key(self) -> (u32, <Self as bitflags::Flags>::Bits) {
        let b = self.0.bits();
        (b.count_ones(), b)
    }
}

impl Ord for Modifiers {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for Modifiers {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Target key or mouse button parsed from a binding string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyTarget {
    Mouse(u32),
    Keysym(Keysym),
}

/// A parsed key or mouse binding without a wildcard prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlainBindingSpec {
    pub modifiers: Modifiers,
    pub key: KeyTarget,
}

/// A parsed key or mouse binding that may carry a leading `*-` wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WildCardBindingSpec {
    pub wildcard: bool,
    pub inner: PlainBindingSpec,
}

#[derive(Debug, Eq, PartialEq)]
enum KeySpec<'a> {
    Mouse(u32),
    Named(&'a str),
}

fn parse_modifier(s: &str) -> Option<Modifiers> {
    const MODIFIERS: &[(&str, Modifiers)] = &[
        ("ctrl", Modifiers::CTRL),
        ("control", Modifiers::CTRL),
        ("altgr", Modifiers::ALTGR),
        ("mod5", Modifiers::ALTGR),
        ("level3", Modifiers::ALTGR),
        ("alt", Modifiers::ALT),
        ("shift", Modifiers::SHIFT),
        ("super", Modifiers::LOGO),
        ("logo", Modifiers::LOGO),
        ("mod4", Modifiers::LOGO),
    ];

    MODIFIERS
        .iter()
        .find(|(name, _)| s.eq_ignore_ascii_case(name))
        .map(|(_, modifier)| *modifier)
}

fn parse_mouse_button(s: &str) -> Option<u32> {
    const BUTTONS: &[(&str, u32)] = &[
        ("lmb", input_event_codes::BTN_LEFT!()),
        ("m1", input_event_codes::BTN_LEFT!()),
        ("mouse1", input_event_codes::BTN_LEFT!()),
        ("leftmouse", input_event_codes::BTN_LEFT!()),
        ("mmb", input_event_codes::BTN_MIDDLE!()),
        ("m3", input_event_codes::BTN_MIDDLE!()),
        ("mouse3", input_event_codes::BTN_MIDDLE!()),
        ("middlemouse", input_event_codes::BTN_MIDDLE!()),
        ("rmb", input_event_codes::BTN_RIGHT!()),
        ("m2", input_event_codes::BTN_RIGHT!()),
        ("mouse2", input_event_codes::BTN_RIGHT!()),
        ("rightmouse", input_event_codes::BTN_RIGHT!()),
        ("mb4", input_event_codes::BTN_SIDE!()),
        ("m4", input_event_codes::BTN_SIDE!()),
        ("mouse4", input_event_codes::BTN_SIDE!()),
        ("mb5", input_event_codes::BTN_EXTRA!()),
        ("m5", input_event_codes::BTN_EXTRA!()),
        ("mouse5", input_event_codes::BTN_EXTRA!()),
    ];

    BUTTONS
        .iter()
        .find(|(name, _)| s.eq_ignore_ascii_case(name))
        .map(|(_, code)| *code)
}

fn binding_spec(input: &str) -> Result<(&str, (bool, Modifiers, KeySpec<'_>)), &'static str> {
    let (wildcard, mut rest) = input
        .strip_prefix("*-")
        .map_or((false, input), |rest| (true, rest));

    let mut modifiers = Modifiers::empty();
    while let Some((prefix, after)) = rest.split_once('-') {
        let Some(m) = parse_modifier(prefix) else {
            break;
        };
        modifiers |= m;
        rest = after;
    }

    if rest.is_empty() {
        return Err("missing key");
    }

    let key = parse_mouse_button(rest).map_or(KeySpec::Named(rest), KeySpec::Mouse);
    Ok(("", (wildcard, modifiers, key)))
}

/// Parse a binding string into a [`WildCardBindingSpec`], validating its key name against XKB keysyms.
pub fn parse_binding(s: &str) -> Result<WildCardBindingSpec, String> {
    let (_, (wildcard, modifiers, key)) =
        binding_spec(s).map_err(|_| format!("unknown binding {s:?}"))?;

    let key = match key {
        KeySpec::Mouse(button) => KeyTarget::Mouse(button),
        KeySpec::Named(name) => {
            if name.contains('\0') {
                return Err(format!("unknown key {name:?}"));
            }
            let keysym =
                xkb::keysym_from_name(&name.replace('-', "_"), xkb::KEYSYM_CASE_INSENSITIVE);
            if keysym.raw() == xkb::keysyms::KEY_NoSymbol {
                return Err(format!("unknown key {name:?}"));
            }
            KeyTarget::Keysym(keysym)
        }
    };

    Ok(WildCardBindingSpec {
        wildcard,
        inner: PlainBindingSpec { modifiers, key },
    })
}

impl FromKdlValue for WildCardBindingSpec {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        let s = String::from_kdl_value(value)?;
        parse_binding(&s)
    }
}

impl FromKdlValue for PlainBindingSpec {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        let spec = WildCardBindingSpec::from_kdl_value(value)?;
        if spec.wildcard {
            return Err("unexpected wildcard `*` in binding".to_string());
        }
        Ok(spec.inner)
    }
}

impl FromKdlValue for KeyTarget {
    fn from_kdl_value(value: &KdlValue) -> Result<Self, String> {
        let spec = PlainBindingSpec::from_kdl_value(value)?;
        if !spec.modifiers.is_empty() {
            return Err("unexpected modifiers in key name".to_string());
        }
        Ok(spec.key)
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn keyboard_binding_parse() {
        assert_matches!(
            binding_spec("Shift-r"),
            Ok(("", (false, Modifiers::SHIFT, KeySpec::Named("r"))))
        );

        assert_matches!(binding_spec("Ctrl-Shift-r"), Ok(("", (false, mods, KeySpec::Named("r")))) if mods == Modifiers::SHIFT | Modifiers::CTRL);
        assert_matches!(binding_spec("supeR-shiFt-r"), Ok(("", (false, mods, KeySpec::Named("r")))) if mods == Modifiers::LOGO | Modifiers::SHIFT);

        assert_matches!(binding_spec(""), Err(..));
        assert_matches!(binding_spec("Alt-Shift-"), Err(..));

        // this is ok by the parser because it will be validated later by xkbcommon
        assert_matches!(binding_spec("-t"), Ok(..));
        assert_matches!(parse_binding("-t"), Err(..));
    }

    #[test]
    fn binding_wildcard_parse() {
        assert_matches!(
            binding_spec("*-Shift-r"),
            Ok(("", (true, Modifiers::SHIFT, KeySpec::Named("r"))))
        );
        assert_matches!(
            binding_spec("*-r"),
            Ok(("", (true, mods, KeySpec::Named("r")))) if mods == Modifiers::empty()
        );
        assert_matches!(
            binding_spec("*-lmb"),
            Ok(("", (true, mods, KeySpec::Mouse(input_event_codes::BTN_LEFT!())))) if mods == Modifiers::empty()
        );
        assert_matches!(
            binding_spec("*-Ctrl-Shift-mouse4"),
            Ok(("", (true, mods, KeySpec::Mouse(input_event_codes::BTN_SIDE!())))) if mods == Modifiers::CTRL | Modifiers::SHIFT
        );
        assert_matches!(binding_spec("*-"), Err(..));
    }

    #[test]
    fn mouse_binding_parse() {
        assert_matches!(
            binding_spec("mmb"),
            Ok(("", (false, mods, KeySpec::Mouse(input_event_codes::BTN_MIDDLE!())))) if mods == Modifiers::empty()
        );
        assert_matches!(
            binding_spec("shift-mmb"),
            Ok(("", (false, mods, KeySpec::Mouse(input_event_codes::BTN_MIDDLE!())))) if mods == Modifiers::SHIFT
        );
        assert_matches!(
            binding_spec("mouse1"),
            Ok(("", (.., KeySpec::Mouse(input_event_codes::BTN_LEFT!()))))
        );
        assert_matches!(
            binding_spec("m4"),
            Ok(("", (.., KeySpec::Mouse(input_event_codes::BTN_SIDE!()))))
        );
        assert_matches!(
            binding_spec("m5"),
            Ok(("", (.., KeySpec::Mouse(input_event_codes::BTN_EXTRA!()))))
        );
    }

    #[test]
    fn keyboard_modifiers_alternatives() {
        assert_eq!(binding_spec("ctrl-t"), binding_spec("control-t"));

        assert!(
            [binding_spec("mod5-t"), binding_spec("level3-t")]
                .into_iter()
                .all(|x| x == binding_spec("altgr-t"))
        );

        assert!(
            [binding_spec("mod4-t"), binding_spec("logo-t")]
                .into_iter()
                .all(|x| x == binding_spec("super-t"))
        );
    }

    #[test]
    fn mouse_binding_alternatives() {
        assert!(
            [
                binding_spec("m3"),
                binding_spec("mouse3"),
                binding_spec("middlemouse"),
            ]
            .into_iter()
            .all(|x| x == binding_spec("mmb"))
        );

        assert!(
            [
                binding_spec("m1"),
                binding_spec("mouse1"),
                binding_spec("leftmouse"),
            ]
            .into_iter()
            .all(|x| x == binding_spec("lmb"))
        );

        assert!(
            [
                binding_spec("m2"),
                binding_spec("mouse2"),
                binding_spec("rightmouse"),
            ]
            .into_iter()
            .all(|x| x == binding_spec("rmb"))
        );

        assert!(
            [binding_spec("m4"), binding_spec("mb4")]
                .into_iter()
                .all(|x| x == binding_spec("mouse4"))
        );

        assert!(
            [binding_spec("m5"), binding_spec("mb5")]
                .into_iter()
                .all(|x| x == binding_spec("mouse5"))
        );
    }

    #[test]
    fn kdl_value_rejects_wildcard_for_plain() {
        let wild = KdlValue::String("*-r".to_string());
        assert_matches!(WildCardBindingSpec::from_kdl_value(&wild), Ok(..));
        assert_matches!(PlainBindingSpec::from_kdl_value(&wild), Err(..));
        assert_matches!(KeyTarget::from_kdl_value(&wild), Err(..));

        let plain = KdlValue::String("Ctrl-r".to_string());
        assert_matches!(PlainBindingSpec::from_kdl_value(&plain), Ok(..));
        assert_matches!(KeyTarget::from_kdl_value(&plain), Err(..));

        let key = KdlValue::String("F3".to_string());
        assert_matches!(KeyTarget::from_kdl_value(&key), Ok(KeyTarget::Keysym(..)));

        let nul = KdlValue::String("F3\0bad".to_string());
        assert_matches!(WildCardBindingSpec::from_kdl_value(&nul), Err(..));
    }
}
