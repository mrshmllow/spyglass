use std::fmt::{self, Debug};

pub use backend_kdl::binding::{KeyTarget, Modifiers, PlainBindingSpec, WildCardBindingSpec};
use backend_kdl::schema::XkbLayout;
use xkbcommon::xkb::{self, Keysym};

use crate::error::SpyglassError;

pub struct XkbState {
    ctx: xkb::Context,
    keymap: Option<xkb::Keymap>,
    state: Option<xkb::State>,
    host_keymap: Option<String>,
    layout_override: Option<XkbLayout>,
    mods: (u32, u32, u32, u32),
}

#[derive(PartialEq, Clone, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct PlainBinding {
    /// The required set of modifiers
    pub modifiers: Modifiers,
    pub evdev_key: u32,
}

#[derive(PartialEq, Eq, Hash, Debug)]
pub struct WildCardBinding {
    pub inner: PlainBinding,
    pub wildcard: bool,
}

impl XkbState {
    pub fn new() -> Self {
        Self {
            ctx: xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
            keymap: None,
            state: None,
            host_keymap: None,
            layout_override: None,
            mods: (0, 0, 0, 0),
        }
    }

    fn set_keymap_state(&mut self, keymap: xkb::Keymap) {
        let mut state = xkb::State::new(&keymap);
        let (depressed, latched, locked, group) = self.mods;
        state.update_mask(depressed, latched, locked, 0, 0, group);
        self.state = Some(state);
        self.keymap = Some(keymap);
    }

    pub const fn has_keymap(&self) -> bool {
        self.keymap.is_some() && self.state.is_some()
    }

    pub fn set_keymap(&mut self, fd: std::os::fd::OwnedFd, size: u32) -> Option<String> {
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
        let string = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        self.host_keymap = Some(string.clone());

        if self.layout_override.is_none() {
            self.set_keymap_state(keymap);
            Some(string)
        } else {
            None
        }
    }

    pub fn apply_layout(&mut self, layout: &XkbLayout) -> Result<Option<String>, SpyglassError> {
        let is_default = layout.layout == "default" && layout.options.is_none();
        if is_default {
            self.layout_override = None;
            if let Some(ref host_str) = self.host_keymap {
                let keymap = xkb::Keymap::new_from_string(
                    &self.ctx,
                    host_str.clone(),
                    xkb::KEYMAP_FORMAT_TEXT_V1,
                    xkb::KEYMAP_COMPILE_NO_FLAGS,
                )
                .ok_or_else(|| SpyglassError::BindingParseError {
                    string: "host keymap".to_string(),
                    error: "failed to compile host keymap".to_string(),
                })?;
                let host_str = host_str.clone();
                self.set_keymap_state(keymap);
                return Ok(Some(host_str));
            }
            self.state = None;
            self.keymap = None;
            return Ok(None);
        }

        let xkb_layout = if layout.layout == "default" {
            ""
        } else {
            layout.layout.as_str()
        };
        let keymap = xkb::Keymap::new_from_names(
            &self.ctx,
            "",
            "",
            xkb_layout,
            "",
            layout.options.clone(),
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or_else(|| SpyglassError::BindingParseError {
            string: format!("{layout:?}"),
            error: "failed to compile configured xkb layout".to_string(),
        })?;
        let string = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        self.set_keymap_state(keymap);
        self.layout_override = Some(layout.clone());
        Ok(Some(string))
    }

    pub fn update_mods(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        self.mods = (depressed, latched, locked, group);
        let Some(state) = &mut self.state else { return };

        state.update_mask(depressed, latched, locked, 0, 0, group);
    }

    /// The modifiers currently held by the host
    pub fn held_modifiers(&self) -> Option<Modifiers> {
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

        Some(modifiers)
    }

    /// Create a `Binding` from a `evdev_key` and the current xkb state modifiers
    pub fn event_binding(&self, evdev_key: u32) -> Option<PlainBinding> {
        Some(PlainBinding {
            evdev_key,
            modifiers: self.held_modifiers()?,
        })
    }

    pub fn key_get_one_sym(&self, evdev_key: u32) -> Option<Keysym> {
        self.state
            .as_ref()
            .map(|state| state.key_get_one_sym((evdev_key + 8).into()))
    }

    pub fn key_get_utf8(&self, key: u32) -> Option<String> {
        let text = self
            .state
            .as_ref()
            .map(|x| x.key_get_utf8((key + 8).into()))?;

        if text.is_empty() || text.chars().all(char::is_control) {
            return None;
        }

        Some(text)
    }

    /// Resolve a parsed key or mouse button against the loaded keymap.
    pub fn resolve_key(&self, key: KeyTarget) -> Result<u32, SpyglassError> {
        match key {
            KeyTarget::Mouse(button) => Ok(button),
            KeyTarget::Keysym(keysym) => {
                let Some(ref keymap) = self.keymap else {
                    return Err(SpyglassError::BindingParseError {
                        error: "attempt to parse without keymap loaded, this is a bug".to_string(),
                        string: xkb::keysym_get_name(keysym),
                    });
                };
                let Some(ref state) = self.state else {
                    return Err(SpyglassError::BindingParseError {
                        error: "attempt to parse without xkbcommon state, this is a bug"
                            .to_string(),
                        string: xkb::keysym_get_name(keysym),
                    });
                };
                evdev_for_keysym(keymap, state, keysym)
            }
        }
    }

    /// Resolve a parsed plain binding against the loaded keymap.
    pub fn resolve_plain_binding(
        &self,
        spec: &PlainBindingSpec,
    ) -> Result<PlainBinding, SpyglassError> {
        Ok(PlainBinding {
            modifiers: spec.modifiers,
            evdev_key: self.resolve_key(spec.key)?,
        })
    }

    /// Resolve a parsed wildcard-capable binding against the loaded keymap.
    pub fn resolve_wildcard_binding(
        &self,
        spec: &WildCardBindingSpec,
    ) -> Result<WildCardBinding, SpyglassError> {
        Ok(WildCardBinding {
            inner: self.resolve_plain_binding(&spec.inner)?,
            wildcard: spec.wildcard,
        })
    }
}

impl fmt::Display for PlainBinding {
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

impl fmt::Display for WildCardBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.wildcard {
            write!(f, "*-{}", self.inner)
        } else {
            write!(f, "{}", self.inner)
        }
    }
}

fn evdev_for_keysym(
    keymap: &xkb::Keymap,
    state: &xkb::State,
    keysym: Keysym,
) -> Result<u32, SpyglassError> {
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

    let name = xkb::keysym_get_name(keysym);
    Err(SpyglassError::BindingParseError {
        error: format!("no key produces {name} in the current layout"),
        string: name,
    })
}

/// Convert spyglass [`Modifiers`] into [`egui::Modifiers`].
#[must_use]
pub const fn modifiers_to_egui(value: Modifiers) -> egui::Modifiers {
    egui::Modifiers {
        alt: value.contains(Modifiers::ALT),
        ctrl: value.contains(Modifiers::CTRL),
        shift: value.contains(Modifiers::SHIFT),
        command: value.contains(Modifiers::CTRL),
        mac_cmd: false,
    }
}
