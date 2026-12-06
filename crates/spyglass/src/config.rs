use std::collections::HashMap;
use std::rc::Rc;
use std::{fmt::Display, path::PathBuf, sync::Mutex};

use miette::{Context, IntoDiagnostic, LabeledSpan, NamedSource, SourceCode};
use rgb::Rgba;
use smithay::utils::{Logical, Point, Rectangle, Size};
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
    Diagnostic, DiagnosticTree, Disposition, Initial, Severity, Window,
};
use crate::xkb_state::Binding;
use crate::{cli::ConfigPlugin, error::SpyglassError, xkb_state::XkbState};

static BUILTIN_KDL_CWASM: &[u8] = include_bytes!(env!("SPYGLASS_KDL_CWASM"));

wasmtime::component::bindgen!({
    world: "backend",
    path: "../../wit",
});

pub struct ConfigEngine {
    store: Store<ConfigEngineState>,
    engine: ResourceAny,
    bindings: Backend,
    pub(crate) xkb_state: Rc<Mutex<XkbState>>,

    pub(crate) current_remaps: HashMap<Binding, Binding>,
    pub(crate) action_ids: HashMap<Binding, u32>,
    pub(crate) mirrors: Vec<crate::compositor::app::Mirror>,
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

        builder
            .preopened_dir(
                Self::get_ensure_user_config_directory().expect("could not get HOME"),
                "/config",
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
            bindings,
            store,
            xkb_state: Rc::new(Mutex::new(XkbState::new())),
            current_remaps: HashMap::new(),
            action_ids: HashMap::new(),
            mirrors: Vec::new(),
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
            .map(|x| state.deserialize_binding(&x.combo).map(|b| (b, x.id)))
            .collect::<Result<HashMap<_, _>, _>>()?;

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
            .into_iter()
            .map(|(k, v)| {
                state
                    .deserialize_binding(&k)
                    .and_then(|k| state.deserialize_binding(&v).map(|v| (k, v)))
            })
            .collect::<Result<HashMap<_, _>, _>>()?;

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
