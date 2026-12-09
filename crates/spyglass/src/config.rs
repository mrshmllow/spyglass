use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::rc::Rc;
use std::{fmt::Display, path::PathBuf, sync::Mutex};

use miette::{Context, IntoDiagnostic, LabeledSpan, NamedSource, SourceCode};
use rgb::Rgba;
use smithay::utils::{Logical, Physical, Point, Rectangle, Size};
use tracing::{info, instrument};
use wasmtime::Precompiled;
use wasmtime::component::{HasSelf, ResourceAny};
use wasmtime::{
    Engine, Store,
    component::{Component, Linker},
};
use wasmtime_wasi::{FsPerms, ResourceTable, WasiCtx, WasiCtxView, WasiView};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;

use crate::config::spyglass::config::types::{
    Diagnostic, DiagnosticTree, Disposition, Initial, MirrorDim, Severity, Window,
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
pub struct Bindings<V> {
    exact: HashMap<PlainBinding, V>,
    wildcard: HashMap<u32, BTreeMap<Modifiers, V>>,
}

pub struct ConfigEngine {
    store: Store<ConfigEngineState>,
    engine: ResourceAny,
    bindings: Backend,
    host_config_path: PathBuf,
    pub(crate) xkb_state: Rc<Mutex<XkbState>>,

    // more specific sources match first, so "Shift-t" beats bare "t"
    // this is maintained by Modifiers's custom ord impl
    pub(crate) current_remaps: HashMap<u32, BTreeMap<Modifiers, PlainBinding>>,
    pub(crate) action_ids: Bindings<u32>,
    pub(crate) mirrors: Vec<crate::compositor::app::Mirror>,
    pub(crate) images: Vec<crate::compositor::app::Image>,
}

struct ConfigEngineState {
    ctx: WasiCtx,
    table: ResourceTable,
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

        let mut store = Store::new(
            &engine,
            ConfigEngineState {
                ctx: builder.build(),
                table: ResourceTable::new(),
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
            engine,
            host_config_path,
            bindings,
            store,
            xkb_state: Rc::new(Mutex::new(XkbState::new())),
            current_remaps: HashMap::new(),
            action_ids: HashMap::new().into(),
            mirrors: Vec::new(),
            images: Vec::new(),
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

        self.refresh_mirrors()?;
        self.refresh_images()?;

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

        // any action callback may have reconfigured the plugin
        // (e.g. a scene switch), so refresh what we cache
        self.refresh_waited_actions()?;
        self.refresh_remap_table()?;
        self.refresh_mirrors()?;
        self.refresh_images()?;

        Ok(disposition)
    }

    #[instrument(skip(self), ret)]
    pub(crate) fn refresh_waited_actions(&mut self) -> miette::Result<(), SpyglassError> {
        let state = self.xkb_state.lock().unwrap();

        self.action_ids = self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_actions(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?
            .into_iter()
            .map(|x| {
                state
                    .deserialize_binding(&x.combo)
                    .map(|b| (b.into(), x.id))
            })
            .collect::<Result<HashMap<_, _>, _>>()?
            .into();

        Ok(())
    }

    #[instrument(skip(self), ret)]
    pub(crate) fn refresh_remap_table(&mut self) -> miette::Result<(), SpyglassError> {
        let state = self.xkb_state.lock().unwrap();

        self.current_remaps = self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_remap_table(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?
            .iter()
            .map(|(source, remap)| -> Result<_, SpyglassError> {
                let k = state
                    .deserialize_binding(source)
                    .and_then(PlainBinding::try_from)?;
                let v = state
                    .deserialize_binding(remap)
                    .and_then(PlainBinding::try_from)?;

                Ok((k.evdev_key, (k.modifiers, v)))
            })
            .try_fold(
                HashMap::<u32, BTreeMap<Modifiers, PlainBinding>>::new(),
                |mut acc, item| {
                    let (key, (mods, remap)) = item?;
                    acc.entry(key).or_default().insert(mods, remap);
                    Ok::<_, SpyglassError>(acc)
                },
            )?;

        info!(remaps = ?self.current_remaps, "updated remaps");

        Ok(())
    }

    pub(crate) fn refresh_mirrors(&mut self) -> miette::Result<(), SpyglassError> {
        self.mirrors = self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_mirrors(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?
            .iter()
            .map(|x| {
                (
                    Rectangle::new(
                        Point::new(x.src.x, x.src.y),
                        Size::<_, Logical>::new(x.src.w, x.src.h),
                    ),
                    Rectangle::new(
                        Point::new(x.dst.x, x.dst.y),
                        Size::<_, Logical>::new(x.dst.w, x.dst.h),
                    ),
                )
            })
            .collect();

        Ok(())
    }

    #[expect(clippy::cast_possible_wrap)]
    pub(crate) fn get_resolution(
        &mut self,
    ) -> miette::Result<Option<Size<i32, Logical>>, SpyglassError> {
        Ok(self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_resolution(&mut self.store, self.engine)?
            .map(|(w, h)| Size::new(w as i32, h as i32)))
    }

    pub(crate) fn get_cursor_shape(&mut self) -> miette::Result<Shape, SpyglassError> {
        Ok(self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_cursor_shape(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)
            .map(std::convert::Into::into)?)
    }

    pub(crate) fn get_background(&mut self) -> miette::Result<Rgba<u8>, SpyglassError> {
        Ok(self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_background(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)
            .map(std::convert::Into::into)?)
    }

    /// attempt to "safely" resolve a guest-local path into a host-local path
    #[instrument(skip(self), ret)]
    fn guest_to_host(&self, guest_path: &str) -> Option<PathBuf> {
        let rel = Path::new(guest_path)
            .strip_prefix(WASM_LOCAL_CONFIG_PATH)
            .ok()?;

        let mut out = self.host_config_path.clone();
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

    pub(crate) fn refresh_images(&mut self) -> miette::Result<(), SpyglassError> {
        let images = self
            .bindings
            .spyglass_config_plugin()
            .engine()
            .call_get_images(&mut self.store, self.engine)?
            .map_err(WitDiagnostic::new)
            .map_err(Box::new)?
            .into_iter()
            // filter_map drops images that failed to resolve
            .filter_map(|x| {
                self.guest_to_host(&x.path)
                    .map(|path| crate::compositor::app::Image {
                        path,
                        dst: x.dst.into(),
                    })
            })
            .collect::<Vec<crate::compositor::app::Image>>();

        info!(?images, "images");

        self.images = images;

        Ok(())
    }

    #[instrument(skip(self), ret)]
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

impl From<spyglass::config::types::Rgba> for Rgba<u8> {
    fn from(value: spyglass::config::types::Rgba) -> Self {
        Self {
            r: value.r,
            g: value.g,
            b: value.b,
            a: value.a,
        }
    }
}

impl From<spyglass::config::types::CursorShape> for Shape {
    fn from(value: spyglass::config::types::CursorShape) -> Self {
        match value {
            spyglass::config::types::CursorShape::Default => Self::Default,
            spyglass::config::types::CursorShape::Crosshair => Self::Crosshair,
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
