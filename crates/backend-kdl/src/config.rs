use std::{collections::HashMap, sync::Arc};

use bimap::BiMap;
use hex_color::HexColor;
use miette::{Report, Result};
use petgraph::{
    Direction,
    algo::toposort,
    graph::{DiGraph, NodeIndex},
    visit::EdgeRef,
};

use crate::{
    schema::{
        Bind, Gamestate, Image, KdlConfig, Mirror, NinbAnchor, Profile, Remap, Resolution, Scene,
        Sensitivity,
    },
    spyglass::config::{
        host::log,
        types::{Binding, BindingId, Disposition, Keystate},
    },
};

#[derive(Clone, Copy, Debug)]
struct ProfileId(usize);

#[derive(Debug)]
pub struct CompiledProfile {
    pub name: Arc<String>,
    pub resolved: HashMap<Arc<String>, FlattenedScene>,

    default_scene: Arc<String>,
}

pub type BindingWithDefinitionSite = (
    Arc<Bind>,
    // the scene this binding was created in
    Arc<String>,
);

#[derive(Debug)]
pub struct Config {
    pub profiles: Vec<CompiledProfile>,

    current_profile_id: ProfileId,
    current_scene_id: Arc<String>,

    action_callbacks: HashMap<BindingId, BindingWithDefinitionSite>,

    tearing: bool,
}

impl Config {
    pub fn new(kdl_config: KdlConfig) -> miette::Result<Self> {
        let profiles = kdl_config
            .profiles
            .into_iter()
            .map(|x| {
                let resolved = resolve_scene_graph(&x)?;

                Ok(CompiledProfile {
                    name: x.name.clone(),
                    default_scene: x.default_scene.clone(),
                    resolved,
                })
            })
            .collect::<Result<Vec<_>, Report>>()?;

        let default_profile_id = profiles
            .iter()
            .position(|p| p.name == kdl_config.default_profile)
            .map(ProfileId)
            .ok_or_else(|| miette::miette!("default-profile not found"))?;

        let default_scene_id = profiles[default_profile_id.0].default_scene.clone();

        let action_callbacks = Self::build_get_actions_callback_table(
            &profiles,
            default_profile_id,
            &default_scene_id,
        );

        log(&format!("{action_callbacks:?}"));
        log(&format!("{profiles:#?}"));

        Ok(Self {
            action_callbacks,
            profiles,
            tearing: kdl_config.tearing,
            current_profile_id: default_profile_id,
            current_scene_id: default_scene_id,
        })
    }

    fn build_get_actions_callback_table(
        profiles: &[CompiledProfile],
        profile_id: ProfileId,
        scene_id: &Arc<String>,
    ) -> HashMap<u32, (Arc<Bind>, Arc<String>)> {
        (0u32..)
            .zip(
                profiles[profile_id.0]
                    .resolved
                    .get(scene_id)
                    .unwrap()
                    .actions
                    .values()
                    .cloned(),
            )
            .collect()
    }

    pub fn get_current_profile_scene(&self) -> (&CompiledProfile, &FlattenedScene) {
        let profile = self.profiles.get(self.current_profile_id.0).unwrap();
        (
            profile,
            profile.resolved.get(&self.current_scene_id).unwrap(),
        )
    }

    pub fn get_remap_table(&self) -> Vec<(String, String)> {
        let (_, scene) = self.get_current_profile_scene();

        let scene_remaps = scene
            .remaps
            .iter()
            .map(|x| (x.original.clone(), x.remapped.clone()));

        scene_remaps.collect()
    }

    pub fn get_resolution(&self) -> Option<Resolution> {
        let (_, scene) = self.get_current_profile_scene();

        scene.resolution.clone()
    }

    pub fn get_images(&self) -> Vec<crate::types::Image> {
        let (_, scene) = self.get_current_profile_scene();

        scene
            .images
            .iter()
            .map(|x| crate::types::Image {
                path: x.path.display().to_string(),
                dst: crate::spyglass::config::types::MirrorDim {
                    x: x.dst.x,
                    y: x.dst.y,
                    w: x.dst.w,
                    h: x.dst.h,
                },
            })
            .collect()
    }

    pub fn get_actions(&self) -> Vec<Binding> {
        self.action_callbacks
            .iter()
            .map(|(id, bind)| Binding {
                id: *id,
                combo: bind.0.key.to_string(),
            })
            .collect()
    }

    fn switch_scene(&mut self, scene: &Arc<String>) -> Result<()> {
        let (profile, _) = self.get_current_profile_scene();

        if !profile.resolved.contains_key(scene) {
            return Err(miette::miette!(
                "attempt to switch to scene {scene:?} which does not exist in profile {:?}",
                profile.name
            ));
        }

        self.current_scene_id = scene.clone();
        self.action_callbacks =
            Self::build_get_actions_callback_table(&self.profiles, self.current_profile_id, scene);

        Ok(())
    }

    pub fn get_cursor_config(&self) -> crate::exports::spyglass::config::plugin::CursorConfig {
        let (_, scene) = self.get_current_profile_scene();

        crate::spyglass::config::types::CursorConfig {
            theme: scene.theme.cursor_theme.as_deref().cloned(),
            icon: scene.theme.cursor_icon.as_deref().cloned(),
            size: scene.theme.cursor_size,
        }
    }

    pub fn action_callback(&mut self, id: BindingId, s: Keystate) -> Result<Disposition> {
        let Some(bind) = self.action_callbacks.get(&id) else {
            log(&format!("suspicious action_callback, id {id:?} not found?"));
            return Ok(Disposition::PassThrough);
        };

        // only run action on pressed
        if s == Keystate::Released {
            return Ok(Disposition::Consume);
        }

        if let Some(ref switch) = bind.0.toggle_scene.clone() {
            // toggle_scene to the current scene, so switch back to the scene the binding was
            // created in
            if self.current_scene_id == *switch {
                self.switch_scene(&bind.1.clone())?;
            } else {
                self.switch_scene(&switch.clone())?;
            }
        }

        Ok(Disposition::Consume)
    }

    pub fn get_background(&self) -> hex_color::HexColor {
        let (_, scene) = self.get_current_profile_scene();

        scene.theme.background.unwrap_or_default()
    }

    pub fn get_mirrors(&self) -> Vec<crate::spyglass::config::types::Mirror> {
        let (_, scene) = self.get_current_profile_scene();

        scene
            .mirrors
            .clone()
            .into_iter()
            .map(|x| crate::spyglass::config::types::Mirror {
                src: crate::spyglass::config::types::MirrorDim {
                    x: x.src.x,
                    y: x.src.y,
                    w: x.src.w,
                    h: x.src.h,
                },
                dst: crate::spyglass::config::types::MirrorDim {
                    x: x.dst.x,
                    y: x.dst.y,
                    w: x.dst.w,
                    h: x.dst.h,
                },
            })
            .collect()
    }

    pub const fn get_tearing(&self) -> bool {
        self.tearing
    }
}

#[derive(Default, Debug)]
pub struct FlattenedInput {
    pub layout: Option<Arc<String>>,
    pub repeat_rate: Option<i32>,
    pub repeat_delay: Option<i32>,
    pub sensitivity: Option<Sensitivity>,
}

#[derive(Default, Debug)]
pub struct FlattenedTheme {
    pub background: Option<HexColor>,
    pub ninb_anchor: Option<NinbAnchor>,
    pub cursor_theme: Option<Arc<String>>,
    pub cursor_icon: Option<Arc<String>>,
    pub cursor_size: Option<u32>,
}

#[derive(Default, Debug)]
pub struct FlattenedScene {
    pub resolution: Option<Resolution>,
    pub input: FlattenedInput,
    pub theme: FlattenedTheme,
    pub actions: HashMap<(Arc<String>, Gamestate), BindingWithDefinitionSite>,
    pub remaps: Vec<Arc<Remap>>,
    pub mirrors: Vec<Arc<Mirror>>,
    pub images: Vec<Arc<Image>>,
}

impl FlattenedScene {
    fn new<'a>(lower: impl IntoIterator<Item = &'a Self>, s: &Scene) -> Self {
        let mut value = Self::default();

        for scene in lower {
            if let Some(v) = scene.theme.background {
                value.theme.background = Some(v);
            }
            if let Some(v) = scene.theme.ninb_anchor {
                value.theme.ninb_anchor = Some(v);
            }
            if let Some(ref v) = scene.theme.cursor_theme {
                value.theme.cursor_theme = Some(v.clone());
            }
            if let Some(ref v) = scene.theme.cursor_icon {
                value.theme.cursor_icon = Some(v.clone());
            }
            if let Some(v) = scene.theme.cursor_size {
                value.theme.cursor_size = Some(v);
            }
            if let Some(ref v) = scene.input.layout {
                value.input.layout = Some(v.clone());
            }
            if let Some(v) = scene.input.repeat_rate {
                value.input.repeat_rate = Some(v);
            }
            if let Some(v) = scene.input.repeat_delay {
                value.input.repeat_delay = Some(v);
            }
            if let Some(ref v) = scene.input.sensitivity {
                value.input.sensitivity = Some(v.clone());
            }
            if let Some(ref v) = scene.resolution {
                value.resolution = Some(v.clone());
            }

            value.actions.extend(scene.actions.clone());
            value.remaps.extend(scene.remaps.clone());
            value.mirrors.extend(scene.mirrors.clone());
            value.images.extend(scene.images.clone());
        }

        if let Some(ref theme) = s.theme {
            if let Some(v) = theme.background {
                value.theme.background = Some(v);
            }
            if let Some(v) = theme.ninb_anchor {
                value.theme.ninb_anchor = Some(v);
            }
            if let Some(ref v) = theme.cursor_theme {
                value.theme.cursor_theme = Some(v.clone());
            }
            if let Some(ref v) = theme.cursor_icon {
                value.theme.cursor_icon = Some(v.clone());
            }
            if let Some(v) = theme.cursor_size {
                value.theme.cursor_size = Some(v);
            }
        }

        if let Some(ref v) = s.input.layout {
            value.input.layout = Some(v.clone());
        }
        if let Some(v) = s.input.repeat_rate {
            value.input.repeat_rate = Some(v);
        }
        if let Some(v) = s.input.repeat_delay {
            value.input.repeat_delay = Some(v);
        }
        if let Some(ref v) = s.input.sensitivity {
            value.input.sensitivity = Some(v.clone());
        }
        if let Some(ref v) = s.resolution {
            value.resolution = Some(v.clone());
        }

        value.actions.extend(
            s.actions
                .iter()
                .map(|x| ((x.key.clone(), x.when), (x.clone(), s.name.clone()))),
        );
        value.remaps.extend(s.remaps.clone());
        value.mirrors.extend(s.mirrors.clone());
        value.images.extend(s.images.clone());

        value
    }
}

fn resolve_scene_graph(profile: &Profile) -> miette::Result<HashMap<Arc<String>, FlattenedScene>> {
    let scene_name_map = profile
        .scenes
        .iter()
        .map(|x| (x.name.clone(), x))
        .collect::<HashMap<_, _>>();

    // edge weight represents the order of scene extension so later extensions have a higher weight
    let mut digraph = DiGraph::<Arc<String>, usize>::new();

    let node_indexes = scene_name_map
        .clone()
        .into_keys()
        .map(|name| (name.clone(), digraph.add_node(name)))
        .collect::<BiMap<_, _>>();

    for (name, scene) in &scene_name_map {
        let index = node_indexes
            .get_by_left(name)
            .expect("just-inserted node to exist");

        for (weight, extension) in scene.extends.clone().iter().enumerate() {
            let extends_index = node_indexes
                .get_by_left(extension)
                .expect("just-inserted node to exist");

            digraph.add_edge(*extends_index, *index, weight);
        }
    }

    let mut flattened = HashMap::<NodeIndex, FlattenedScene>::new();

    for scene_index in toposort(&digraph, None).map_err(|cycle| {
        miette::miette!(
            help = "A cycle means that a scene depends on itself. You should check your `extend` keywords.",
            "in profile {:?} there is a dependency cycle in involving scene {:?}",
            profile.name,
            node_indexes.get_by_right(&cycle.node_id()).unwrap()
        )
    })? {
        let mut incoming = digraph
            .edges_directed(scene_index, Direction::Incoming)
            .map(|e| (e.source(), e.weight()))
            .collect::<Vec<_>>();

        // order extensions by weight, later higher
        incoming.sort_by_key(|(_, weight)| *weight);

        let scene_name = &digraph[scene_index];

        flattened.insert(
            scene_index,
            FlattenedScene::new(incoming.iter().map(|x| flattened.get(&x.0).unwrap()), scene_name_map.get(scene_name).unwrap()),
        );
    }

    Ok(flattened
        .into_iter()
        .map(|(index, flattened)| {
            (
                node_indexes.get_by_right(&index).unwrap().clone(),
                flattened,
            )
        })
        .collect())
}
