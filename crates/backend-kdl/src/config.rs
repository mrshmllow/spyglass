use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    sync::Arc,
};

use hex_color::HexColor;
use miette::{Report, Result};
use petgraph::{
    Direction,
    algo::toposort,
    graph::{DiGraph, NodeIndex},
    visit::EdgeRef,
};

use crate::{
    bindings::spyglass::config::types::WindowInfo,
    schema::{
        Bind, Dimensions, Gamestate, Image, KdlConfig, Mirror, Pattern, Profile, Remap, Resolution,
        Scene, Sensitivity, WindowMatch, WindowRule,
    },
    spyglass::config::{
        host::{
            self, ActionEvent, ConfigEvent, EmitError, EmitErrorKind, ImageEntry, ImageEvent,
            MirrorEntry, MirrorEvent, RemapEntry, RemapEvent, WindowEntry, WindowEvent, WindowId,
            log,
        },
        types::{self, Binding, BindingId, CursorConfig, Disposition, Initial, Keystate, Rgb},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ProfileId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct SceneId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ActionId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct RemapId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct MirrorId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ImageId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct WindowRuleId(u32);

#[derive(Debug)]
struct ActionDef {
    bind: Arc<Bind>,
    defined_in: SceneId,
}

#[derive(Default, Debug)]
struct EntityArenas {
    actions: Vec<ActionDef>,
    remaps: Vec<Arc<Remap>>,
    mirrors: Vec<Arc<Mirror>>,
    images: Vec<Arc<Image>>,
    window_rules: Vec<Arc<WindowRule>>,
}

impl EntityArenas {
    fn alloc_action(&mut self, bind: Arc<Bind>, defined_in: SceneId) -> ActionId {
        let id = u32::try_from(self.actions.len()).expect("more actions than fit in a `u32`");
        self.actions.push(ActionDef { bind, defined_in });
        ActionId(id)
    }

    fn alloc_remap(&mut self, remap: Arc<Remap>) -> RemapId {
        let id = u32::try_from(self.remaps.len()).expect("more remaps than fit in a `u32`");
        self.remaps.push(remap);
        RemapId(id)
    }

    fn alloc_mirror(&mut self, mirror: Arc<Mirror>) -> MirrorId {
        let id = u32::try_from(self.mirrors.len()).expect("more mirrors than fit in a `u32`");
        self.mirrors.push(mirror);
        MirrorId(id)
    }

    fn alloc_image(&mut self, image: Arc<Image>) -> ImageId {
        let id = u32::try_from(self.images.len()).expect("more images than fit in a `u32`");
        self.images.push(image);
        ImageId(id)
    }

    fn alloc_window_rule(&mut self, window_rule: Arc<WindowRule>) -> WindowRuleId {
        let id = u32::try_from(self.window_rules.len())
            .expect("more window matches than fit in a `u32`");
        self.window_rules.push(window_rule);
        WindowRuleId(id)
    }

    fn action(&self, id: ActionId) -> Option<&ActionDef> {
        self.actions.get(id.0 as usize)
    }

    fn remap(&self, id: RemapId) -> &Remap {
        &self.remaps[id.0 as usize]
    }

    fn mirror(&self, id: MirrorId) -> &Mirror {
        &self.mirrors[id.0 as usize]
    }

    fn image(&self, id: ImageId) -> &Image {
        &self.images[id.0 as usize]
    }

    fn window_rule(&self, id: WindowRuleId) -> &WindowRule {
        &self.window_rules[id.0 as usize]
    }

    fn wit_binding(&self, id: ActionId) -> Binding {
        let def = &self.actions[id.0 as usize];
        Binding {
            id: id.0,
            combo: def.bind.key.to_string(),
        }
    }

    fn wit_remap_entry(&self, id: RemapId) -> RemapEntry {
        let remap = self.remap(id);
        RemapEntry {
            id: id.0,
            src: remap.original.clone(),
            dst: remap.remapped.clone(),
        }
    }

    fn wit_mirror(&self, id: MirrorId) -> types::Mirror {
        let mirror = self.mirror(id);
        types::Mirror {
            src: to_wit_dim(&mirror.src),
            dst: to_wit_dim(&mirror.dst),
        }
    }

    fn wit_mirror_entry(&self, id: MirrorId) -> MirrorEntry {
        MirrorEntry {
            id: id.0,
            mirror: self.wit_mirror(id),
        }
    }

    fn wit_image(&self, id: ImageId) -> types::Image {
        let image = self.image(id);
        types::Image {
            path: image.path.display().to_string(),
            dst: to_wit_dim(&image.dst),
        }
    }

    fn wit_image_entry(&self, id: ImageId) -> ImageEntry {
        ImageEntry {
            id: id.0,
            image: self.wit_image(id),
        }
    }
}

#[derive(Debug)]
struct CompiledProfile {
    name: Arc<String>,
    default_scene: SceneId,
    scene_names: HashMap<Arc<String>, SceneId>,
    scenes: Vec<FlattenedScene>,
}

impl CompiledProfile {
    fn scene(&self, id: SceneId) -> &FlattenedScene {
        &self.scenes[id.0]
    }

    fn scene_id(&self, name: &Arc<String>) -> Option<SceneId> {
        self.scene_names.get(name).copied()
    }
}

#[derive(Debug)]
struct CompiledConfig {
    arenas: EntityArenas,
    profiles: Vec<CompiledProfile>,
    tearing: bool,
    xwayland_satellite: Option<String>,
}

impl CompiledConfig {
    fn compile(kdl_config: KdlConfig) -> Result<(Self, RuntimeState)> {
        let mut arenas = EntityArenas::default();

        let profiles = kdl_config
            .profiles
            .into_iter()
            .map(|profile| resolve_scene_graph(&profile, &mut arenas))
            .collect::<Result<Vec<_>, Report>>()?;

        let default_profile = profiles
            .iter()
            .position(|p| p.name == kdl_config.default_profile)
            .map(ProfileId)
            .ok_or_else(|| {
                miette::miette!("default-profile {:?} not found", kdl_config.default_profile)
            })?;

        let default_scene = profiles[default_profile.0].default_scene;

        let compiled = Self {
            arenas,
            profiles,
            tearing: kdl_config.tearing,
            xwayland_satellite: kdl_config.xwayland_satellite,
        };
        let initial_state = RuntimeState {
            profile: default_profile,
            scene: default_scene,
        };

        Ok((compiled, initial_state))
    }

    fn profile(&self, id: ProfileId) -> &CompiledProfile {
        &self.profiles[id.0]
    }

    fn scene(&self, state: RuntimeState) -> &FlattenedScene {
        self.profile(state.profile).scene(state.scene)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RuntimeState {
    profile: ProfileId,
    scene: SceneId,
}

#[derive(Clone, Copy, Debug)]
enum Input {
    Action { id: ActionId, keystate: Keystate },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct EffectiveCursor {
    theme: Option<Arc<String>>,
    icon: Option<Arc<String>>,
    size: Option<u32>,
}

impl From<&EffectiveCursor> for CursorConfig {
    fn from(value: &EffectiveCursor) -> Self {
        Self {
            theme: value.theme.as_deref().cloned(),
            icon: value.icon.as_deref().cloned(),
            size: value.size,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EffectiveSnapshot {
    tearing: bool,
    resolution: Option<Resolution>,
    background: HexColor,
    cursor: EffectiveCursor,
    actions: BTreeSet<ActionId>,
    remaps: BTreeSet<RemapId>,
    mirrors: BTreeSet<MirrorId>,
    images: BTreeSet<ImageId>,
    sensitivity: Sensitivity,
    matched_windows: BTreeMap<WindowId, WindowRuleId>,
}

fn project(
    compiled: &CompiledConfig,
    state: RuntimeState,
    windows: &BTreeMap<WindowId, WindowInfo>,
) -> EffectiveSnapshot {
    let scene = compiled.scene(state);
    let matched_windows = windows
        .iter()
        .filter_map(|(&id, info)| {
            match_window_in_scene(&compiled.arenas, scene, info).map(|rule_id| (id, rule_id))
        })
        .collect();

    EffectiveSnapshot {
        tearing: compiled.tearing,
        resolution: scene.resolution.clone(),
        background: scene.theme.background.unwrap_or_default(),
        cursor: EffectiveCursor {
            theme: scene.theme.cursor_theme.clone(),
            icon: scene.theme.cursor_icon.clone(),
            size: scene.theme.cursor_size,
        },
        actions: scene.actions.clone(),
        remaps: scene.remaps.clone(),
        mirrors: scene.mirrors.clone(),
        images: scene.images.clone(),
        sensitivity: scene.input.sensitivity.clone(),
        matched_windows,
    }
}

fn reduce(
    compiled: &CompiledConfig,
    mut state: RuntimeState,
    input: Input,
) -> Result<(RuntimeState, Disposition)> {
    match input {
        Input::Action { id, keystate } => {
            let profile = compiled.profile(state.profile);
            let scene = profile.scene(state.scene);

            if !scene.actions.contains(&id) {
                return Ok((state, Disposition::PassThrough));
            }

            let Some(action) = compiled.arenas.action(id) else {
                return Ok((state, Disposition::PassThrough));
            };

            // only run action on pressed
            if keystate == Keystate::Released {
                return Ok((state, Disposition::Consume));
            }

            if let Some(ref target_name) = action.bind.toggle_scene {
                let target = profile.scene_id(target_name).ok_or_else(|| {
                    miette::miette!(
                        "attempt to switch to scene {target_name:?} which does not exist in profile {:?}",
                        profile.name
                    )
                })?;

                // toggle_scene to the current scene, so switch back to the scene the binding was
                // created in
                state.scene = if state.scene == target {
                    action.defined_in
                } else {
                    target
                };
            }

            Ok((state, Disposition::Consume))
        }
    }
}

fn diff(
    arenas: &EntityArenas,
    prev: Option<&EffectiveSnapshot>,
    next: &EffectiveSnapshot,
) -> Vec<ConfigEvent> {
    let mut events = Vec::new();

    if let Some(prev) = prev {
        if prev.tearing != next.tearing {
            events.push(ConfigEvent::Tearing(next.tearing));
        }

        if prev.resolution != next.resolution {
            events.push(ConfigEvent::Resolution(
                next.resolution.as_ref().map(|r| (r.0, r.1)),
            ));
        }

        if prev.background != next.background {
            events.push(ConfigEvent::Background(to_wit_rgb(next.background)));
        }

        if prev.cursor != next.cursor {
            events.push(ConfigEvent::Cursor(CursorConfig::from(&next.cursor)));
        }

        if prev.sensitivity != next.sensitivity {
            events.push(ConfigEvent::Sensitivity(types::Sensitivity {
                value: *next.sensitivity.value.0,
            }));
        }

        // Emit removals before additions so replacing a binding/remap on the same key never
        // collides with the previous entry on the host.
        for &id in prev.actions.difference(&next.actions) {
            events.push(ConfigEvent::Action(ActionEvent::Removed(id.0)));
        }
        for &id in next.actions.difference(&prev.actions) {
            events.push(ConfigEvent::Action(ActionEvent::Added(
                arenas.wit_binding(id),
            )));
        }

        for &id in prev.remaps.difference(&next.remaps) {
            events.push(ConfigEvent::Remap(RemapEvent::Removed(id.0)));
        }
        for &id in next.remaps.difference(&prev.remaps) {
            events.push(ConfigEvent::Remap(RemapEvent::Added(
                arenas.wit_remap_entry(id),
            )));
        }

        for &id in prev.mirrors.difference(&next.mirrors) {
            events.push(ConfigEvent::Mirror(MirrorEvent::Removed(id.0)));
        }
        for &id in next.mirrors.difference(&prev.mirrors) {
            events.push(ConfigEvent::Mirror(MirrorEvent::Added(
                arenas.wit_mirror_entry(id),
            )));
        }

        for &id in prev.images.difference(&next.images) {
            events.push(ConfigEvent::Image(ImageEvent::Removed(id.0)));
        }
        for &id in next.images.difference(&prev.images) {
            events.push(ConfigEvent::Image(ImageEvent::Added(
                arenas.wit_image_entry(id),
            )));
        }
    } else {
        events.push(ConfigEvent::Tearing(next.tearing));
        events.push(ConfigEvent::Resolution(
            next.resolution.as_ref().map(|r| (r.0, r.1)),
        ));
        events.push(ConfigEvent::Background(to_wit_rgb(next.background)));
        events.push(ConfigEvent::Cursor(CursorConfig::from(&next.cursor)));
        events.push(ConfigEvent::Sensitivity(types::Sensitivity {
            value: *next.sensitivity.value.0,
        }));

        for &id in &next.actions {
            events.push(ConfigEvent::Action(ActionEvent::Added(
                arenas.wit_binding(id),
            )));
        }
        for &id in &next.remaps {
            events.push(ConfigEvent::Remap(RemapEvent::Added(
                arenas.wit_remap_entry(id),
            )));
        }
        for &id in &next.mirrors {
            events.push(ConfigEvent::Mirror(MirrorEvent::Added(
                arenas.wit_mirror_entry(id),
            )));
        }
        for &id in &next.images {
            events.push(ConfigEvent::Image(ImageEvent::Added(
                arenas.wit_image_entry(id),
            )));
        }
    }

    diff_matched_windows(
        arenas,
        prev.map(|p| &p.matched_windows),
        &next.matched_windows,
        &mut events,
    );

    events
}

fn diff_matched_windows(
    arenas: &EntityArenas,
    prev: Option<&BTreeMap<WindowId, WindowRuleId>>,
    next: &BTreeMap<WindowId, WindowRuleId>,
    events: &mut Vec<ConfigEvent>,
) {
    if let Some(prev) = prev {
        for (&id, &prev_rule_id) in prev {
            match next.get(&id) {
                Some(&next_rule_id) if next_rule_id == prev_rule_id => {}
                Some(&next_rule_id) => {
                    events.push(ConfigEvent::Window(WindowEvent::Set(rule_window_entry(
                        id,
                        arenas.window_rule(next_rule_id),
                    ))));
                }
                None => {
                    events.push(ConfigEvent::Window(WindowEvent::Set(default_window_entry(
                        id,
                    ))));
                }
            }
        }
        for (&id, &next_rule_id) in next {
            if !prev.contains_key(&id) {
                events.push(ConfigEvent::Window(WindowEvent::Set(rule_window_entry(
                    id,
                    arenas.window_rule(next_rule_id),
                ))));
            }
        }
    } else {
        for (&id, &next_rule_id) in next {
            events.push(ConfigEvent::Window(WindowEvent::Set(rule_window_entry(
                id,
                arenas.window_rule(next_rule_id),
            ))));
        }
    }
}

fn format_emit_errors(events: &[ConfigEvent], errors: &[EmitError]) -> Report {
    let mut msg = String::from("host rejected config event batch:");
    for err in errors {
        let _ = write!(msg, "\n  [{}]: ", err.index);
        match &err.kind {
            EmitErrorKind::InvalidBinding(b) => {
                let _ = write!(msg, "invalid binding {b:?}");
            }
            EmitErrorKind::UnexpectedWildcard(b) => {
                let _ = write!(msg, "unexpected wildcard in binding {b:?}");
            }
            EmitErrorKind::InvalidPath(p) => {
                let _ = write!(msg, "invalid path {p:?}");
            }
            EmitErrorKind::UnknownId(id) => {
                let _ = write!(msg, "unknown id {id}");
            }
            EmitErrorKind::DuplicateId(id) => {
                let _ = write!(msg, "duplicate id {id}");
            }
            EmitErrorKind::InvalidResolution => {
                msg.push_str("invalid resolution");
            }
            EmitErrorKind::InvalidSensitivity => {
                msg.push_str("invalid sensitivity");
            }
            EmitErrorKind::InvalidOpacity => {
                msg.push_str("invalid opacity");
            }
        }
        if let Some(ev) = events.get(err.index as usize) {
            let _ = write!(msg, " (event: {ev:?})");
        }
    }

    miette::miette!("{msg}")
}

#[derive(Debug)]
pub struct Config {
    compiled: CompiledConfig,
    state: RuntimeState,
    last_emitted: Option<EffectiveSnapshot>,
    windows: BTreeMap<WindowId, WindowInfo>,
}

impl Config {
    pub fn new(kdl_config: KdlConfig) -> Result<Self> {
        let (compiled, state) = CompiledConfig::compile(kdl_config)?;

        log(&format!("{compiled:#?}"));

        Ok(Self {
            compiled,
            state,
            last_emitted: None,
            windows: BTreeMap::new(),
        })
    }

    pub fn init(&mut self) -> Result<Initial> {
        self.reconcile_and_emit(self.state)?;

        let bg = self.get_background();
        Ok(Initial {
            tearing: self.get_tearing(),
            cursor: self.get_cursor_config(),
            background: to_wit_rgb(bg),
            xwayland_satellite: self.compiled.xwayland_satellite.clone(),
        })
    }

    fn reconcile_and_emit(&mut self, next_state: RuntimeState) -> Result<()> {
        let next_snapshot = project(&self.compiled, next_state, &self.windows);
        let events = diff(
            &self.compiled.arenas,
            self.last_emitted.as_ref(),
            &next_snapshot,
        );

        if !events.is_empty() {
            host::emit(&events).map_err(|errs| format_emit_errors(&events, &errs))?;
        }

        // Only advance committed state if the host accepted the transaction
        self.state = next_state;
        self.last_emitted = Some(next_snapshot);

        Ok(())
    }

    pub fn action_callback(&mut self, id: BindingId, s: Keystate) -> Result<Disposition> {
        let action_id = ActionId(id);
        let (next_state, disposition) = reduce(
            &self.compiled,
            self.state,
            Input::Action {
                id: action_id,
                keystate: s,
            },
        )?;

        if matches!(disposition, Disposition::PassThrough) {
            log(&format!("suspicious action_callback, id {id:?} not found?"));
            return Ok(disposition);
        }

        if next_state != self.state {
            self.reconcile_and_emit(next_state)?;
        }

        Ok(disposition)
    }

    fn current_scene(&self) -> &FlattenedScene {
        self.compiled.scene(self.state)
    }

    pub fn get_remap_table(&self) -> Vec<RemapEntry> {
        self.current_scene()
            .remaps
            .iter()
            .map(|&id| self.compiled.arenas.wit_remap_entry(id))
            .collect()
    }

    pub fn get_resolution(&self) -> Option<Resolution> {
        self.current_scene().resolution.clone()
    }

    pub fn get_sensitivity(&self) -> Sensitivity {
        self.current_scene().input.sensitivity.clone()
    }

    pub fn get_images(&self) -> Vec<types::Image> {
        self.current_scene()
            .images
            .iter()
            .map(|&id| self.compiled.arenas.wit_image(id))
            .collect()
    }

    pub fn get_actions(&self) -> Vec<Binding> {
        self.current_scene()
            .actions
            .iter()
            .map(|&id| self.compiled.arenas.wit_binding(id))
            .collect()
    }

    pub fn get_cursor_config(&self) -> CursorConfig {
        let scene = self.current_scene();

        CursorConfig {
            theme: scene.theme.cursor_theme.as_deref().cloned(),
            icon: scene.theme.cursor_icon.as_deref().cloned(),
            size: scene.theme.cursor_size,
        }
    }

    pub fn get_background(&self) -> HexColor {
        self.current_scene().theme.background.unwrap_or_default()
    }

    pub fn get_mirrors(&self) -> Vec<types::Mirror> {
        self.current_scene()
            .mirrors
            .iter()
            .map(|&id| self.compiled.arenas.wit_mirror(id))
            .collect()
    }

    pub const fn get_tearing(&self) -> bool {
        self.compiled.tearing
    }

    pub fn window_opened(&mut self, id: WindowId, info: WindowInfo) {
        let rule_id = match_window_in_scene(&self.compiled.arenas, self.current_scene(), &info);
        self.windows.insert(id, info);

        let Some(rule_id) = rule_id else {
            if let Some(last) = self.last_emitted.as_mut() {
                last.matched_windows.remove(&id);
            }
            return;
        };

        let entry = rule_window_entry(id, self.compiled.arenas.window_rule(rule_id));
        if let Err(errors) = host::emit(&[ConfigEvent::Window(WindowEvent::Set(entry))]) {
            log(&format!("add initial window config {id}: {errors:?}"));
            return;
        }

        if let Some(last) = self.last_emitted.as_mut() {
            last.matched_windows.insert(id, rule_id);
        }
    }

    pub fn window_updated(&mut self, id: WindowId, info: WindowInfo) {
        log(&format!("updated {id:?}, {info:?}"));

        let next_rule = match_window_in_scene(&self.compiled.arenas, self.current_scene(), &info);
        self.windows.insert(id, info);

        let prev_rule = self
            .last_emitted
            .as_ref()
            .and_then(|last| last.matched_windows.get(&id).copied());

        let entry = match (prev_rule, next_rule) {
            (Some(prev_id), Some(next_id)) if prev_id == next_id => return,
            (_, Some(next_id)) => Some(rule_window_entry(
                id,
                self.compiled.arenas.window_rule(next_id),
            )),
            (Some(_), None) => Some(default_window_entry(id)),
            (None, None) => None,
        };

        if let Some(entry) = entry
            && let Err(errors) = host::emit(&[ConfigEvent::Window(WindowEvent::Set(entry))])
        {
            log(&format!("failed to update window {id}: {errors:?}"));
            return;
        }

        if let Some(last) = self.last_emitted.as_mut() {
            match next_rule {
                Some(next_id) => {
                    last.matched_windows.insert(id, next_id);
                }
                None => {
                    last.matched_windows.remove(&id);
                }
            }
        }
    }

    pub fn window_closed(&mut self, id: WindowId) {
        self.windows.remove(&id);

        if let Some(last) = self.last_emitted.as_mut() {
            last.matched_windows.remove(&id);
        }
    }
}

fn match_window_in_scene(
    arenas: &EntityArenas,
    scene: &FlattenedScene,
    info: &WindowInfo,
) -> Option<WindowRuleId> {
    scene.window_rules.iter().copied().find(|&id| {
        arenas
            .window_rule(id)
            .applies(info.app_id.as_deref(), info.title.as_deref())
    })
}

fn window_anchor(rule: &WindowRule) -> types::Anchor {
    rule.anchor.as_ref().map_or(types::Anchor::Free, |anchor| {
        types::Anchor::Anchored((
            anchor.position.into(),
            (anchor.x.unwrap_or(0), anchor.y.unwrap_or(0)),
        ))
    })
}

#[expect(clippy::cast_possible_truncation)]
fn rule_window_entry(id: WindowId, rule: &WindowRule) -> WindowEntry {
    WindowEntry {
        id,
        opacity: *rule.opacity.0 as f32,
        visible: !rule.hide,
        anchor: window_anchor(rule),
    }
}

const fn default_window_entry(id: WindowId) -> WindowEntry {
    WindowEntry {
        id,
        opacity: 1.0,
        visible: true,
        anchor: types::Anchor::Free,
    }
}

fn field_matches(re: Option<&Pattern>, value: Option<&str>) -> bool {
    match re {
        None => true,
        Some(Pattern(re)) => value.is_some_and(|v| re.is_match(v)),
    }
}

impl WindowMatch {
    fn is_match(&self, app_id: Option<&str>, title: Option<&str>) -> bool {
        field_matches(self.app_id.as_ref(), app_id) && field_matches(self.title.as_ref(), title)
    }
}

impl WindowRule {
    fn applies(&self, app_id: Option<&str>, title: Option<&str>) -> bool {
        self.matches.is_empty() || self.matches.iter().any(|m| m.is_match(app_id, title))
    }
}

const fn to_wit_dim(d: &Dimensions) -> types::MirrorDim {
    types::MirrorDim {
        x: d.x,
        y: d.y,
        w: d.w,
        h: d.h,
    }
}

const fn to_wit_rgb(c: HexColor) -> Rgb {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

#[derive(Default, Debug)]
struct FlattenedInput {
    layout: Option<Arc<String>>,
    repeat_rate: Option<i32>,
    repeat_delay: Option<i32>,
    sensitivity: Sensitivity,
}

#[derive(Default, Debug)]
struct FlattenedTheme {
    background: Option<HexColor>,
    cursor_theme: Option<Arc<String>>,
    cursor_icon: Option<Arc<String>>,
    cursor_size: Option<u32>,
}

#[derive(Default, Debug)]
struct FlattenedScene {
    resolution: Option<Resolution>,
    input: FlattenedInput,
    theme: FlattenedTheme,
    actions_by_key: HashMap<(Arc<String>, Gamestate), ActionId>,
    actions: BTreeSet<ActionId>,
    remaps: BTreeSet<RemapId>,
    mirrors: BTreeSet<MirrorId>,
    images: BTreeSet<ImageId>,
    window_rules: Vec<WindowRuleId>,
}

impl FlattenedScene {
    fn new<'a>(
        lower: impl IntoIterator<Item = &'a Self>,
        scene_id: SceneId,
        s: &Scene,
        arenas: &mut EntityArenas,
    ) -> Self {
        let mut value = Self::default();
        let mut parent_window_rules = Vec::new();

        for parent in lower {
            if let Some(v) = parent.theme.background {
                value.theme.background = Some(v);
            }
            if let Some(ref v) = parent.theme.cursor_theme {
                value.theme.cursor_theme = Some(Arc::clone(v));
            }
            if let Some(ref v) = parent.theme.cursor_icon {
                value.theme.cursor_icon = Some(Arc::clone(v));
            }
            if let Some(v) = parent.theme.cursor_size {
                value.theme.cursor_size = Some(v);
            }
            if let Some(ref v) = parent.input.layout {
                value.input.layout = Some(Arc::clone(v));
            }
            if let Some(v) = parent.input.repeat_rate {
                value.input.repeat_rate = Some(v);
            }
            if let Some(v) = parent.input.repeat_delay {
                value.input.repeat_delay = Some(v);
            }
            if let Some(ref v) = parent.resolution {
                value.resolution = Some(v.clone());
            }

            value.input.sensitivity = parent.input.sensitivity.clone();
            value
                .actions_by_key
                .extend(parent.actions_by_key.iter().map(|(k, &v)| (k.clone(), v)));
            value.remaps.extend(parent.remaps.iter().copied());
            value.mirrors.extend(parent.mirrors.iter().copied());
            value.images.extend(parent.images.iter().copied());
            parent_window_rules.push(parent.window_rules.as_slice());
        }

        if let Some(ref theme) = s.theme {
            if let Some(v) = theme.background {
                value.theme.background = Some(v);
            }
            if let Some(ref v) = theme.cursor_theme {
                value.theme.cursor_theme = Some(Arc::clone(v));
            }
            if let Some(ref v) = theme.cursor_icon {
                value.theme.cursor_icon = Some(Arc::clone(v));
            }
            if let Some(v) = theme.cursor_size {
                value.theme.cursor_size = Some(v);
            }
        }

        if let Some(ref v) = s.input.layout {
            value.input.layout = Some(Arc::clone(v));
        }
        if let Some(v) = s.input.repeat_rate {
            value.input.repeat_rate = Some(v);
        }
        if let Some(v) = s.input.repeat_delay {
            value.input.repeat_delay = Some(v);
        }
        if let Some(ref v) = s.input.sensitivity {
            value.input.sensitivity = v.clone();
        }

        if let Some(ref v) = s.resolution {
            value.resolution = Some(v.clone());
        }

        for bind in &s.actions {
            let id = arenas.alloc_action(Arc::clone(bind), scene_id);
            value
                .actions_by_key
                .insert((Arc::clone(&bind.key), bind.when), id);
        }
        value.actions = value.actions_by_key.values().copied().collect();

        for remap in &s.remaps {
            value.remaps.insert(arenas.alloc_remap(Arc::clone(remap)));
        }
        for mirror in &s.mirrors {
            value
                .mirrors
                .insert(arenas.alloc_mirror(Arc::clone(mirror)));
        }
        for image in &s.images {
            value.images.insert(arenas.alloc_image(Arc::clone(image)));
        }
        for rule in &s.window_rule {
            value
                .window_rules
                .push(arenas.alloc_window_rule(Arc::clone(rule)));
        }
        for parent_rules in parent_window_rules.into_iter().rev() {
            value.window_rules.extend_from_slice(parent_rules);
        }

        value
    }
}

fn resolve_scene_graph(profile: &Profile, arenas: &mut EntityArenas) -> Result<CompiledProfile> {
    let mut scene_names = HashMap::with_capacity(profile.scenes.len());
    // edge weight represents the order of scene extension so later extensions have a higher weight
    let mut digraph = DiGraph::<SceneId, usize>::new();
    let mut node_indexes: Vec<NodeIndex> = Vec::with_capacity(profile.scenes.len());

    for (idx, scene) in profile.scenes.iter().enumerate() {
        let scene_id = SceneId(idx);
        if scene_names
            .insert(Arc::clone(&scene.name), scene_id)
            .is_some()
        {
            return Err(miette::miette!(
                "duplicate scene {:?} in profile {:?}",
                scene.name,
                profile.name
            ));
        }
        node_indexes.push(digraph.add_node(scene_id));
    }

    let default_scene = scene_names
        .get(&profile.default_scene)
        .copied()
        .ok_or_else(|| {
            miette::miette!(
                "default-scene {:?} not found in profile {:?}",
                profile.default_scene,
                profile.name
            )
        })?;

    for (idx, scene) in profile.scenes.iter().enumerate() {
        let index = node_indexes[idx];

        for (weight, extension) in scene.extends.iter().enumerate() {
            let Some(&extends_id) = scene_names.get(extension) else {
                return Err(miette::miette!(
                    "scene {:?} extends unknown scene {:?} in profile {:?}",
                    scene.name,
                    extension,
                    profile.name
                ));
            };

            digraph.add_edge(node_indexes[extends_id.0], index, weight);
        }
    }

    let sorted = toposort(&digraph, None).map_err(|cycle| {
        let scene_id = digraph[cycle.node_id()];
        miette::miette!(
            help = "A cycle means that a scene depends on itself. You should check your `extend` keywords.",
            "in profile {:?} there is a dependency cycle involving scene {:?}",
            profile.name,
            profile.scenes[scene_id.0].name
        )
    })?;

    let mut flattened: Vec<Option<FlattenedScene>> =
        (0..profile.scenes.len()).map(|_| None).collect();

    for node_index in sorted {
        let mut incoming = digraph
            .edges_directed(node_index, Direction::Incoming)
            .map(|e| (digraph[e.source()], *e.weight()))
            .collect::<Vec<_>>();

        // order extensions by weight, later higher
        incoming.sort_by_key(|(_, weight)| *weight);

        let scene_id = digraph[node_index];
        let scene = &profile.scenes[scene_id.0];

        let resolved = FlattenedScene::new(
            incoming
                .iter()
                .map(|(parent_id, _)| flattened[parent_id.0].as_ref().expect("toposort order")),
            scene_id,
            scene,
            arenas,
        );

        flattened[scene_id.0] = Some(resolved);
    }

    let scenes = flattened
        .into_iter()
        .map(|scene| scene.expect("toposort visits every scene"))
        .collect();

    Ok(CompiledProfile {
        name: Arc::clone(&profile.name),
        default_scene,
        scene_names,
        scenes,
    })
}
