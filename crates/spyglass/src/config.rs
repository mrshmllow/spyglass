use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::{fmt::Display, path::PathBuf, sync::Mutex};

use miette::{Context, IntoDiagnostic, LabeledSpan, NamedSource, SourceCode};
use rgb::Rgb;
use send_wrapper::SendWrapper;
use smithay::utils::{Physical, Point, Rectangle, Scale, Size};
use tracing::{info, instrument};
use wasmtime::Precompiled;
use wasmtime::component::{HasSelf, ResourceAny};
use wasmtime::{
    Engine, Store,
    component::{Component, Linker},
};
use wasmtime_wasi::{FsPerms, ResourceTable, WasiCtx, WasiCtxView, WasiView};

use crate::compositor::app::{Image, Mirror};
use crate::config::spyglass::config::host::{
    ActionEvent, Anchor, ConfigEvent, EmitError, EmitErrorKind, ImageEvent, MirrorEvent,
    RemapEvent, WindowEvent,
};
use crate::config::spyglass::config::types::{
    CursorConfig, Diagnostic, DiagnosticTree, Disposition, Initial, MirrorDim,
    Severity, Window, WindowInfo,
};
use crate::xkb_state::{Modifiers, PlainBinding, WildCardBinding};
use crate::{cli::ConfigPlugin, error::SpyglassError, xkb_state::XkbState};

static BUILTIN_KDL_CWASM: &[u8] = include_bytes!(env!("SPYGLASS_KDL_CWASM"));
const WASM_LOCAL_CONFIG_PATH: &str = "/config";

wasmtime::component::bindgen!({
    world: "backend",
    path: "../../wit",
});

/// a collection of bindings -> V, internally split into wildcard bindings and non-wildcard bindings
/// for a faster lookup
#[derive(Clone)]
pub struct Bindings<V> {
    exact: HashMap<PlainBinding, V>,
    wildcard: HashMap<u32, BTreeMap<Modifiers, V>>,
}

pub struct ConfigEngine {
    store: Store<ConfigEngineState>,
    engine: ResourceAny,
    bindings: Backend,
    pub host_config_path: PathBuf,
    pub(crate) xkb_state: Rc<Mutex<XkbState>>,
}

struct ConfigEngineState {
    ctx: WasiCtx,
    table: ResourceTable,

    pub host_config_path: PathBuf,

    pub current: CurrentConfig,
    pub xkb_state: SendWrapper<Rc<Mutex<XkbState>>>,

    live_windows: HashSet<u32>,
    dirty: bool,
}

#[derive(Clone)]
pub struct CurrentConfig {
    pub resolution: Option<Size<i32, Physical>>,
    pub background: Rgb<u8>,
    pub cursor_config: CursorConfig,
    pub tearing: bool,

    pub raw_actions: HashMap<u32, String>,
    pub raw_remaps: HashMap<u32, (String, String)>,

    pub action_ids: Bindings<u32>,

    // more specific sources match first, so "Shift-t" beats bare "t"
    // this is maintained by Modifiers's custom ord impl
    pub current_remaps: HashMap<u32, BTreeMap<Modifiers, PlainBinding>>,
    pub mirrors: HashMap<u32, crate::compositor::app::Mirror>,
    pub images: HashMap<u32, crate::compositor::app::Image>,

    pub sensitivity: Scale<f64>,

    pub windows: HashMap<u32, WindowState>,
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

#[derive(Clone, Debug)]
pub struct WindowState {
    pub visible: bool,
    pub opacity: f32,
    pub anchor: Anchor,
}

fn validate_opacity(opacity: f32) -> Result<f32, EmitErrorKind> {
    if opacity.is_finite() && (0.0..=1.0).contains(&opacity) {
        Ok(opacity)
    } else {
        Err(EmitErrorKind::InvalidOpacity)
    }
}

impl WasiView for ConfigEngineState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.ctx,
            table: &mut self.table,
        }
    }
}

impl spyglass::config::host::Host for ConfigEngineState {
    fn log(&mut self, msg: String) {
        info!("backend: {msg}");
    }

    fn emit(&mut self, events: Vec<ConfigEvent>) -> Result<(), Vec<EmitError>> {
        let mut transaction = self.current.clone();
        let mut errors = Vec::new();

        for (index, ev) in (0u32..).zip(events) {
            if let Err(kind) = self.handle_event(ev, &mut transaction) {
                errors.push(EmitError { index, kind });
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }

        self.current = transaction;
        self.dirty = true;

        Ok(())
    }
}

fn resolve_action(xkb: &XkbState, combo: &str) -> Result<Option<WildCardBinding>, EmitErrorKind> {
    if xkb.has_keymap() {
        xkb.deserialize_binding(combo)
            .map(|b| Some(b.into()))
            .map_err(|_| EmitErrorKind::InvalidBinding(combo.to_owned()))
    } else {
        XkbState::validate_binding_syntax(combo)
            .map(|_| None)
            .map_err(|_| EmitErrorKind::InvalidBinding(combo.to_owned()))
    }
}

fn resolve_plain_binding(
    xkb: &XkbState,
    combo: &str,
) -> Result<Option<PlainBinding>, EmitErrorKind> {
    if xkb.has_keymap() {
        let parsed = xkb
            .deserialize_binding(combo)
            .map_err(|_| EmitErrorKind::InvalidBinding(combo.to_owned()))?;
        PlainBinding::try_from(parsed)
            .map(Some)
            .map_err(|_| EmitErrorKind::UnexpectedWildcard(combo.to_owned()))
    } else {
        let is_wildcard = XkbState::validate_binding_syntax(combo)
            .map_err(|_| EmitErrorKind::InvalidBinding(combo.to_owned()))?;
        if is_wildcard {
            return Err(EmitErrorKind::UnexpectedWildcard(combo.to_owned()));
        }
        Ok(None)
    }
}

fn compile_actions(
    xkb: &XkbState,
    raw_actions: &HashMap<u32, String>,
) -> Result<Bindings<u32>, SpyglassError> {
    let mut bindings = Bindings {
        exact: HashMap::new(),
        wildcard: HashMap::new(),
    };

    for (&id, combo) in raw_actions {
        let key = xkb.deserialize_binding(combo)?;
        bindings.add(key.into(), id);
    }

    Ok(bindings)
}

fn compile_remaps(
    xkb: &XkbState,
    raw_remaps: &HashMap<u32, (String, String)>,
) -> Result<HashMap<u32, BTreeMap<Modifiers, PlainBinding>>, SpyglassError> {
    let mut remaps = HashMap::<u32, BTreeMap<Modifiers, PlainBinding>>::new();

    for (src, dst) in raw_remaps.values() {
        let src = PlainBinding::try_from(xkb.deserialize_binding(src)?)?;
        let dst = PlainBinding::try_from(xkb.deserialize_binding(dst)?)?;
        remaps
            .entry(src.evdev_key)
            .or_default()
            .insert(src.modifiers, dst);
    }

    Ok(remaps)
}

fn compile_remaps_for_emit(
    xkb: &XkbState,
    raw_remaps: &HashMap<u32, (String, String)>,
) -> Result<HashMap<u32, BTreeMap<Modifiers, PlainBinding>>, EmitErrorKind> {
    let mut remaps = HashMap::<u32, BTreeMap<Modifiers, PlainBinding>>::new();

    for (src, dst) in raw_remaps.values() {
        if let (Some(src), Some(dst)) = (
            resolve_plain_binding(xkb, src)?,
            resolve_plain_binding(xkb, dst)?,
        ) {
            remaps
                .entry(src.evdev_key)
                .or_default()
                .insert(src.modifiers, dst);
        }
    }

    Ok(remaps)
}

impl ConfigEngineState {
    fn handle_event(
        &self,
        ev: ConfigEvent,
        transaction: &mut CurrentConfig,
    ) -> Result<(), EmitErrorKind> {
        match ev {
            ConfigEvent::Resolution(resolution) => {
                transaction.resolution = match resolution {
                    None => None,
                    Some((w, h)) => {
                        let (Ok(w), Ok(h)) = (i32::try_from(w), i32::try_from(h)) else {
                            return Err(EmitErrorKind::InvalidResolution);
                        };
                        if w == 0 || h == 0 {
                            return Err(EmitErrorKind::InvalidResolution);
                        }
                        Some(Size::new(w, h))
                    }
                };
            }
            ConfigEvent::Background(rgb) => {
                transaction.background = rgb.into();
            }
            ConfigEvent::Cursor(cursor_config) => {
                transaction.cursor_config = cursor_config;
            }
            ConfigEvent::Tearing(tearing) => {
                transaction.tearing = tearing;
            }
            ConfigEvent::Action(ev) => self.handle_action_event(ev, transaction)?,
            ConfigEvent::Remap(ev) => self.handle_remap_event(ev, transaction)?,
            ConfigEvent::Mirror(ev) => Self::handle_mirror_event(ev, transaction)?,
            ConfigEvent::Image(ev) => self.handle_image_event(ev, transaction)?,
            ConfigEvent::Sensitivity(sensitivity) => {
                if !sensitivity.value.is_finite() || sensitivity.value <= 0.0 {
                    return Err(EmitErrorKind::InvalidSensitivity);
                }

                transaction.sensitivity = Scale::<f64>::from(sensitivity.value);
            }
            ConfigEvent::Window(ev) => self.handle_window_event(ev, transaction)?,
        }

        Ok(())
    }

    fn handle_action_event(
        &self,
        ev: ActionEvent,
        transaction: &mut CurrentConfig,
    ) -> Result<(), EmitErrorKind> {
        match ev {
            ActionEvent::Added(binding) => {
                if transaction.raw_actions.contains_key(&binding.id) {
                    return Err(EmitErrorKind::DuplicateId(binding.id));
                }

                let state = self.xkb_state.lock().unwrap();
                if let Some(key) = resolve_action(&state, &binding.combo)? {
                    transaction.action_ids.add(key, binding.id);
                }
                drop(state);

                transaction.raw_actions.insert(binding.id, binding.combo);
            }
            ActionEvent::Removed(id) => {
                if transaction.raw_actions.remove(&id).is_none() {
                    return Err(EmitErrorKind::UnknownId(id));
                }
                transaction.action_ids.remove(&id);
            }
            ActionEvent::Replaced(bindings) => {
                let state = self.xkb_state.lock().unwrap();
                let mut raw_actions = HashMap::with_capacity(bindings.len());
                let mut action_ids = Bindings {
                    exact: HashMap::new(),
                    wildcard: HashMap::new(),
                };

                for binding in bindings {
                    if raw_actions.contains_key(&binding.id) {
                        return Err(EmitErrorKind::DuplicateId(binding.id));
                    }
                    if let Some(key) = resolve_action(&state, &binding.combo)? {
                        action_ids.add(key, binding.id);
                    }
                    raw_actions.insert(binding.id, binding.combo);
                }
                drop(state);

                transaction.raw_actions = raw_actions;
                transaction.action_ids = action_ids;
            }
        }

        Ok(())
    }

    fn handle_remap_event(
        &self,
        ev: RemapEvent,
        transaction: &mut CurrentConfig,
    ) -> Result<(), EmitErrorKind> {
        match ev {
            RemapEvent::Added(added) => {
                if transaction.raw_remaps.contains_key(&added.id) {
                    return Err(EmitErrorKind::DuplicateId(added.id));
                }

                let state = self.xkb_state.lock().unwrap();
                let src = resolve_plain_binding(&state, &added.src)?;
                let dst = resolve_plain_binding(&state, &added.dst)?;
                drop(state);

                transaction
                    .raw_remaps
                    .insert(added.id, (added.src, added.dst));

                if let (Some(src), Some(dst)) = (src, dst) {
                    transaction
                        .current_remaps
                        .entry(src.evdev_key)
                        .or_default()
                        .insert(src.modifiers, dst);
                }
            }
            RemapEvent::Removed(id) => {
                if transaction.raw_remaps.remove(&id).is_none() {
                    return Err(EmitErrorKind::UnknownId(id));
                }

                let state = self.xkb_state.lock().unwrap();
                if state.has_keymap() {
                    transaction.current_remaps =
                        compile_remaps_for_emit(&state, &transaction.raw_remaps)?;
                }
            }
            RemapEvent::Replaced(remaps) => {
                let state = self.xkb_state.lock().unwrap();
                let mut raw_remaps = HashMap::with_capacity(remaps.len());
                let mut current_remaps = HashMap::<u32, BTreeMap<Modifiers, PlainBinding>>::new();

                for entry in remaps {
                    if raw_remaps.contains_key(&entry.id) {
                        return Err(EmitErrorKind::DuplicateId(entry.id));
                    }
                    let src = resolve_plain_binding(&state, &entry.src)?;
                    let dst = resolve_plain_binding(&state, &entry.dst)?;

                    if let (Some(src), Some(dst)) = (src, dst) {
                        current_remaps
                            .entry(src.evdev_key)
                            .or_default()
                            .insert(src.modifiers, dst);
                    }
                    raw_remaps.insert(entry.id, (entry.src, entry.dst));
                }
                drop(state);

                transaction.raw_remaps = raw_remaps;
                transaction.current_remaps = current_remaps;
            }
        }

        Ok(())
    }

    fn handle_mirror_event(
        ev: MirrorEvent,
        transaction: &mut CurrentConfig,
    ) -> Result<(), EmitErrorKind> {
        match ev {
            MirrorEvent::Added(added) => {
                if transaction.mirrors.contains_key(&added.id) {
                    return Err(EmitErrorKind::DuplicateId(added.id));
                }
                transaction
                    .mirrors
                    .insert(added.id, (added.mirror.src.into(), added.mirror.dst.into()));
            }
            MirrorEvent::Removed(id) => {
                if transaction.mirrors.remove(&id).is_none() {
                    return Err(EmitErrorKind::UnknownId(id));
                }
            }
            MirrorEvent::Updated(update) => {
                let Some((src, dst)) = transaction.mirrors.get_mut(&update.id) else {
                    return Err(EmitErrorKind::UnknownId(update.id));
                };
                if let Some(new_src) = update.src {
                    *src = new_src.into();
                }
                if let Some(new_dst) = update.dst {
                    *dst = new_dst.into();
                }
            }
            MirrorEvent::Replaced(mirrors) => {
                let mut next = HashMap::with_capacity(mirrors.len());
                for entry in mirrors {
                    if next.contains_key(&entry.id) {
                        return Err(EmitErrorKind::DuplicateId(entry.id));
                    }
                    next.insert(entry.id, (entry.mirror.src.into(), entry.mirror.dst.into()));
                }
                transaction.mirrors = next;
            }
        }

        Ok(())
    }

    fn handle_image_event(
        &self,
        ev: ImageEvent,
        transaction: &mut CurrentConfig,
    ) -> Result<(), EmitErrorKind> {
        match ev {
            ImageEvent::Added(added) => {
                if transaction.images.contains_key(&added.id) {
                    return Err(EmitErrorKind::DuplicateId(added.id));
                }
                let Some(path) = guest_to_host(&added.image.path, &self.host_config_path) else {
                    return Err(EmitErrorKind::InvalidPath(added.image.path));
                };

                transaction.images.insert(
                    added.id,
                    Image {
                        path,
                        dst: added.image.dst.into(),
                    },
                );
            }
            ImageEvent::Updated(update) => {
                let Some(image) = transaction.images.get_mut(&update.id) else {
                    return Err(EmitErrorKind::UnknownId(update.id));
                };
                if let Some(path) = update.path {
                    let Some(resolved) = guest_to_host(&path, &self.host_config_path) else {
                        return Err(EmitErrorKind::InvalidPath(path));
                    };
                    image.path = resolved;
                }
                if let Some(dst) = update.dst {
                    image.dst = dst.into();
                }
            }
            ImageEvent::Removed(id) => {
                if transaction.images.remove(&id).is_none() {
                    return Err(EmitErrorKind::UnknownId(id));
                }
            }
            ImageEvent::Replaced(images) => {
                let mut next = HashMap::with_capacity(images.len());
                for entry in images {
                    if next.contains_key(&entry.id) {
                        return Err(EmitErrorKind::DuplicateId(entry.id));
                    }
                    let Some(path) = guest_to_host(&entry.image.path, &self.host_config_path)
                    else {
                        return Err(EmitErrorKind::InvalidPath(entry.image.path));
                    };
                    next.insert(
                        entry.id,
                        Image {
                            path,
                            dst: entry.image.dst.into(),
                        },
                    );
                }
                transaction.images = next;
            }
        }

        Ok(())
    }

    fn handle_window_event(
        &self,
        ev: WindowEvent,
        transaction: &mut CurrentConfig,
    ) -> Result<(), EmitErrorKind> {
        match ev {
            WindowEvent::Added(entry) => {
                if !self.live_windows.contains(&entry.id) {
                    return Err(EmitErrorKind::UnknownId(entry.id));
                }
                if transaction.windows.contains_key(&entry.id) {
                    return Err(EmitErrorKind::DuplicateId(entry.id));
                }

                transaction.windows.insert(
                    entry.id,
                    WindowState {
                        visible: entry.visible,
                        opacity: validate_opacity(entry.opacity)?,
                        anchor: entry.anchor,
                    },
                );
            }
            WindowEvent::Updated(window_patch) => {
                let Some(window) = transaction.windows.get_mut(&window_patch.id) else {
                    return Err(EmitErrorKind::UnknownId(window_patch.id));
                };

                if let Some(opacity) = window_patch.opacity {
                    window.opacity = validate_opacity(opacity)?;
                }

                if let Some(visible) = window_patch.visible {
                    window.visible = visible;
                }

                if let Some(anchor) = window_patch.anchor {
                    window.anchor = anchor;
                }
            }
        }

        Ok(())
    }
}

impl spyglass::config::types::Host for ConfigEngineState {}

/// A miette diagnostic converted from the wasm's `diagnostic-tree`.
///
/// Because wit does not have recursive types, we allocate an area.
#[derive(Debug)]
pub struct WitDiagnostic {
    diagnostic: Diagnostic,
    related: Vec<Self>,
    source: Option<NamedSource<String>>,
}

impl WitDiagnostic {
    fn new(tree: DiagnosticTree) -> Self {
        let mut arena: Vec<_> = tree
            .diagnostics
            .into_iter()
            .map(Self::from_record)
            .map(Some)
            .collect();

        Self::resolve(&mut arena, tree.top_level as usize)
    }

    fn from_record(diagnostic: Diagnostic) -> Self {
        let source = diagnostic
            .source_name
            .clone()
            .zip(diagnostic.source_text.clone())
            .map(|(name, text)| NamedSource::new(name, text));

        Self {
            diagnostic,
            related: Vec::new(),
            source,
        }
    }

    /// Recursively resolves a node and its `related` diagnostics out of the arena, by index.
    fn resolve(arena: &mut [Option<Self>], index: usize) -> Self {
        let Self {
            diagnostic, source, ..
        } = arena[index]
            .take()
            .expect("diagnostic tree to contain its stated indexes");

        let related = diagnostic
            .related
            .iter()
            .map(|&index| Self::resolve(arena, index as usize))
            .collect();

        Self {
            diagnostic,
            related,
            source,
        }
    }
}

impl miette::Diagnostic for WitDiagnostic {
    fn code<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.diagnostic
            .code
            .as_ref()
            .map(|c| Box::new(c) as Box<dyn Display>)
    }
    fn help<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.diagnostic
            .help
            .as_ref()
            .map(|h| Box::new(h) as Box<dyn Display>)
    }
    fn url<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.diagnostic
            .url
            .as_ref()
            .map(|u| Box::new(u) as Box<dyn Display>)
    }
    fn severity(&self) -> Option<miette::Severity> {
        self.diagnostic.severity.map(|severity| match severity {
            Severity::Advice => miette::Severity::Advice,
            Severity::Warning => miette::Severity::Warning,
            Severity::Error => miette::Severity::Error,
        })
    }
    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.source.as_ref().map(|src| src as &dyn SourceCode)
    }
    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        let labels = self.diagnostic.labels.as_slice();
        if labels.is_empty() {
            return None;
        }

        Some(Box::new(labels.iter().map(|label| {
            LabeledSpan::new(
                label.text.clone(),
                label.offset as usize,
                label.len as usize,
            )
        })))
    }
    fn related<'a>(&'a self) -> Option<Box<dyn Iterator<Item = &'a dyn miette::Diagnostic> + 'a>> {
        if self.related.is_empty() {
            return None;
        }

        Some(Box::new(
            self.related.iter().map(|d| d as &dyn miette::Diagnostic),
        ))
    }
}

impl std::fmt::Display for WitDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.diagnostic.message)
    }
}

impl std::error::Error for WitDiagnostic {}

impl ConfigEngine {
    #[instrument(ret)]
    pub(crate) fn get_ensure_user_config_directory() -> miette::Result<PathBuf> {
        let xdg_dirs = xdg::BaseDirectories::with_prefix("spyglass");
        let config_dir = xdg_dirs
            .get_config_home()
            .ok_or_else(|| miette::miette!("could not get HOME"))?;
        std::fs::create_dir_all(&config_dir)
            .into_diagnostic()
            .wrap_err("creating config directory")?;

        Ok(config_dir)
    }

    #[instrument()]
    pub(crate) fn new(plugin: ConfigPlugin) -> miette::Result<Self, SpyglassError> {
        let engine = Engine::new(&wasm_config::wasm_config())?;

        let component = match plugin {
            ConfigPlugin::Custom(path) => {
                Component::from_file(&engine, path).map_err(SpyglassError::WasmError)?
            }
            ConfigPlugin::BuiltinKdl => {
                debug_assert!(matches!(
                    Engine::detect_precompiled(BUILTIN_KDL_CWASM),
                    Some(Precompiled::Component)
                ));

                unsafe { Component::deserialize(&engine, BUILTIN_KDL_CWASM)? }
            }
        };

        let mut linker = Linker::<ConfigEngineState>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(SpyglassError::WasmError)?;

        Backend::add_to_linker::<_, HasSelf<_>>(&mut linker, |state: &mut ConfigEngineState| state)
            .map_err(SpyglassError::WasmError)?;

        let mut builder = WasiCtx::builder();

        let host_config_path =
            Self::get_ensure_user_config_directory().expect("could not get HOME");

        builder
            .preopened_dir(
                &host_config_path,
                WASM_LOCAL_CONFIG_PATH,
                FsPerms::ReadWrite,
            )
            .map_err(SpyglassError::WasmError)?;

        let xkb_state = Rc::new(Mutex::new(XkbState::new()));

        let mut store = Store::new(
            &engine,
            ConfigEngineState {
                current: CurrentConfig {
                    resolution: None,
                    background: Rgb::default(),
                    cursor_config: CursorConfig {
                        theme: None,
                        icon: None,
                        size: None,
                    },
                    tearing: false,
                    raw_actions: HashMap::new(),
                    raw_remaps: HashMap::new(),
                    action_ids: HashMap::new().into(),
                    current_remaps: HashMap::new(),
                    mirrors: HashMap::new(),
                    images: HashMap::new(),
                    sensitivity: Scale::from(1.0),
                    windows: HashMap::new(),
                },
                host_config_path: host_config_path.clone(),
                ctx: builder.build(),
                table: ResourceTable::new(),
                xkb_state: SendWrapper::new(Rc::clone(&xkb_state)),
                live_windows: HashSet::new(),
                dirty: true,
            },
        );

        let bindings = Backend::instantiate(&mut store, &component, &linker)?;

        let engine = bindings
            .spyglass_config_plugin()
            .engine()
            .call_constructor(&mut store)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?;

        Ok(Self {
            store,
            engine,
            bindings,
            host_config_path,
            xkb_state,
        })
    }

    pub(crate) fn tick(&mut self) -> miette::Result<Vec<Window>, SpyglassError> {
        Ok(self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_tick(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?)
    }

    pub(crate) fn init(&mut self) -> miette::Result<Initial, SpyglassError> {
        let init = self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_init(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?;

        Ok(init)
    }

    pub(crate) fn action_callback(
        &mut self,
        id: u32,
        s: wayland_client::protocol::wl_keyboard::KeyState,
    ) -> miette::Result<Disposition, SpyglassError> {
        let disposition = self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_action_callback(
                &mut self.store,
                self.engine,
                id,
                match s {
                    wayland_client::protocol::wl_keyboard::KeyState::Released => {
                        spyglass::config::types::Keystate::Released
                    }
                    wayland_client::protocol::wl_keyboard::KeyState::Pressed => {
                        spyglass::config::types::Keystate::Pressed
                    }
                    _ => {
                        // repeated or unknown... just pass through
                        return Ok(Disposition::PassThrough);
                    }
                },
            )?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?;

        Ok(disposition)
    }

    pub(crate) fn get_sensitivity(&self) -> &Scale<f64> {
        &self.store.data().current.sensitivity
    }

    pub(crate) fn get_resolution(&self) -> Option<Size<i32, Physical>> {
        self.store.data().current.resolution
    }

    pub(crate) fn get_mirrors(&self) -> &HashMap<u32, Mirror> {
        &self.store.data().current.mirrors
    }

    pub(crate) fn get_images(&self) -> &HashMap<u32, Image> {
        &self.store.data().current.images
    }

    pub(crate) fn get_cursor(&self) -> CursorConfig {
        self.store.data().current.cursor_config.clone()
    }

    pub(crate) fn get_background(&self) -> Rgb<u8> {
        self.store.data().current.background
    }

    /// Recompile active action and remap bindings against the current XKB keymap.
    pub(crate) fn rebuild_bindings(&mut self) -> Result<(), SpyglassError> {
        let current = &mut self.store.data_mut().current;
        let (action_ids, current_remaps) = {
            let state = self.xkb_state.lock().unwrap();
            if !state.has_keymap() {
                return Ok(());
            }

            let action_ids = compile_actions(&state, &current.raw_actions)?;
            let current_remaps = compile_remaps(&state, &current.raw_remaps)?;
            drop(state);
            (action_ids, current_remaps)
        };

        current.action_ids = action_ids;
        current.current_remaps = current_remaps;

        info!(remaps = ?current.current_remaps, "recompiled bindings for keymap");

        Ok(())
    }

    #[instrument(skip(self), ret(level = "TRACE"))]
    pub fn lookup_remap(&self, event: &PlainBinding) -> Option<&PlainBinding> {
        info!(remaps = ?&self.store.data().current.current_remaps);

        self.store
            .data()
            .current
            .current_remaps
            .get(&event.evdev_key)?
            .iter()
            .rev()
            .find(|(mods, _)| event.modifiers.contains(**mods))
            .map(|(_, remap)| remap)
    }

    pub fn lookup_action(&self, event: &PlainBinding) -> Option<&u32> {
        self.store.data().current.action_ids.lookup(event)
    }

    pub fn get_windows(&self) -> &HashMap<u32, WindowState> {
        &self.store.data().current.windows
    }

    pub fn handle_window_event(&mut self, ev: GuestWindowEvent) -> Result<(), SpyglassError> {
        match ev {
            GuestWindowEvent::Opened { id, app_id, title } => {
                self.store.data_mut().live_windows.insert(id);

                self.bindings
                    .spyglass_config_plugin()
                    .engine()
                    .call_window_opened(
                        &mut self.store,
                        self.engine,
                        id,
                        &WindowInfo { app_id, title },
                    )?
                    .map_err(WitDiagnostic::new)
                    .map_err(Box::new)?;
            }
            GuestWindowEvent::Updated { id, app_id, title } => {
                if !self.store.data().live_windows.contains(&id) {
                    return Ok(());
                }

                self.bindings
                    .spyglass_config_plugin()
                    .engine()
                    .call_window_updated(
                        &mut self.store,
                        self.engine,
                        id,
                        &WindowInfo { app_id, title },
                    )?
                    .map_err(WitDiagnostic::new)
                    .map_err(Box::new)?;
            }
            GuestWindowEvent::Closed(id) => {
                let state = self.store.data_mut();
                if !state.live_windows.remove(&id) {
                    return Ok(());
                }
                state.current.windows.remove(&id);

                self.bindings
                    .spyglass_config_plugin()
                    .engine()
                    .call_window_closed(&mut self.store, self.engine, id)?
                    .map_err(WitDiagnostic::new)
                    .map_err(Box::new)?;
            }
        }

        Ok(())
    }

    pub(crate) fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.store.data_mut().dirty)
    }
}

/// attempt to "safely" resolve a guest-local path into a host-local path
#[instrument(ret)]
fn guest_to_host(guest_path: &str, host_config_path: &Path) -> Option<PathBuf> {
    let rel = Path::new(guest_path)
        .strip_prefix(WASM_LOCAL_CONFIG_PATH)
        .ok()?;

    let mut out = host_config_path.to_path_buf();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(p) => out.push(p),
            std::path::Component::CurDir => {}
            // refuse to resolve ".."-type path components
            _ => return None,
        }
    }

    Some(out)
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

    fn remove(&mut self, id: &V)
    where
        V: PartialEq,
    {
        self.exact.retain(|_, a| *a != *id);

        self.wildcard.retain(|_, map| {
            map.retain(|_, a| *a != *id);
            !map.is_empty()
        });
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

impl From<spyglass::config::types::Rgb> for Rgb<u8> {
    fn from(value: spyglass::config::types::Rgb) -> Self {
        Self {
            r: value.r,
            g: value.g,
            b: value.b,
        }
    }
}

impl From<MirrorDim> for Rectangle<i32, Physical> {
    fn from(value: MirrorDim) -> Self {
        Self::new(
            Point::new(value.x.cast_signed(), value.y.cast_signed()),
            Size::new(value.w.cast_signed(), value.h.cast_signed()),
        )
    }
}

impl<K> From<MirrorDim> for Rectangle<u32, K> {
    fn from(value: MirrorDim) -> Self {
        Self::new(Point::new(value.x, value.y), Size::new(value.w, value.h))
    }
}

impl PartialEq for CursorConfig {
    fn eq(&self, other: &Self) -> bool {
        self.theme == other.theme && self.icon == other.icon && self.size == other.size
    }
}

impl<H> From<Anchor> for Point<i32, H> {
    fn from(value: Anchor) -> Self {
        match value {
            Anchor::Anchored((_, offset)) => Self::from(offset),
            Anchor::Free => Self::new(0, 0),
        }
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
