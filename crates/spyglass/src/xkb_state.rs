use bitflags::bitflags;
use nom::Parser;
use nom::character::complete::char;
use nom::combinator::{all_consuming, eof, map, rest, verify};
use nom::multi::fold_many0;
use nom::sequence::terminated;
use nom::{IResult, branch::alt, bytes::complete::tag_no_case, combinator::value};
use std::fmt;
use tracing::info;

use xkbcommon::xkb::{self};

use crate::error::SpyglassError;

pub struct XkbState {
    ctx: xkb::Context,
    keymap: Option<xkb::Keymap>,
    state: Option<xkb::State>,
}

bitflags! {
    #[derive(PartialEq, Eq, Hash, Debug, Clone)]
    pub struct Modifiers: u32 {
        const CTRL = 1 << 0;
        const ALT = 1 << 1;
        const SHIFT = 1 << 2;
        const LOGO = 1 << 3;
        const ALTGR = 1 << 4;
    }
}

const TABLE: [(Modifiers, &str); 4] = [
    (Modifiers::SHIFT, xkb::MOD_NAME_SHIFT),
    (Modifiers::CTRL, xkb::MOD_NAME_CTRL),
    (Modifiers::ALT, xkb::MOD_NAME_ALT),
    (Modifiers::LOGO, xkb::MOD_NAME_LOGO),
];

#[derive(PartialEq, Eq, Hash, Debug)]
pub struct Binding {
    pub evdev_key: u32,
    /// The required set of modifiers
    pub modifiers: Modifiers,
}

#[derive(Debug, Eq, PartialEq)]
enum KeySpec<'a> {
    Mouse(u32),
    Named(&'a str),
}

impl XkbState {
    pub fn new() -> Self {
        Self {
            ctx: xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
            keymap: None,
            state: None,
        }
    }

    pub fn set_keymap(&mut self, fd: std::os::fd::OwnedFd, size: u32) -> String {
        let keymap = unsafe {
            xkb::Keymap::new_from_fd(
                &self.ctx,
                fd,
                size as usize,
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
        }
        .ok()
        .flatten()
        .expect("bad keymap");
        self.state = Some(xkb::State::new(&keymap));

        let string = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);

        self.keymap = Some(keymap);

        string
    }

    pub fn update_mods(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let Some(state) = &mut self.state else { return };

        state.update_mask(depressed, latched, locked, 0, 0, group);
    }

    /// Create a `Binding` from a `evdev_key` and the current xkb state modifiers
    pub fn event_binding(&self, evdev_key: u32) -> Option<Binding> {
        let state = self.state.as_ref()?;

        let mut modifiers = Modifiers::empty();

        for (m, modifier) in [
            (xkb::MOD_NAME_CTRL, Modifiers::CTRL),
            (xkb::MOD_NAME_ALT, Modifiers::ALT),
            (xkb::MOD_NAME_SHIFT, Modifiers::SHIFT),
            (xkb::MOD_NAME_LOGO, Modifiers::LOGO),
        ] {
            if state.mod_name_is_active(m, xkb::STATE_MODS_EFFECTIVE) {
                modifiers |= modifier;
            }
        }

        Some(Binding {
            evdev_key,
            modifiers,
        })
    }

    /// Create a `mods_depressed` from Binding modifiers
    pub fn binding_mods_to_mask(&self, binding: &Binding) -> Option<u32> {
        let keymap = self.keymap.as_ref()?;

        let mut mask = 0;
        for (flag, name) in TABLE {
            if binding.modifiers.contains(flag) {
                let idx = keymap.mod_get_index(name);
                if idx != xkb::MOD_INVALID {
                    mask |= 1 << idx;
                }
            }
        }

        Some(mask)
    }

    /// Create a keymap-aware `Binding`
    pub fn deserialize_binding(&self, s: &str) -> Result<Binding, SpyglassError> {
        let Some(ref keymap) = self.keymap else {
            return Err(SpyglassError::BindingParseError {
                error: "attempt to parse without keymap loaded, this is a bug".to_string(),
                string: s.to_string(),
            });
        };

        let Some(ref state) = self.state else {
            return Err(SpyglassError::BindingParseError {
                error: "attempt to parse without xkbcommon state, this is a bug".to_string(),
                string: s.to_string(),
            });
        };

        let (_, (modifiers, key)) =
            all_consuming(binding_spec)
                .parse(s)
                .map_err(|_| SpyglassError::BindingParseError {
                    error: format!("unknown binding {s:?}"),
                    string: s.to_string(),
                })?;

        let evdev_key = match key {
            KeySpec::Mouse(button) => button,
            KeySpec::Named(name) => evdev_for_key_name(keymap, state, name, s)?,
        };

        Ok(Binding {
            evdev_key,
            modifiers,
        })
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut name = match self.evdev_key {
            input_event_codes::BTN_LEFT!() => "lmb".to_string(),
            input_event_codes::BTN_MIDDLE!() => "mmb".to_string(),
            input_event_codes::BTN_RIGHT!() => "rmb".to_string(),
            input_event_codes::BTN_SIDE!() => "mb4".to_string(),
            input_event_codes::BTN_EXTRA!() => "mb5".to_string(),
            _ => xkb::keysym_get_name(self.evdev_key.into()),
        };

        if name.chars().count() == 1 {
            name = name.to_uppercase();
        }

        for (flag, label) in [
            (Modifiers::CTRL, "Ctrl"),
            (Modifiers::ALT, "Alt"),
            (Modifiers::SHIFT, "Shift"),
            (Modifiers::LOGO, "Super"),
        ] {
            if self.modifiers.contains(flag) {
                write!(f, "{label}-")?;
            }
        }

        f.write_str(&name)
    }
}

fn evdev_for_key_name(
    keymap: &xkb::Keymap,
    state: &xkb::State,
    key: &str,
    original: &str,
) -> Result<u32, SpyglassError> {
    let keysym = xkb::keysym_from_name(&key.replace('-', "_"), xkb::KEYSYM_CASE_INSENSITIVE);

    if keysym.raw() == smithay::reexports::x11rb::NO_SYMBOL {
        return Err(SpyglassError::BindingParseError {
            error: format!("unknown key {key:?}"),
            string: original.to_string(),
        });
    }

    for raw in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let kc = xkb::Keycode::new(raw);
        if keymap.num_layouts_for_key(kc) == 0 {
            continue;
        }
        let layout = state.key_get_layout(kc);
        for level in 0..keymap.num_levels_for_key(kc, layout) {
            if keymap
                .key_get_syms_by_level(kc, layout, level)
                .contains(&keysym)
            {
                return Ok(raw - 8);
            }
        }
    }

    Err(SpyglassError::BindingParseError {
        error: format!("no key produces {key} in the current layout"),
        string: original.to_string(),
    })
}

fn modifier(s: &str) -> IResult<&str, Modifiers> {
    alt((
        value(
            Modifiers::CTRL,
            alt((tag_no_case("ctrl"), tag_no_case("control"))),
        ),
        value(
            Modifiers::ALTGR,
            alt((
                tag_no_case("altgr"),
                tag_no_case("mod5"),
                tag_no_case("level3"),
            )),
        ),
        value(Modifiers::ALT, tag_no_case("alt")),
        value(Modifiers::SHIFT, tag_no_case("shift")),
        value(
            Modifiers::LOGO,
            alt((
                tag_no_case("super"),
                tag_no_case("logo"),
                tag_no_case("mod4"),
            )),
        ),
    ))
    .parse(s)
}

fn mouse_button(input: &str) -> IResult<&str, u32> {
    terminated(
        alt((
            value(
                input_event_codes::BTN_LEFT!(),
                alt((
                    tag_no_case("lmb"),
                    tag_no_case("m1"),
                    tag_no_case("mouse1"),
                    tag_no_case("leftmouse"),
                )),
            ),
            value(
                input_event_codes::BTN_MIDDLE!(),
                alt((
                    tag_no_case("mmb"),
                    tag_no_case("m3"),
                    tag_no_case("mouse3"),
                    tag_no_case("middlemouse"),
                )),
            ),
            value(
                input_event_codes::BTN_RIGHT!(),
                alt((
                    tag_no_case("rmb"),
                    tag_no_case("m2"),
                    tag_no_case("mouse2"),
                    tag_no_case("rightmouse"),
                )),
            ),
            value(
                input_event_codes::BTN_SIDE!(),
                alt((tag_no_case("mb4"), tag_no_case("m4"), tag_no_case("mouse4"))),
            ),
            value(
                input_event_codes::BTN_EXTRA!(),
                alt((tag_no_case("mb5"), tag_no_case("m5"), tag_no_case("mouse5"))),
            ),
        )),
        eof,
    )
    .parse(input)
}

fn binding_spec(input: &str) -> IResult<&str, (Modifiers, KeySpec<'_>)> {
    let (input, modifiers) = fold_many0(
        terminated(modifier, char('-')),
        Modifiers::empty,
        |acc, m| acc | m,
    )
    .parse(input)?;

    let (input, key) = alt((
        map(mouse_button, KeySpec::Mouse),
        map(verify(rest, |s: &str| !s.is_empty()), KeySpec::Named),
    ))
    .parse(input)?;

    info!(?input, ?key, ?modifiers, "got here");

    Ok((input, (modifiers, key)))
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn keyboard_binding_parse() {
        assert_matches!(
            binding_spec("Shift-r"),
            Ok(("", (Modifiers::SHIFT, KeySpec::Named("r"))))
        );

        assert_matches!(binding_spec("Ctrl-Shift-r"), Ok(("", (mods, KeySpec::Named("r")))) if mods == Modifiers::SHIFT | Modifiers::CTRL);
        assert_matches!(binding_spec("supeR-shiFt-r"), Ok(("", (mods, KeySpec::Named("r")))) if mods == Modifiers::LOGO | Modifiers::SHIFT);

        assert_matches!(binding_spec(""), Err(..));
        assert_matches!(binding_spec("Alt-Shift-"), Err(..));

        // this is ok by the parser because it will be validated later by xkbcommon
        assert_matches!(binding_spec("-t"), Ok(..));
    }

    #[test]
    fn mouse_binding_parse() {
        assert_matches!(
            binding_spec("mmb"),
            Ok(("", (mods, KeySpec::Mouse(input_event_codes::BTN_MIDDLE!())))) if mods == Modifiers::empty()
        );
        assert_matches!(
            binding_spec("shift-mmb"),
            Ok(("", (mods, KeySpec::Mouse(input_event_codes::BTN_MIDDLE!())))) if mods == Modifiers::SHIFT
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
            [binding_spec("mod5-t"), binding_spec("level3-t"),]
                .into_iter()
                .all(|x| x == binding_spec("altgr-t"))
        );

        assert!(
            [binding_spec("mod4-t"), binding_spec("logo-t"),]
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
            [binding_spec("m4"), binding_spec("mb4"),]
                .into_iter()
                .all(|x| x == binding_spec("mouse4"))
        );

        assert!(
            [binding_spec("m5"), binding_spec("mb5"),]
                .into_iter()
                .all(|x| x == binding_spec("mouse5"))
        );
    }
}
