use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use hex_color::HexColor;
use petgraph::{
    Direction,
    algo::toposort,
    graph::{DiGraph, NodeIndex},
    visit::EdgeRef,
};
use rgb::Rgb;
use smithay::utils::{Physical, Scale, Size};
use tracing::info;

use crate::{
    schema::{
        Bind, Gamestate, Image as SchemaImage, KdlConfig, Mirror as SchemaMirror, Pattern, Profile,
        Remap, Resolution, Scene, Sensitivity, Theme, WindowMatch, WindowRule,
    },
    types::{
        Anchor, BindingId, ConfigError, CursorConfig, Disposition, Image, Initial, Keystate,
        Mirror, RepeatValues, WindowId, WindowInfo, WindowState,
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
    mirrors: Vec<Arc<SchemaMirror>>,
    images: Vec<Arc<SchemaImage>>,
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

    fn alloc_mirror(&mut self, mirror: Arc<SchemaMirror>) -> MirrorId {
        let id = u32::try_from(self.mirrors.len()).expect("more mirrors than fit in a `u32`");
        self.mirrors.push(mirror);
        MirrorId(id)
    }

    fn alloc_image(&mut self, image: Arc<SchemaImage>) -> ImageId {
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

    fn mirror(&self, id: MirrorId) -> &SchemaMirror {
        &self.mirrors[id.0 as usize]
    }

    fn image(&self, id: ImageId) -> &SchemaImage {
        &self.images[id.0 as usize]
    }

    fn window_rule(&self, id: WindowRuleId) -> &WindowRule {
        &self.window_rules[id.0 as usize]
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
    fn compile(
        kdl_config: KdlConfig,
        config_dir: &Path,
    ) -> Result<(Self, RuntimeState), ConfigError> {
        let mut arenas = EntityArenas::default();

        let profiles = kdl_config
            .profiles
            .into_iter()
            .map(|profile| resolve_scene_graph(&profile, &mut arenas, config_dir))
            .collect::<Result<Vec<_>, _>>()?;

        let default_profile = profiles
            .iter()
            .position(|p| p.name == kdl_config.default_profile)
            .map(ProfileId)
            .ok_or_else(|| {
                ConfigError::DefaultProfileNotFound(kdl_config.default_profile.to_string())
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

fn reduce(
    compiled: &CompiledConfig,
    mut state: RuntimeState,
    input: Input,
) -> Result<(RuntimeState, Disposition), ConfigError> {
    match input {
        Input::Action { id, keystate } => {
            let profile = compiled.profile(state.profile);
            let scene = profile.scene(state.scene);

            if !scene.action_ids.contains(&id) {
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
                    ConfigError::SwitchToNonexistentScene(
                        target_name.to_string(),
                        profile.name.to_string(),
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

#[derive(Debug)]
pub struct Config {
    compiled: CompiledConfig,
    state: RuntimeState,
    windows: BTreeMap<WindowId, WindowInfo>,
    window_states: HashMap<WindowId, WindowState>,
}

impl Config {
    pub fn new(kdl_config: KdlConfig, config_dir: &Path) -> Result<Self, ConfigError> {
        let (compiled, state) = CompiledConfig::compile(kdl_config, config_dir)?;

        info!("{compiled:#?}");

        Ok(Self {
            compiled,
            state,
            windows: BTreeMap::new(),
            window_states: HashMap::new(),
        })
    }

    pub fn init(&self) -> Initial {
        Initial {
            tearing: self.get_tearing(),
            cursor: self.get_cursor_config(),
            background: self.get_background(),
            xwayland_satellite: self.compiled.xwayland_satellite.clone(),
            repeat_values: self.get_repeat_values(),
        }
    }

    /// Processes an action callback, returning `(disposition, scene_changed)`.
    pub fn action_callback(
        &mut self,
        id: BindingId,
        s: Keystate,
    ) -> Result<(Disposition, bool), ConfigError> {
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
            info!("suspicious action_callback, id {id:?} not found?");
            return Ok((disposition, false));
        }

        if next_state != self.state {
            self.state = next_state;
            self.recompute_window_states();
            return Ok((disposition, true));
        }

        Ok((disposition, false))
    }

    fn recompute_window_states(&mut self) {
        let scene = self.compiled.scene(self.state);
        for (&id, info) in &self.windows {
            let next_state = compute_window_state(&self.compiled.arenas, scene, info);
            self.window_states.insert(id, next_state);
        }
    }

    fn current_scene(&self) -> &FlattenedScene {
        self.compiled.scene(self.state)
    }

    pub fn get_remap_table(&self) -> &[(String, String)] {
        &self.current_scene().remaps
    }

    pub fn get_resolution(&self) -> Option<Size<i32, Physical>> {
        self.current_scene().resolution
    }

    pub fn get_sensitivity(&self) -> Scale<f64> {
        self.current_scene().sensitivity
    }

    pub fn get_images(&self) -> &[Image] {
        &self.current_scene().images
    }

    pub fn get_actions(&self) -> &[(BindingId, String)] {
        &self.current_scene().actions
    }

    pub fn get_cursor_config(&self) -> CursorConfig {
        self.current_scene().cursor.clone()
    }

    pub fn get_background(&self) -> Rgb<u8> {
        self.current_scene().background
    }

    pub fn get_mirrors(&self) -> &[Mirror] {
        &self.current_scene().mirrors
    }

    pub const fn get_tearing(&self) -> bool {
        self.compiled.tearing
    }

    pub const fn get_windows(&self) -> &HashMap<WindowId, WindowState> {
        &self.window_states
    }

    pub fn window_opened(&mut self, id: WindowId, info: WindowInfo) -> bool {
        let next_state = compute_window_state(&self.compiled.arenas, self.current_scene(), &info);
        self.windows.insert(id, info);
        self.window_states.insert(id, next_state.clone());
        next_state != WindowState::default()
    }

    pub fn window_updated(&mut self, id: WindowId, info: WindowInfo) -> bool {
        info!("updated {id:?}, {info:?}");

        if !self.windows.contains_key(&id) {
            return false;
        }

        let next_state = compute_window_state(&self.compiled.arenas, self.current_scene(), &info);
        self.windows.insert(id, info);

        let prev_state = self.window_states.insert(id, next_state.clone());
        prev_state.as_ref() != Some(&next_state)
    }

    pub fn window_closed(&mut self, id: WindowId) -> bool {
        self.windows.remove(&id);
        self.window_states.remove(&id).is_some()
    }

    pub fn all_action_keys(&self) -> impl Iterator<Item = &str> {
        self.compiled
            .arenas
            .actions
            .iter()
            .map(|a| a.bind.key.as_str())
    }

    pub fn all_remaps_keys(&self) -> impl Iterator<Item = (&str, &str)> {
        self.compiled
            .arenas
            .remaps
            .iter()
            .map(|r| (r.original.as_str(), r.remapped.as_str()))
    }

    /// returns the repeat delay and repeat rate
    pub fn get_repeat_values(&self) -> RepeatValues {
        RepeatValues {
            rate: self.current_scene().raw_input.repeat_rate,
            delay: self.current_scene().raw_input.repeat_delay,
        }
    }
}

fn compute_window_state(
    arenas: &EntityArenas,
    scene: &FlattenedScene,
    info: &WindowInfo,
) -> WindowState {
    match_window_in_scene(arenas, scene, info).map_or_else(WindowState::default, |rule_id| {
        rule_window_state(arenas.window_rule(rule_id))
    })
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

fn window_anchor(rule: &WindowRule) -> Anchor {
    rule.anchor.as_ref().map_or(Anchor::Free, |anchor| {
        Anchor::Anchored(
            anchor.position.into(),
            (anchor.x.unwrap_or(0), anchor.y.unwrap_or(0)),
        )
    })
}

#[expect(clippy::cast_possible_truncation)]
fn rule_window_state(rule: &WindowRule) -> WindowState {
    WindowState {
        opacity: *rule.opacity.0 as f32,
        visible: !rule.hide,
        anchor: window_anchor(rule),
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

const fn to_rgb(c: HexColor) -> Rgb<u8> {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

fn resolve_image_path(path: &Path, config_dir: &Path) -> PathBuf {
    if path.is_relative() {
        config_dir.join(path)
    } else {
        path.to_path_buf()
    }
}

fn validate_resolution(res: &Resolution) -> Result<Size<i32, Physical>, ConfigError> {
    let (Ok(w), Ok(h)) = (i32::try_from(res.0), i32::try_from(res.1)) else {
        return Err(ConfigError::InvalidResolution(res.0, res.1));
    };
    if w == 0 || h == 0 {
        return Err(ConfigError::InvalidResolution(res.0, res.1));
    }
    Ok(Size::new(w, h))
}

fn validate_sensitivity(s: &Sensitivity) -> Result<Scale<f64>, ConfigError> {
    let v = *s.value.0;
    if !v.is_finite() || v <= 0.0 {
        return Err(ConfigError::InvalidSensitivity(v));
    }
    Ok(Scale::from(v))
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

#[derive(Debug)]
struct FlattenedScene {
    raw_resolution: Option<Resolution>,
    raw_input: FlattenedInput,
    raw_theme: FlattenedTheme,
    actions_by_key: HashMap<(Arc<String>, Gamestate), ActionId>,
    action_ids: BTreeSet<ActionId>,
    remap_ids: BTreeSet<RemapId>,
    mirror_ids: BTreeSet<MirrorId>,
    image_ids: BTreeSet<ImageId>,
    window_rules: Vec<WindowRuleId>,

    // precomputed, ready-to-use host state for this scene
    resolution: Option<Size<i32, Physical>>,
    sensitivity: Scale<f64>,
    background: Rgb<u8>,
    cursor: CursorConfig,
    actions: Vec<(BindingId, String)>,
    remaps: Vec<(String, String)>,
    mirrors: Vec<Mirror>,
    images: Vec<Image>,
}

impl FlattenedScene {
    fn new<'a>(
        lower: impl IntoIterator<Item = &'a Self>,
        scene_id: SceneId,
        s: &Scene,
        arenas: &mut EntityArenas,
        config_dir: &Path,
    ) -> Result<Self, ConfigError> {
        let mut raw_resolution = None;
        let mut raw_input = FlattenedInput::default();
        let mut raw_theme = FlattenedTheme::default();
        let mut actions_by_key = HashMap::new();
        let mut remap_ids = BTreeSet::new();
        let mut mirror_ids = BTreeSet::new();
        let mut image_ids = BTreeSet::new();
        let mut parent_window_rules = Vec::new();

        for parent in lower {
            inherit_parent(
                parent,
                &mut raw_theme,
                &mut raw_input,
                &mut raw_resolution,
                &mut actions_by_key,
                &mut remap_ids,
                &mut mirror_ids,
                &mut image_ids,
            );

            parent_window_rules.push(parent.window_rules.as_slice());
        }

        if let Some(ref theme) = s.theme {
            inherit_theme(theme, &mut raw_theme);
        }

        inherit_input(s, &mut raw_input)?;

        if let Some(ref v) = s.resolution {
            raw_resolution = Some(v.clone());
        }

        for bind in &s.actions {
            let id = arenas.alloc_action(Arc::clone(bind), scene_id);
            actions_by_key.insert((Arc::clone(&bind.key), bind.when), id);
        }
        let action_ids: BTreeSet<ActionId> = actions_by_key.values().copied().collect();

        for remap in &s.remaps {
            remap_ids.insert(arenas.alloc_remap(Arc::clone(remap)));
        }
        for mirror in &s.mirrors {
            mirror_ids.insert(arenas.alloc_mirror(Arc::clone(mirror)));
        }
        for image in &s.images {
            image_ids.insert(arenas.alloc_image(Arc::clone(image)));
        }

        let mut window_rules = Vec::new();
        for rule in &s.window_rule {
            let opacity = *rule.opacity.0;
            if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                return Err(ConfigError::InvalidOpacity(opacity));
            }
            window_rules.push(arenas.alloc_window_rule(Arc::clone(rule)));
        }
        for parent_rules in parent_window_rules.into_iter().rev() {
            window_rules.extend_from_slice(parent_rules);
        }

        let resolution = raw_resolution
            .as_ref()
            .map(validate_resolution)
            .transpose()?;
        let sensitivity = validate_sensitivity(&raw_input.sensitivity)?;
        let background = to_rgb(raw_theme.background.unwrap_or_default());
        let cursor = CursorConfig {
            theme: raw_theme.cursor_theme.as_deref().cloned(),
            icon: raw_theme.cursor_icon.as_deref().cloned(),
            size: raw_theme.cursor_size,
        };

        let (actions, remaps, mirrors, images) = collect_objects(
            arenas,
            &action_ids,
            &remap_ids,
            &mirror_ids,
            &image_ids,
            config_dir,
        )?;

        Ok(Self {
            raw_resolution,
            raw_input,
            raw_theme,
            actions_by_key,
            action_ids,
            remap_ids,
            mirror_ids,
            image_ids,
            window_rules,
            resolution,
            sensitivity,
            background,
            cursor,
            actions,
            remaps,
            mirrors,
            images,
        })
    }
}

fn resolve_scene_graph(
    profile: &Profile,
    arenas: &mut EntityArenas,
    config_dir: &Path,
) -> Result<CompiledProfile, ConfigError> {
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
            return Err(ConfigError::DuplicateScene(
                scene.name.to_string(),
                profile.name.to_string(),
            ));
        }
        node_indexes.push(digraph.add_node(scene_id));
    }

    let default_scene = scene_names
        .get(&profile.default_scene)
        .copied()
        .ok_or_else(|| {
            ConfigError::DefaultSceneNotFound(
                profile.default_scene.to_string(),
                profile.name.to_string(),
            )
        })?;

    for (idx, scene) in profile.scenes.iter().enumerate() {
        let index = node_indexes[idx];

        for (weight, extension) in scene.extends.iter().enumerate() {
            let Some(&extends_id) = scene_names.get(extension) else {
                return Err(ConfigError::ExtendsUnknownScene(
                    scene.name.to_string(),
                    extension.to_string(),
                    profile.name.to_string(),
                ));
            };

            digraph.add_edge(node_indexes[extends_id.0], index, weight);
        }
    }

    let sorted = toposort(&digraph, None).map_err(|cycle| {
        let scene_id = digraph[cycle.node_id()];
        ConfigError::SceneCycle(
            profile.name.to_string(),
            profile.scenes[scene_id.0].name.to_string(),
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
            config_dir,
        )?;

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

fn inherit_theme(theme: &Theme, raw_theme: &mut FlattenedTheme) {
    if let Some(v) = theme.background {
        raw_theme.background = Some(v);
    }
    if let Some(ref v) = theme.cursor_theme {
        raw_theme.cursor_theme = Some(Arc::clone(v));
    }
    if let Some(ref v) = theme.cursor_icon {
        raw_theme.cursor_icon = Some(Arc::clone(v));
    }
    if let Some(v) = theme.cursor_size {
        raw_theme.cursor_size = Some(v);
    }
}

fn inherit_input(s: &Scene, raw_input: &mut FlattenedInput) -> Result<(), ConfigError> {
    if let Some(ref v) = s.input.layout {
        raw_input.layout = Some(Arc::clone(v));
    }
    if let Some(v) = s.input.repeat_rate {
        raw_input.repeat_rate = Some(v.try_into()?);
    }
    if let Some(v) = s.input.repeat_delay {
        raw_input.repeat_delay = Some(v.try_into()?);
    }
    if let Some(ref v) = s.input.sensitivity {
        raw_input.sensitivity = v.clone();
    }

    Ok(())
}

#[expect(clippy::too_many_arguments)]
fn inherit_parent(
    parent: &FlattenedScene,
    raw_theme: &mut FlattenedTheme,
    raw_input: &mut FlattenedInput,
    raw_resolution: &mut Option<Resolution>,
    actions_by_key: &mut HashMap<(Arc<String>, Gamestate), ActionId>,
    remap_ids: &mut BTreeSet<RemapId>,
    mirror_ids: &mut BTreeSet<MirrorId>,
    image_ids: &mut BTreeSet<ImageId>,
) {
    if let Some(v) = parent.raw_theme.background {
        raw_theme.background = Some(v);
    }
    if let Some(ref v) = parent.raw_theme.cursor_theme {
        raw_theme.cursor_theme = Some(Arc::clone(v));
    }
    if let Some(ref v) = parent.raw_theme.cursor_icon {
        raw_theme.cursor_icon = Some(Arc::clone(v));
    }
    if let Some(v) = parent.raw_theme.cursor_size {
        raw_theme.cursor_size = Some(v);
    }
    if let Some(ref v) = parent.raw_input.layout {
        raw_input.layout = Some(Arc::clone(v));
    }
    if let Some(v) = parent.raw_input.repeat_rate {
        raw_input.repeat_rate = Some(v);
    }
    if let Some(v) = parent.raw_input.repeat_delay {
        raw_input.repeat_delay = Some(v);
    }
    if let Some(ref v) = parent.raw_resolution {
        *raw_resolution = Some(v.clone());
    }

    raw_input.sensitivity = parent.raw_input.sensitivity.clone();
    actions_by_key.extend(parent.actions_by_key.iter().map(|(k, &v)| (k.clone(), v)));
    remap_ids.extend(parent.remap_ids.iter().copied());
    mirror_ids.extend(parent.mirror_ids.iter().copied());
    image_ids.extend(parent.image_ids.iter().copied());
}

#[expect(clippy::type_complexity)]
fn collect_objects(
    arenas: &EntityArenas,
    action_ids: &BTreeSet<ActionId>,
    remap_ids: &BTreeSet<RemapId>,
    mirror_ids: &BTreeSet<MirrorId>,
    image_ids: &BTreeSet<ImageId>,
    config_dir: &Path,
) -> Result<
    (
        Vec<(u32, String)>,
        Vec<(String, String)>,
        Vec<Mirror>,
        Vec<Image>,
    ),
    ConfigError,
> {
    let actions = action_ids
        .iter()
        .map(|&id| {
            let def = &arenas.actions[id.0 as usize];
            (id.0, def.bind.key.to_string())
        })
        .collect();

    let remaps = remap_ids
        .iter()
        .map(|&id| {
            let r = arenas.remap(id);
            (r.original.clone(), r.remapped.clone())
        })
        .collect();

    let mirrors = mirror_ids
        .iter()
        .map(|&id| {
            let m = arenas.mirror(id);
            Mirror {
                src: m.src.into(),
                dst: m.dst.into(),
            }
        })
        .collect();

    let images = image_ids
        .iter()
        .map(|&id| {
            let img = arenas.image(id);
            Ok(Image {
                path: resolve_image_path(&img.path, config_dir),
                dst: img.dst.try_into()?,
            })
        })
        .collect::<Result<_, ConfigError>>()?;

    Ok((actions, remaps, mirrors, images))
}
