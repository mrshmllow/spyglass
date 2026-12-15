use crate::bindings::spyglass::config::host::{
    ConfigEvent, WindowEntry, WindowEvent, WindowId, emit, log,
};
use crate::bindings::spyglass::config::types::{AnchorPosition, WindowInfo};
use crate::config::Config;
use exports::spyglass::config::plugin::Guest;
use std::cell::RefCell;
use std::default::Default;
use std::fs;
use std::path::{Path, PathBuf};

use miette::{Context, Diagnostic as MietteDiagnostic, IntoDiagnostic};

use crate::schema::KdlConfig;
use crate::spyglass::config::types::{
    self, Binding, BindingId, Diagnostic, DiagnosticTree, Disposition, Element, Initial, Keystate,
    Label, Rgb, Severity, Window,
};

mod config;
mod schema;

#[allow(clippy::collection_is_never_read, clippy::same_length_and_capacity)]
mod bindings {
    use crate::Component;

    wit_bindgen::generate!({
        world: "backend",
        path: "../../wit",
    });

    export!(Component);
}

use bindings::{exports, spyglass};

fn to_wit(d: &dyn MietteDiagnostic, src: Option<(&str, &str)>, vec: &mut Vec<Diagnostic>) -> u32 {
    let mut related_indexes = Vec::new();
    if let Some(related) = d.related() {
        for dr in related {
            let inserted_index = to_wit(dr, None, vec);

            related_indexes.push(inserted_index);
        }
    }

    let new_inserted_at =
        u32::try_from(vec.len()).expect("more diagnostics than fit into a `u32` index");

    vec.push(Diagnostic {
        message: d.to_string(),
        code: d.code().map(|c| c.to_string()),
        help: d.help().map(|h| h.to_string()),
        url: d.url().map(|u| u.to_string()),
        severity: d.severity().map(|sev| match sev {
            miette::Severity::Error => Severity::Error,
            miette::Severity::Advice => Severity::Advice,
            miette::Severity::Warning => Severity::Warning,
        }),
        source_name: src.map(|(n, _)| n.to_owned()),
        source_text: src.map(|(_, t)| t.to_owned()),
        labels: d
            .labels()
            .into_iter()
            .flatten()
            .map(|l| Label {
                text: l.label().map(str::to_owned),
                offset: u32::try_from(l.offset()).unwrap_or(u32::MAX),
                len: u32::try_from(l.len()).unwrap_or(u32::MAX),
            })
            .collect(),
        related: related_indexes,
    });

    new_inserted_at
}

fn to_wit_tree(d: &dyn MietteDiagnostic, src: Option<(&str, &str)>) -> DiagnosticTree {
    let mut diagnostics = Vec::new();
    let top_level = to_wit(d, src, &mut diagnostics);

    DiagnosticTree {
        top_level,
        diagnostics,
    }
}

fn get_config_path() -> PathBuf {
    Path::new("/config/config.kdl").to_path_buf()
}

// the real implementation is commented out below, which can fail
#[expect(clippy::unnecessary_wraps)]
fn write_default_kdl() -> miette::Result<KdlConfig> {
    Ok(KdlConfig::default())
}

struct EngineImpl {
    config: RefCell<Config>,

    debug_enabled: bool,
}

impl exports::spyglass::config::plugin::GuestEngine for EngineImpl {
    fn new() -> Result<Self, DiagnosticTree> {
        let config_path = get_config_path();
        let name = config_path.to_string_lossy();

        let kdl_config = if config_path.exists() {
            let string = fs::read_to_string(&config_path)
                .into_diagnostic()
                .wrap_err("could not read config.kdl")
                .map_err(|err| to_wit_tree(err.as_ref(), None))?;

            knus::parse(&name, &string).map_err(|err| to_wit_tree(&err, Some((&name, &string))))?
        } else {
            write_default_kdl().map_err(|err| to_wit_tree(err.as_ref(), None))?
        };

        let debug_enabled = kdl_config.debug;

        let config = Config::new(kdl_config).map_err(|err| to_wit_tree(err.as_ref(), None))?;

        Ok(Self {
            debug_enabled,
            config: config.into(),
        })
    }

    fn init(&self) -> ::core::result::Result<Initial, DiagnosticTree> {
        self.config
            .borrow_mut()
            .init()
            .map_err(|err| to_wit_tree(err.as_ref(), None))
    }

    fn tick(&self) -> ::core::result::Result<Vec<Window>, DiagnosticTree> {
        if !self.debug_enabled {
            return Ok(Vec::new());
        }

        Ok(vec![Window {
            title: "KDL Config Backend Debug".to_string(),
            size: (300.0, 200.0),
            elements: vec![
                Element::Text(format!(
                    "overridden resolution: {:?}",
                    self.get_resolution()
                )),
                Element::Text(format!("actions: {:?}", self.get_actions())),
                Element::Text(format!("remaps: {:?}", self.get_remap_table())),
                Element::Text(format!("mirrors: {:?}", self.get_mirrors())),
                Element::Text(format!("background: {:?}", self.get_background())),
                Element::Text(format!("images: {:?}", self.get_images())),
                Element::Text(format!(
                    "sensitivity: {:?}",
                    self.config.borrow().get_sensitivity()
                )),
            ],
        }])
    }

    fn action_callback(
        &self,
        id: BindingId,
        s: Keystate,
    ) -> ::core::result::Result<Disposition, DiagnosticTree> {
        self.config
            .borrow_mut()
            .action_callback(id, s)
            .map_err(|err| to_wit_tree(err.as_ref(), None))
    }

    fn window_opened(&self, id: WindowId, info: WindowInfo) -> Result<(), DiagnosticTree> {
        if let Err(errors) = emit(&[ConfigEvent::Window(WindowEvent::Added(WindowEntry {
            id,
            opacity: 0.5,
            visible: true,
            anchor: types::Anchor::Anchored((AnchorPosition::TopRight, (10, 10))),
        }))]) {
            log(&format!("failed to add window {id}: {errors:?}"));
        }

        log(&format!("opened {id:?}, {info:?}"));
        Ok(())
    }

    fn window_updated(&self, id: WindowId, info: WindowInfo) -> Result<(), DiagnosticTree> {
        log(&format!("updated {id:?}, {info:?}"));
        Ok(())
    }

    fn window_closed(&self, id: WindowId) -> Result<(), DiagnosticTree> {
        log(&format!("closed {id:?}"));
        Ok(())
    }
}

impl EngineImpl {
    fn get_mirrors(&self) -> Vec<types::Mirror> {
        self.config.borrow().get_mirrors()
    }

    fn get_background(&self) -> Rgb {
        let bg = self.config.borrow().get_background();
        Rgb {
            r: bg.r,
            g: bg.g,
            b: bg.b,
        }
    }

    fn get_images(&self) -> Vec<types::Image> {
        self.config.borrow().get_images()
    }

    fn get_remap_table(&self) -> Vec<exports::spyglass::config::plugin::RemapEntry> {
        self.config.borrow().get_remap_table()
    }

    fn get_resolution(&self) -> Option<(u32, u32)> {
        self.config
            .borrow()
            .get_resolution()
            .map(|res| (res.0, res.1))
    }

    fn get_actions(&self) -> Vec<Binding> {
        self.config.borrow().get_actions()
    }
}

struct Component;

impl Guest for Component {
    type Engine = EngineImpl;
}
