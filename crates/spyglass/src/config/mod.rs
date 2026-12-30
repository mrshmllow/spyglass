use std::{
    collections::{BTreeMap, HashMap, HashSet},
    num::NonZeroU32,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Instant,
};

use backend_kdl::schema::{ConfigDoc, Event, LayerId, Position, State, XkbLayout};
use bimap::BiMap;
use rgb::Rgb;
use smithay::utils::{Physical, Scale, Size};
use tracing::{debug, error, instrument, warn};

use crate::{
    compositor::app::is_pointer_button,
    error::SpyglassError,
    xkb_state::{Modifiers, PlainBinding, WildCardBinding, XkbState},
};

pub mod resolved;

pub use resolved::{ResolvedView, RuntimeState, SceneObject};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatValues {
    pub rate: Option<i32>,
    pub delay: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disposition {
    Consume,
    PassThrough,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CursorConfig {
    pub theme: Option<String>,
    pub icon: Option<String>,
    pub size: Option<NonZeroU32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Initial {
    pub background: Rgb<u8>,
    pub cursor: CursorConfig,
    pub tearing: bool,
    pub xwayland_satellite: Option<PathBuf>,
    pub repeat_values: RepeatValues,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowState {
    pub visible: bool,
    pub opacity: f32,
    pub anchor: Option<Position>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            visible: true,
            opacity: 1.0,
            anchor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DebugWindow {
    pub title: String,
    pub size: (f32, f32),
    pub lines: Vec<String>,
}

/// A collection of action bindings, internally split into wildcard and exact bindings
/// for faster lookup.
#[derive(Default, Clone, Debug)]
struct ActionBindings {
    exact: HashMap<PlainBinding, Vec<CompiledAction>>,
    wildcard: HashMap<u32, BTreeMap<Modifiers, Vec<CompiledAction>>>,
}

impl ActionBindings {
    fn insert(&mut self, binding: WildCardBinding, entry: CompiledAction) {
        if binding.wildcard {
            self.wildcard
                .entry(binding.inner.evdev_key)
                .or_default()
                .entry(binding.inner.modifiers)
                .or_default()
                .push(entry);
        } else {
            self.exact.entry(binding.inner).or_default().push(entry);
        }
    }

    fn lookup_find<T>(
        &self,
        event: &PlainBinding,
        mut f: impl FnMut(&[CompiledAction]) -> Option<T>,
    ) -> Option<T> {
        if let Some(v) = self.exact.get(event)
            && let Some(found) = f(v)
        {
            return Some(found);
        }

        self.wildcard
            .get(&event.evdev_key)?
            .iter()
            .filter(|(mods, _)| event.modifiers.contains(**mods))
            .find_map(|(_, v)| f(v))
    }
}

#[derive(Clone, Debug)]
struct CompiledAction {
    id: u32,
    r#while: Option<State>,
    when_held: Option<u32>,
    unless_held: Option<u32>,
}

struct Preview {
    doc: ConfigDoc,
    layer: Option<LayerId>,
}

pub struct ConfigEngine {
    compiled: ConfigDoc,
    preview: Option<Preview>,

    state: RuntimeState,
    view: ResolvedView,
    canvas_size: Option<Size<i32, Physical>>,
    remaps: BiMap<u32, u32>,
    actions: ActionBindings,

    pub(crate) xkb_state: Rc<Mutex<XkbState>>,

    dirty: bool,
    visual_dirty: bool,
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

#[derive(Debug)]
pub enum RemapDisposition {
    Remap(u32),
    Block,
    /// synonymous with None
    PassThrough,
}

const STATE_CURSOR_MASK: State = State::CURSOR_GRABBED.union(State::CURSOR_FREE);
const STATE_WORLD_MASK: State = State::WORLD.union(State::NO_WORLD);

/// takes raw actions and checks it against our xkb state
fn compile_actions(compiled: &ConfigDoc, xkb: &XkbState) -> Result<ActionBindings, SpyglassError> {
    let mut actions = ActionBindings::default();

    for (idx, action) in compiled.actions.iter().enumerate() {
        let id = u32::try_from(idx).expect("more actions than fit in a `u32`");
        let when_held = action
            .when_held
            .map(|key| xkb.resolve_key(key))
            .transpose()?;
        let unless_held = action
            .unless_held
            .map(|key| xkb.resolve_key(key))
            .transpose()?;

        let entry = CompiledAction {
            id,
            r#while: action.r#while,
            when_held,
            unless_held,
        };

        let binding = xkb.resolve_wildcard_binding(&action.source)?;
        actions.insert(binding, entry);
    }

    Ok(actions)
}

/// takes raw remaps and checks it against our xkb state
fn compile_remaps(compiled: &ConfigDoc, xkb: &XkbState) -> Result<BiMap<u32, u32>, SpyglassError> {
    let mut remaps = BiMap::new();

    for remap in &compiled.remaps {
        let src = xkb.resolve_key(remap.original)?;
        let dst = xkb.resolve_key(remap.remapped)?;

        let overridden = remaps.insert(src, dst);

        if matches!(overridden, bimap::Overwritten::Neither) {
            continue;
        }

        error!(
            ?overridden,
            "Remaps are one-to-one, and a previous remap pair was overridden"
        );
    }

    Ok(remaps)
}

impl ConfigEngine {
    #[cfg(test)]
    pub(crate) fn from_doc(compiled: ConfigDoc) -> Self {
        let xkb_state = Rc::new(Mutex::new(XkbState::new()));
        let state = RuntimeState::default();
        let view = ResolvedView::evaluate(&compiled, &state, Size::new(0, 0));

        Self {
            preview: None,
            compiled,
            state,
            view,
            canvas_size: None,
            remaps: BiMap::new(),
            actions: ActionBindings::default(),
            xkb_state,
            dirty: true,
            visual_dirty: false,
        }
    }

    #[instrument(level = "debug")]
    pub(crate) fn new() -> Result<Self, SpyglassError> {
        let compiled = backend_kdl::load()?;

        let xkb_state = Rc::new(Mutex::new(XkbState::new()));
        let state = RuntimeState::default();

        let view = ResolvedView::evaluate(&compiled, &state, Size::new(0, 0));

        Ok(Self {
            preview: None,
            compiled,
            state,
            view,
            canvas_size: None,
            remaps: BiMap::new(),
            actions: ActionBindings::default(),
            xkb_state,
            dirty: true,
            visual_dirty: false,
        })
    }

    pub const fn doc(&self) -> &ConfigDoc {
        &self.compiled
    }

    pub fn preview(&mut self, doc: ConfigDoc, layer: Option<LayerId>) {
        self.preview = Some(Preview { doc, layer });
        self.reevaluate();
    }

    pub fn clear_preview(&mut self) -> Result<(), SpyglassError> {
        self.preview = None;
        self.reevaluate();
        self.rebuild_bindings()
    }

    pub fn commit_doc(&mut self, doc: ConfigDoc) -> Result<(), SpyglassError> {
        self.preview = None;
        self.compiled = doc;
        self.reevaluate();
        self.rebuild_bindings()
    }

    fn reevaluate(&mut self) {
        let canvas = self.canvas_size.unwrap_or_else(|| Size::new(0, 0));
        let new_view = match &self.preview {
            Some(preview) => {
                ResolvedView::evaluate_layer(&preview.doc, preview.layer, &self.state, canvas)
            }
            None => ResolvedView::evaluate(&self.compiled, &self.state, canvas),
        };

        self.visual_dirty |= self.view.objects != new_view.objects
            || self.view.window_states != new_view.window_states
            || self.view.theme != new_view.theme
            || self.view.resolution != new_view.resolution;

        self.view = new_view;
        self.dirty = true;
    }

    pub(crate) fn init(&self) -> Initial {
        Initial {
            background: self.get_background(),
            cursor: self.get_cursor(),
            tearing: self.compiled.tearing,
            xwayland_satellite: self.compiled.xwayland_satellite.clone(),
            repeat_values: self.get_repeat_values(),
        }
    }

    pub(crate) fn on_action_pressed(&mut self, id: u32, now: Instant) -> Disposition {
        let (disposition, changed) =
            resolved::apply_action(&self.compiled, &mut self.state, id, now);
        if changed {
            self.reevaluate();
        }
        disposition
    }

    pub(crate) fn set_key_held(&mut self, source: u32, effective: u32) {
        let changed = self.state.keys_held.insert(source, effective) != Some(effective);
        if changed && self.compiled.debug {
            self.dirty = true;
        }
    }

    pub(crate) fn release_key_held(&mut self, source: u32) {
        let changed = self.state.keys_held.remove(&source).is_some();
        if changed && self.compiled.debug {
            self.dirty = true;
        }
    }

    fn is_key_held(&self, key: u32) -> bool {
        self.state.keys_held.values().any(|&held| held == key)
    }

    fn apply_event_matching(&mut self, now: Instant, mut pred: impl FnMut(Event) -> bool) -> bool {
        let mut changed = false;
        for on_event in &self.compiled.on_events {
            if pred(on_event.event) {
                changed |= resolved::apply_statements(
                    &self.compiled,
                    &mut self.state,
                    &on_event.statements,
                    now,
                );
            }
        }
        changed
    }

    pub(crate) fn on_startup(&mut self, now: Instant) {
        if self.apply_event_matching(now, |ev| ev == Event::Startup) {
            self.reevaluate();
        }
    }

    pub(crate) fn set_cursor_grabbed(&mut self, grabbed: bool, now: Instant) {
        let bit = if grabbed {
            State::CURSOR_GRABBED
        } else {
            State::CURSOR_FREE
        };

        let next = (self.state.game_state - STATE_CURSOR_MASK) | bit;
        self.set_state(next, now);
    }

    pub(crate) fn set_world_state(&mut self, in_world: Option<bool>, now: Instant) {
        let bits = match in_world {
            Some(true) => State::WORLD,
            Some(false) => State::NO_WORLD,
            None => State::empty(),
        };
        let next = (self.state.game_state - STATE_WORLD_MASK) | bits;
        self.set_state(next, now);
    }

    pub(crate) fn set_state(&mut self, next: State, now: Instant) {
        let prev = self.state.game_state;
        if prev == next {
            return;
        }

        self.state.game_state = next;

        let left = prev & !next;
        let entered = next & !prev;

        self.apply_event_matching(now, |ev| matches!(ev, Event::Leave(s) if left.contains(s)));

        self.apply_event_matching(
            now,
            |ev| matches!(ev, Event::Enter(s) if entered.contains(s)),
        );

        self.reevaluate();
    }

    pub(crate) fn expire_timers(&mut self, now: Instant) {
        let before = self.state.active_layers.len();
        self.state
            .active_layers
            .retain(|_, d| d.is_none_or(|deadline| deadline > now));
        if self.state.active_layers.len() != before {
            self.reevaluate();
        }
    }

    pub(crate) fn handle_window_event(&mut self, ev: GuestWindowEvent) {
        if resolved::apply_window_event(&mut self.state, ev) {
            self.reevaluate();
        }
    }

    pub(crate) fn clear_keyboard_held(&mut self) {
        let before = self.state.keys_held.len();
        self.state
            .keys_held
            .retain(|&source, _| is_pointer_button(source));

        if self.state.keys_held.len() != before && self.compiled.debug {
            self.dirty = true;
        }
    }

    pub(crate) fn set_canvas_size(&mut self, size: Size<i32, Physical>) {
        if self.canvas_size == Some(size) {
            return;
        }

        self.canvas_size = Some(size);
        self.reevaluate();
    }

    /// Recompile active action and remap bindings against the current XKB keymap.
    pub(crate) fn rebuild_bindings(&mut self) -> Result<(), SpyglassError> {
        let (remaps, actions) = {
            let xkb = self.xkb_state.lock().unwrap();

            if !xkb.has_keymap() {
                return Ok(());
            }

            let remaps = compile_remaps(&self.compiled, &xkb)?;
            let actions = compile_actions(&self.compiled, &xkb)?;
            drop(xkb);

            (remaps, actions)
        };

        self.remaps = remaps;
        self.actions = actions;

        debug!(remaps = ?self.remaps, "recompiled bindings for keymap");

        Ok(())
    }

    pub(crate) fn next_wakeup(&self) -> Option<Instant> {
        self.state.active_layers.values().flatten().copied().min()
    }

    pub(crate) fn objects(&self) -> &[SceneObject] {
        &self.view.objects
    }

    pub(crate) fn image_paths(&self) -> HashSet<PathBuf> {
        self.view
            .objects
            .iter()
            .filter_map(|obj| match obj {
                SceneObject::Image { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }

    pub(crate) const fn get_windows(&self) -> &HashMap<u32, WindowState> {
        &self.view.window_states
    }

    pub(crate) fn get_resolution_override(&self) -> Option<Size<i32, Physical>> {
        self.canvas_size?;

        let (w, h) = self.view.resolution?;
        let w = i32::try_from(w).unwrap_or(i32::MAX);
        let h = i32::try_from(h).unwrap_or(i32::MAX);
        (w > 0 && h > 0).then(|| Size::new(w, h))
    }

    pub(crate) fn get_sensitivity(&self) -> Scale<f64> {
        Scale::from(self.view.input.sensitivity.get())
    }

    pub(crate) fn get_cursor(&self) -> CursorConfig {
        CursorConfig {
            theme: self.view.theme.cursor_theme.clone(),
            icon: self.view.theme.cursor_icon.clone(),
            size: self.view.theme.cursor_size,
        }
    }

    pub(crate) const fn get_background(&self) -> Rgb<u8> {
        let bg = self.view.theme.background;
        Rgb::new(bg.r, bg.g, bg.b)
    }

    /// Returns the repeat rate and repeat delay.
    pub(crate) fn get_repeat_values(&self) -> RepeatValues {
        RepeatValues {
            rate: i32::try_from(self.view.input.repeat_rate).ok(),
            delay: i32::try_from(self.view.input.repeat_delay).ok(),
        }
    }

    pub(crate) fn get_layout(&self) -> XkbLayout {
        (*self.view.input.layout).clone()
    }

    pub fn lookup_action(&self, event: &PlainBinding) -> Option<u32> {
        self.actions.lookup_find(event, |candidates| {
            candidates
                .iter()
                .rev()
                .find(|a| {
                    a.r#while
                        .is_none_or(|cond| self.state.game_state.contains(cond))
                        && a.when_held.is_none_or(|k| self.is_key_held(k))
                        && a.unless_held.is_none_or(|k| !self.is_key_held(k))
                })
                .map(|a| a.id)
        })
    }

    #[instrument(skip(self), ret(level = "TRACE"))]
    pub fn lookup_remap(&self, key: u32) -> RemapDisposition {
        if self.view.clear_remaps {
            return RemapDisposition::PassThrough;
        }

        if let Some(key) = self.remaps.get_by_left(&key).copied() {
            return RemapDisposition::Remap(key);
        }

        // remaps on the otherside should be blocked as per the rules
        if self.remaps.contains_right(&key) {
            return RemapDisposition::Block;
        }

        RemapDisposition::PassThrough
    }

    pub(crate) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub(crate) fn take_visual_dirty(&mut self) -> bool {
        std::mem::take(&mut self.visual_dirty)
    }

    pub(crate) fn take_pending_spawns(
        &mut self,
    ) -> impl IntoIterator<Item = (String, Vec<String>, Option<Arc<String>>)> {
        self.state.pending_spawns.drain(..)
    }

    pub(crate) const fn debug_enabled(&self) -> bool {
        self.compiled.debug
    }

    pub(crate) const fn set_debug(&mut self, enabled: bool) {
        if self.compiled.debug != enabled {
            self.compiled.debug = enabled;
            self.dirty = true;
        }
    }

    pub(crate) fn tick(&self) -> Vec<DebugWindow> {
        if !self.compiled.debug {
            return Vec::new();
        }

        let active_layers: Vec<_> = self
            .state
            .active_layers
            .keys()
            .map(|id| self.compiled.layers[id.0].name.clone())
            .collect();

        vec![DebugWindow {
            title: "Config Debug".to_string(),
            size: (300.0, 200.0),
            lines: vec![
                format!("resolution: {:?}", self.view.resolution),
                format!("active_layers: {active_layers:?}"),
                format!("game_state: {:?}", self.state.game_state),
                format!("keys_held: {:?}", self.state.keys_held),
                format!("background: {:?}", self.get_background()),
                format!("sensitivity: {:?}", self.get_sensitivity()),
                format!("repeat: {:?}", self.get_repeat_values()),
                format!("objects: {}", self.view.objects.len()),
                format!(
                    "remaps: {}",
                    if self.view.clear_remaps {
                        0
                    } else {
                        self.remaps.len()
                    }
                ),
                format!("windows: {}", self.view.window_states.len()),
            ],
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xkb_state::Modifiers;
    use std::assert_matches;

    fn make_action(id: u32) -> CompiledAction {
        CompiledAction {
            id,
            r#while: None,
            when_held: None,
            unless_held: None,
        }
    }

    // with a remap list of "*-Shift-T" and "*-T", passing in the event of "Shift-T" should return
    // the remap of "*-T" because it has a higher precedence.
    #[test]
    fn higher_specificity_remap() {
        let mut actions = ActionBindings::default();
        actions.insert(
            WildCardBinding {
                inner: PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::SHIFT,
                },
                wildcard: true,
            },
            make_action(0),
        );
        actions.insert(
            WildCardBinding {
                inner: PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::empty(),
                },
                wildcard: true,
            },
            make_action(1),
        );

        assert_matches!(
            actions.lookup_find(
                &PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::SHIFT,
                },
                |list| list.first().map(|a| a.id)
            ),
            Some(1)
        );
    }

    // with a remap list of "*-T" and "Shift-T", passing in the event of "Shift-T" should return
    // the remap of "Shift-T" because it is an exact match.
    #[test]
    fn exact_remap_over_wildcard() {
        let mut actions = ActionBindings::default();
        actions.insert(
            WildCardBinding {
                inner: PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::empty(),
                },
                wildcard: true,
            },
            make_action(0),
        );
        actions.insert(
            WildCardBinding {
                inner: PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::SHIFT,
                },
                wildcard: false,
            },
            make_action(1),
        );

        assert_matches!(
            actions.lookup_find(
                &PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::SHIFT,
                },
                |list| list.first().map(|a| a.id)
            ),
            Some(1)
        );

        assert_matches!(
            actions.lookup_find(
                &PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::empty(),
                },
                |list| list.first().map(|a| a.id)
            ),
            Some(0)
        );

        // non-exact match still goes to the next highest wildcard
        assert_matches!(
            actions.lookup_find(
                &PlainBinding {
                    evdev_key: input_event_codes::KEY_T!(),
                    modifiers: Modifiers::SHIFT | Modifiers::CTRL,
                },
                |list| list.first().map(|a| a.id)
            ),
            Some(0)
        );
    }

    #[test]
    fn clearing_world_state_withdraws_while_layer() {
        let doc = backend_kdl::schema::parse_config_doc(
            &r#"
            while "world" {
                resolution w=350 h=1100
            }
            "#
            .parse()
            .unwrap(),
        )
        .unwrap();
        let mut engine = ConfigEngine::from_doc(doc);
        engine.set_canvas_size(Size::new(1920, 1080));
        let now = Instant::now();

        engine.set_world_state(Some(true), now);
        assert_eq!(engine.get_resolution_override(), Some(Size::new(350, 1100)));

        engine.set_world_state(None, now);
        assert_eq!(engine.get_resolution_override(), None);
    }
}
