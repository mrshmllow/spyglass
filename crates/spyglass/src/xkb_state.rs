use bitflags::bitflags;
use rustix::path::Arg;
use std::fmt;

use xkbcommon::xkb::{self};

use crate::error::SpyglassError;

pub struct XkbState {
    ctx: xkb::Context,
    keymap: Option<xkb::Keymap>,
    state: Option<xkb::State>,
}

bitflags! {
    #[derive(PartialEq, Eq, Hash, Debug)]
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
    pub modifiers: Modifiers,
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

        let mut modifiers = Modifiers::empty();
        let mut key = s;

        while let Some((head, tail)) = key.split_once('-') {
            let Some(modifier) = parse_modifier(head) else {
                break;
            };

            modifiers |= modifier;
            key = tail;
        }

        if key.is_empty() {
            return Err(SpyglassError::BindingParseError {
                error: format!("unknown binding {s:?}"),
                string: s.to_string(),
            });
        }

        match key.to_lowercase().as_str() {
            "lmb" | "m1" | "mouse1" | "leftmouse" => {
                return Ok(Binding {
                    evdev_key: input_event_codes::BTN_LEFT!(),
                    modifiers,
                });
            }
            "mmb" | "m3" | "mouse3" | "middlemouse" => {
                return Ok(Binding {
                    evdev_key: input_event_codes::BTN_MIDDLE!(),
                    modifiers,
                });
            }
            "rmb" | "m2" | "mouse2" | "rightmouse" => {
                return Ok(Binding {
                    evdev_key: input_event_codes::BTN_RIGHT!(),
                    modifiers,
                });
            }
            "mb4" | "m4" | "mouse4" => {
                return Ok(Binding {
                    evdev_key: input_event_codes::BTN_SIDE!(),
                    modifiers,
                });
            }
            "mb5" | "m5" | "mouse5" => {
                return Ok(Binding {
                    evdev_key: input_event_codes::BTN_EXTRA!(),
                    modifiers,
                });
            }
            _ => {}
        }

        let name = key.replace('-', "_");

        let keysym = xkb::keysym_from_name(&name, xkb::KEYSYM_CASE_INSENSITIVE);

        if keysym.raw() == smithay::reexports::x11rb::NO_SYMBOL {
            return Err(SpyglassError::BindingParseError {
                error: format!("unknown key {keysym:?}"),
                string: s.to_string(),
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
                    return Ok(Binding {
                        evdev_key: raw - 8,
                        modifiers,
                    });
                }
            }
        }

        Err(SpyglassError::BindingParseError {
            string: s.to_string(),
            error: format!("no key produces {key} in the current layout"),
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

/// Parses user fed modifiers into bitflag
fn parse_modifier(s: &str) -> Option<Modifiers> {
    match s.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(Modifiers::CTRL),
        "alt" => Some(Modifiers::ALT),
        "shift" => Some(Modifiers::SHIFT),
        "super" | "logo" | "mod4" => Some(Modifiers::LOGO),
        "altgr" | "mod5" | "level3" => Some(Modifiers::ALTGR),
        _ => None,
    }
}
