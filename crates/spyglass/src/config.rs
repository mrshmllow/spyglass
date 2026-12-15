use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Mutex;

use backend_kdl::KdlBackend;
use backend_kdl::types::{
    CursorConfig, Disposition, Image, Initial, Keystate, Mirror, RepeatValues, Window, WindowId,
    WindowInfo, WindowState,
};
use rgb::Rgb;
use smithay::utils::{Physical, Scale, Size};
use tracing::{info, instrument};

use crate::xkb_state::{Modifiers, PlainBinding, WildCardBinding};
use crate::{error::SpyglassError, xkb_state::XkbState};

/// a collection of bindings -> V, internally split into wildcard bindings and non-wildcard bindings
/// for a faster lookup
#[derive(Clone)]
pub struct Bindings<V> {
    exact: HashMap<PlainBinding, V>,
    wildcard: HashMap<u32, BTreeMap<Modifiers, V>>,
}

pub struct ConfigEngine {
    backend: KdlBackend,
    pub(crate) xkb_state: Rc<Mutex<XkbState>>,

    action_ids: Bindings<u32>,
    // more specific sources match first, so "Shift-t" beats bare "t"
    // this is maintained by Modifiers's custom ord impl
    current_remaps: HashMap<u32, BTreeMap<Modifiers, PlainBinding>>,

    dirty: bool,
}

pub enum GuestWindowEvent {
    Opened {
        id: u32,
        app_id: Option<String>,
        title: Option<String>,
    },
    Updated {
        id: u32,
        app_id: Option<String>,
        title: Option<String>,
    },
    Closed(u32),
}

fn compile_actions(
    xkb: &XkbState,
    raw_actions: &[(u32, String)],
) -> Result<Bindings<u32>, SpyglassError> {
    let mut bindings = Bindings {
        exact: HashMap::new(),
        wildcard: HashMap::new(),
    };

    for (id, combo) in raw_actions {
        let key = xkb.deserialize_binding(combo)?;
        bindings.add(key.into(), *id);
    }

    Ok(bindings)
}

fn compile_remaps(
    xkb: &XkbState,
    raw_remaps: &[(String, String)],
) -> Result<HashMap<u32, BTreeMap<Modifiers, PlainBinding>>, SpyglassError> {
    let mut remaps = HashMap::<u32, BTreeMap<Modifiers, PlainBinding>>::new();

    for (src, dst) in raw_remaps {
        let src = PlainBinding::try_from(xkb.deserialize_binding(src)?)?;
        let dst = PlainBinding::try_from(xkb.deserialize_binding(dst)?)?;
        remaps
            .entry(src.evdev_key)
            .or_default()
            .insert(src.modifiers, dst);
    }

    Ok(remaps)
}

impl ConfigEngine {
    #[instrument()]
    pub(crate) fn new() -> Result<Self, SpyglassError> {
        let backend = KdlBackend::load()?;
        let xkb_state = Rc::new(Mutex::new(XkbState::new()));

        for action in backend.all_action_keys() {
            XkbState::validate_binding_syntax(action)?;
        }

        for (src, dst) in backend.all_remaps() {
            if XkbState::validate_binding_syntax(src)? {
                return Err(SpyglassError::UnexpectedWildCardStringError(
                    src.to_string(),
                ));
            }

            if XkbState::validate_binding_syntax(dst)? {
                return Err(SpyglassError::UnexpectedWildCardStringError(
                    dst.to_string(),
                ));
            }
        }

        Ok(Self {
            backend,
            xkb_state,
            action_ids: HashMap::new().into(),
            current_remaps: HashMap::new(),
            dirty: true,
        })
    }

    pub(crate) fn tick(&self) -> Vec<Window> {
        self.backend.tick()
    }

    pub(crate) fn init(&self) -> Initial {
        self.backend.init()
    }

    pub(crate) fn action_callback(
        &mut self,
        id: u32,
        s: wayland_client::protocol::wl_keyboard::KeyState,
    ) -> Result<Disposition, SpyglassError> {
        let keystate = match s {
            wayland_client::protocol::wl_keyboard::KeyState::Released => Keystate::Released,
            wayland_client::protocol::wl_keyboard::KeyState::Pressed => Keystate::Pressed,
            _ => return Ok(Disposition::PassThrough),
        };

        let (disposition, scene_changed) = self.backend.action_callback(id, keystate)?;
        if scene_changed {
            self.rebuild_bindings()?;
            self.dirty = true;
        }

        Ok(disposition)
    }

    pub(crate) fn get_sensitivity(&self) -> Scale<f64> {
        self.backend.get_sensitivity()
    }

    pub(crate) fn get_resolution(&self) -> Option<Size<i32, Physical>> {
        self.backend.get_resolution()
    }

    pub(crate) fn get_mirrors(&self) -> &[Mirror] {
        self.backend.get_mirrors()
    }

    pub(crate) fn get_images(&self) -> &[Image] {
        self.backend.get_images()
    }

    pub(crate) fn get_cursor(&self) -> CursorConfig {
        self.backend.get_cursor_config()
    }

    pub(crate) fn get_background(&self) -> Rgb<u8> {
        self.backend.get_background()
    }

    pub(crate) const fn get_windows(&self) -> &HashMap<WindowId, WindowState> {
        self.backend.get_windows()
    }

    /// Recompile active action and remap bindings against the current XKB keymap.
    pub(crate) fn rebuild_bindings(&mut self) -> Result<(), SpyglassError> {
        let (action_ids, current_remaps) = {
            let state = self.xkb_state.lock().unwrap();
            if !state.has_keymap() {
                return Ok(());
            }

            let action_ids = compile_actions(&state, self.backend.get_actions())?;
            let current_remaps = compile_remaps(&state, self.backend.get_remap_table())?;
            drop(state);
            (action_ids, current_remaps)
        };

        self.action_ids = action_ids;
        self.current_remaps = current_remaps;

        info!(remaps = ?self.current_remaps, "recompiled bindings for keymap");

        Ok(())
    }

    #[instrument(skip(self), ret(level = "TRACE"))]
    pub fn lookup_remap(&self, event: &PlainBinding) -> Option<&PlainBinding> {
        info!(remaps = ?&self.current_remaps);

        self.current_remaps
            .get(&event.evdev_key)?
            .iter()
            .rev()
            .find(|(mods, _)| event.modifiers.contains(**mods))
            .map(|(_, remap)| remap)
    }

    pub fn lookup_action(&self, event: &PlainBinding) -> Option<&u32> {
        self.action_ids.lookup(event)
    }

    pub fn handle_window_event(&mut self, ev: GuestWindowEvent) {
        let changed = match ev {
            GuestWindowEvent::Opened { id, app_id, title } => {
                self.backend.window_opened(id, WindowInfo { app_id, title })
            }
            GuestWindowEvent::Updated { id, app_id, title } => self
                .backend
                .window_updated(id, WindowInfo { app_id, title }),
            GuestWindowEvent::Closed(id) => self.backend.window_closed(id),
        };

        if changed {
            self.dirty = true;
        }
    }

    pub(crate) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// returns the repeat delay and repeat rate
    pub(crate) fn get_repeat_values(&self) -> RepeatValues {
        self.backend.get_repeat_values()
    }
}

impl<V> Bindings<V> {
    fn lookup(&self, event: &PlainBinding) -> Option<&V> {
        self.exact.get(event).or_else(|| {
            self.wildcard
                .get(&event.evdev_key)?
                .iter()
                .find(|(mods, _)| event.modifiers.contains(**mods))
                .map(|(_, v)| v)
        })
    }

    fn add(&mut self, binding: WildCardBinding, v: V) {
        if binding.wildcard {
            self.wildcard
                .entry(binding.inner.evdev_key)
                .or_default()
                .insert(binding.inner.modifiers, v);
        } else {
            self.exact.insert(binding.inner, v);
        }
    }
}

impl<V, T: IntoIterator<Item = (WildCardBinding, V)>> From<T> for Bindings<V> {
    fn from(iter: T) -> Self {
        let mut exact = HashMap::new();
        let mut wildcard: HashMap<_, BTreeMap<_, _>> = HashMap::new();

        for (k, v) in iter {
            if k.wildcard {
                wildcard
                    .entry(k.inner.evdev_key)
                    .or_default()
                    .insert(k.inner.modifiers, v);
            } else {
                exact.entry(k.inner).or_insert(v);
            }
        }

        Self { exact, wildcard }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xkb_state::Modifiers;
    use std::assert_matches;

    // with a remap list of "*-Shift-T" and "*-T", passing in the event of "Shift-T" should return
    // the remap of "*-T" because it has a higher precedence.
    #[test]
    fn higher_specificity_remap() {
        let action_ids: Bindings<u32> = Bindings::from(vec![
            (
                WildCardBinding {
                    inner: PlainBinding {
                        evdev_key: input_event_codes::KEY_T!(),
                        modifiers: Modifiers::SHIFT,
                    },
                    wildcard: true,
                },
                0,
            ),
            (
                WildCardBinding {
                    inner: PlainBinding {
                        evdev_key: input_event_codes::KEY_T!(),
                        modifiers: Modifiers::empty(),
                    },
                    wildcard: true,
                },
                1,
            ),
        ]);

        assert_matches!(
            action_ids.lookup(&PlainBinding {
                evdev_key: input_event_codes::KEY_T!(),
                modifiers: Modifiers::SHIFT,
            }),
            Some(1)
        );
    }

    // with a remap list of "*-T" and "Shift-T", passing in the event of "Shift-T" should return
    // the remap of "Shift-T" because it is an exact match.
    #[test]
    fn exact_remap_over_wildcard() {
        let action_ids: Bindings<u32> = Bindings::from(vec![
            (
                WildCardBinding {
                    inner: PlainBinding {
                        evdev_key: input_event_codes::KEY_T!(),
                        modifiers: Modifiers::empty(),
                    },
                    wildcard: true,
                },
                0,
            ),
            (
                WildCardBinding {
                    inner: PlainBinding {
                        evdev_key: input_event_codes::KEY_T!(),
                        modifiers: Modifiers::SHIFT,
                    },
                    wildcard: false,
                },
                1,
            ),
        ]);

        assert_matches!(
            action_ids.lookup(&PlainBinding {
                evdev_key: input_event_codes::KEY_T!(),
                modifiers: Modifiers::SHIFT,
            }),
            Some(1)
        );

        assert_matches!(
            action_ids.lookup(&PlainBinding {
                evdev_key: input_event_codes::KEY_T!(),
                modifiers: Modifiers::empty(),
            }),
            Some(0)
        );

        // non-exact match still goes to the next highest wildcard
        assert_matches!(
            action_ids.lookup(&PlainBinding {
                evdev_key: input_event_codes::KEY_T!(),
                modifiers: Modifiers::SHIFT | Modifiers::CTRL,
            }),
            Some(0)
        );
    }
}
