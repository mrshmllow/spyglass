use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

use backend_kdl::schema::{
    ActionStatement, AnchorPosition, Component, ComponentId, ConfigDoc, Input, LayerId, LayerProps,
    MAXIMUM_RESOLUTION_PX, NonNaNFinite, Position, Resolution, Scalar, State, TextSpan, Theme,
    WindowRule,
};
use smithay::utils::{Physical, Point, Rectangle, Size};

use crate::{
    compositor::fit::{self, Align},
    config::{Disposition, GuestWindowEvent, WindowState},
};

#[derive(Debug, Clone, PartialEq)]
pub enum SceneObject {
    Image {
        depth: i32,
        path: PathBuf,
        anchor: Option<AnchorPosition>,
        offset: Point<i32, Physical>,
        size: (Option<i32>, Option<i32>),
    },
    Mirror {
        depth: i32,
        src: Rectangle<i32, Physical>,
        dst: Rectangle<i32, Physical>,
    },
    Overlay {
        depth: i32,
        window_id: u32,
        place: Position,
        opacity: f32,
    },
    Text {
        depth: i32,
        place: Point<i32, Physical>,
        spans: Arc<Vec<TextSpan>>,
    },
}

impl SceneObject {
    #[must_use]
    pub const fn depth(&self) -> i32 {
        match self {
            Self::Image { depth, .. }
            | Self::Mirror { depth, .. }
            | Self::Text { depth, .. }
            | Self::Overlay { depth, .. } => *depth,
        }
    }

    const fn sort_key(&self) -> (i32, Option<u32>) {
        match self {
            Self::Image { depth, .. } | Self::Mirror { depth, .. } | Self::Text { depth, .. } => {
                (*depth, None)
            }
            Self::Overlay {
                depth, window_id, ..
            } => (*depth, Some(*window_id)),
        }
    }
}

#[derive(Debug)]
pub struct ResolvedView {
    pub resolution: Option<(u32, u32)>,
    pub input: Input,
    pub theme: Theme,
    pub clear_remaps: bool,
    pub objects: Vec<SceneObject>,
    pub window_states: HashMap<u32, WindowState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub app_id: String,
    pub title: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RuntimeState {
    pub active_layers: BTreeMap<LayerId, Option<Instant>>,
    pub game_state: State,

    /// maps each physically held source key/button to the effective key/button it holds
    pub keys_held: BTreeMap<u32, u32>,

    pub windows: BTreeMap<u32, WindowInfo>,

    pub(crate) pending_spawns: Vec<(String, Vec<String>, Option<Arc<String>>)>,
}

fn active_layer_props<'a>(
    compiled: &'a ConfigDoc,
    state: &RuntimeState,
) -> impl Iterator<Item = &'a LayerProps> {
    std::iter::once(&compiled.base)
        .chain(
            state
                .active_layers
                .keys()
                .map(|id| &compiled.layers[id.0].props),
        )
        .chain(
            compiled
                .while_layers
                .iter()
                .filter(|(cond, _)| state.game_state.contains(*cond))
                .map(|(_, props)| props),
        )
}

fn saturate_i32(v: u32) -> i32 {
    i32::try_from(v).unwrap_or(i32::MAX)
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn resolve_scalar(scalar: Scalar<u32>, outer: Size<i32, Physical>) -> u32 {
    let (base, percent) = match scalar {
        Scalar::Px(px) => return px,
        Scalar::WPercent(p) => (outer.w, p.get()),
        Scalar::HPercent(p) => (outer.h, p.get()),
    };

    (f64::from(base) * percent / 100.0)
        .round()
        .clamp(0.0, f64::from(u32::MAX)) as u32
}

#[expect(clippy::cast_possible_truncation)]
fn resolve_offset(scalar: Scalar<i32>, outer: Size<i32, Physical>) -> i32 {
    let (base, percent) = match scalar {
        Scalar::Px(px) => return px,
        Scalar::WPercent(p) => (outer.w, p.get()),
        Scalar::HPercent(p) => (outer.h, p.get()),
    };

    (f64::from(base) * percent / 100.0)
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

fn resolve_resolution(res: &Resolution, canvas_size: Size<i32, Physical>) -> (u32, u32) {
    let full = NonNaNFinite::try_from(100.0).unwrap();
    let w = res.w.unwrap_or(Scalar::WPercent(full));
    let h = res.h.unwrap_or(Scalar::HPercent(full));
    (
        resolve_scalar(w, canvas_size).clamp(u32::MIN, MAXIMUM_RESOLUTION_PX),
        resolve_scalar(h, canvas_size).clamp(u32::MIN, MAXIMUM_RESOLUTION_PX),
    )
}

pub fn resolve_rect(
    anchor_pos: Option<AnchorPosition>,
    offset: Point<i32, Physical>,
    size: Size<i32, Physical>,
    outer: Size<i32, Physical>,
) -> Rectangle<i32, Physical> {
    let mut rect = fit::anchor(
        Align::from_anchor(anchor_pos.unwrap_or(AnchorPosition::TopLeft)),
        Rectangle::from_size(outer),
        size,
    );
    rect.loc += offset;
    rect
}

/// check if the given rule matches a title and id by regex
pub fn window_rule_matches(rule: &WindowRule, info: &WindowInfo) -> bool {
    rule.r#match.title.is_match(&info.title) && rule.r#match.app_id.is_match(&info.app_id)
}

fn deactivate_group_peers(compiled: &ConfigDoc, state: &mut RuntimeState, layer: LayerId) -> bool {
    let Some(current_group) = compiled.layers.get(layer.0).and_then(|l| l.group.as_ref()) else {
        return false;
    };

    let before = state.active_layers.len();
    state.active_layers.retain(|&id, _| {
        id == layer || compiled.layers[id.0].group.as_ref() != Some(current_group)
    });
    state.active_layers.len() != before
}

pub fn apply_statements(
    compiled: &ConfigDoc,
    state: &mut RuntimeState,
    statements: &[ActionStatement],
    now: Instant,
) -> bool {
    let mut changed = false;

    for stmt in statements {
        match *stmt {
            ActionStatement::EnableLayer {
                layer,
                duration: Some(duration),
            } => {
                if matches!(state.active_layers.get(&layer), Some(None)) {
                    continue;
                }

                changed |= deactivate_group_peers(compiled, state, layer);

                if duration.is_zero() {
                    changed |= state.active_layers.remove(&layer).is_some();
                } else if let Some(deadline) = now.checked_add(duration) {
                    let prev = state.active_layers.insert(layer, Some(deadline));
                    changed |= prev.is_none();
                }
            }
            ActionStatement::EnableLayer {
                layer,
                duration: None,
            } => {
                changed |= deactivate_group_peers(compiled, state, layer);
                let prev = state.active_layers.insert(layer, None);
                changed |= !matches!(prev, Some(None));
            }
            ActionStatement::DisableLayer { layer } => {
                changed |= state.active_layers.remove(&layer).is_some();
            }
            ActionStatement::ToggleLayer { layer } => {
                if state.active_layers.remove(&layer).is_none() {
                    deactivate_group_peers(compiled, state, layer);
                    state.active_layers.insert(layer, None);
                }
                changed = true;
            }
            ActionStatement::Spawn {
                ref once_key,
                ref command,
                ref arguments,
            } => {
                state
                    .pending_spawns
                    .push((command.clone(), arguments.clone(), once_key.clone()));
                changed = true;
            }
        }
    }

    changed
}

pub fn apply_action(
    compiled: &ConfigDoc,
    state: &mut RuntimeState,
    id: u32,
    now: Instant,
) -> (Disposition, bool) {
    let Some(action) = usize::try_from(id)
        .ok()
        .and_then(|i| compiled.actions.get(i))
    else {
        return (Disposition::PassThrough, false);
    };

    let disposition = if action.passthrough.unwrap_or(false) {
        Disposition::PassThrough
    } else {
        Disposition::Consume
    };

    let changed = apply_statements(compiled, state, &action.statements, now);

    (disposition, changed)
}

pub fn apply_window_event(state: &mut RuntimeState, ev: GuestWindowEvent) -> bool {
    match ev {
        GuestWindowEvent::Opened { id, app_id, title } => {
            state.windows.insert(
                id,
                WindowInfo {
                    app_id: app_id.unwrap_or_default(),
                    title: title.unwrap_or_default(),
                },
            );
            true
        }
        GuestWindowEvent::Updated { id, app_id, title } => {
            state.windows.get_mut(&id).is_some_and(|existing| {
                let next = WindowInfo {
                    app_id: app_id.unwrap_or_default(),
                    title: title.unwrap_or_default(),
                };
                let diff = *existing != next;
                *existing = next;
                diff
            })
        }
        GuestWindowEvent::Closed(id) => state.windows.remove(&id).is_some(),
    }
}

fn resolve_uses<'a, T: IntoIterator<Item = ComponentId>>(
    uses: T,
    components: &'a [Component],
    windows: &BTreeMap<u32, WindowInfo>,
    used_visuals: &mut BTreeSet<ComponentId>,
    matched_windows: &mut BTreeMap<u32, (ComponentId, &'a WindowRule)>,
) {
    for id in uses {
        let Some(component) = components.get(id.0) else {
            continue;
        };

        match component {
            Component::Image(_) | Component::Mirror(_) | Component::Text(_) => {
                used_visuals.insert(id);
            }
            Component::WindowRule(rule) => {
                for (&window_id, info) in windows {
                    if window_rule_matches(rule, info) {
                        matched_windows.insert(window_id, (id, rule));
                    }
                }
            }
        }
    }
}

fn resolve_window_states(
    compiled: &ConfigDoc,
    windows: &BTreeMap<u32, WindowInfo>,
    matched_windows: &BTreeMap<u32, (ComponentId, &WindowRule)>,
    objects: &mut Vec<SceneObject>,
) -> HashMap<u32, WindowState> {
    let mut window_states = HashMap::with_capacity(windows.len());

    for (&window_id, info) in windows {
        if let Some((_, rule)) = matched_windows.get(&window_id) {
            objects.push(SceneObject::Overlay {
                depth: rule.depth,
                window_id,
                place: rule.place,
                opacity: rule.opacity,
            });
            window_states.insert(
                window_id,
                WindowState {
                    visible: true,
                    opacity: rule.opacity,
                    anchor: Some(rule.place),
                },
            );
        } else if compiled.components.iter().any(|component| {
            matches!(
                component,
                Component::WindowRule(rule) if window_rule_matches(rule, info)
            )
        }) {
            window_states.insert(
                window_id,
                WindowState {
                    visible: false,
                    opacity: 1.0,
                    anchor: None,
                },
            );
        }
    }

    window_states
}

fn resolve_objects(
    compiled: &ConfigDoc,
    layers: &[&LayerProps],
    state: &RuntimeState,
    guest_size: Size<i32, Physical>,
    canvas_size: Size<i32, Physical>,
) -> (Vec<SceneObject>, HashMap<u32, WindowState>) {
    let mut used_visuals: BTreeSet<ComponentId> = BTreeSet::new();
    let mut matched_windows: BTreeMap<u32, (ComponentId, &WindowRule)> = BTreeMap::new();

    for layer in layers {
        resolve_uses(
            layer.uses.iter().copied(),
            &compiled.components,
            &state.windows,
            &mut used_visuals,
            &mut matched_windows,
        );
    }

    let mut objects = Vec::with_capacity(used_visuals.len() + matched_windows.len());

    for id in used_visuals {
        match compiled.components.get(id.0) {
            Some(Component::Image(img)) => {
                let w = img
                    .dst
                    .w
                    .map(|val| saturate_i32(resolve_scalar(val, canvas_size)));
                let h = img
                    .dst
                    .h
                    .map(|val| saturate_i32(resolve_scalar(val, canvas_size)));
                let offset = Point::new(
                    resolve_offset(img.dst.x, canvas_size),
                    resolve_offset(img.dst.y, canvas_size),
                );

                objects.push(SceneObject::Image {
                    depth: img.depth,
                    path: img.path.clone(),
                    anchor: img.dst.anchor,
                    offset,
                    size: (w, h),
                });
            }
            Some(Component::Mirror(mirror)) => {
                let src_size = Size::new(
                    saturate_i32(resolve_scalar(mirror.src.w, guest_size)),
                    saturate_i32(resolve_scalar(mirror.src.h, guest_size)),
                );
                let src_offset = Point::new(
                    resolve_offset(mirror.src.x, guest_size),
                    resolve_offset(mirror.src.y, guest_size),
                );
                let src = resolve_rect(mirror.src.anchor, src_offset, src_size, guest_size);

                let dst_w = mirror.dst.w.map_or(src.size.w, |val| {
                    saturate_i32(resolve_scalar(val, canvas_size))
                });
                let dst_h = mirror.dst.h.map_or(src.size.h, |val| {
                    saturate_i32(resolve_scalar(val, canvas_size))
                });
                let dst_offset = Point::new(
                    resolve_offset(mirror.dst.x, canvas_size),
                    resolve_offset(mirror.dst.y, canvas_size),
                );
                let dst = resolve_rect(
                    mirror.dst.anchor,
                    dst_offset,
                    Size::new(dst_w, dst_h),
                    canvas_size,
                );

                objects.push(SceneObject::Mirror {
                    depth: mirror.depth,
                    src,
                    dst,
                });
            }
            Some(Component::Text(text)) => {
                let offset = Point::new(
                    resolve_offset(text.place.x, canvas_size),
                    resolve_offset(text.place.y, canvas_size),
                );
                let place = resolve_rect(
                    Some(text.place.anchor),
                    offset,
                    Size::new(0, 0),
                    canvas_size,
                )
                .loc;

                objects.push(SceneObject::Text {
                    depth: text.depth,
                    place,
                    spans: text.spans.clone(),
                });
            }
            Some(Component::WindowRule(_)) | None => {}
        }
    }

    let window_states =
        resolve_window_states(compiled, &state.windows, &matched_windows, &mut objects);

    objects.sort_by_key(SceneObject::sort_key);
    (objects, window_states)
}

impl ResolvedView {
    pub fn evaluate(
        compiled: &ConfigDoc,
        state: &RuntimeState,
        canvas_size: Size<i32, Physical>,
    ) -> Self {
        let active_layers = active_layer_props(compiled, state).collect::<Vec<_>>();
        Self::evaluate_layers(compiled, &active_layers, state, canvas_size)
    }

    pub fn evaluate_layer(
        compiled: &ConfigDoc,
        layer: Option<LayerId>,
        state: &RuntimeState,
        canvas_size: Size<i32, Physical>,
    ) -> Self {
        let mut active_layers = vec![&compiled.base];
        if let Some(layer) = layer.and_then(|id| compiled.layers.get(id.0)) {
            active_layers.push(&layer.props);
        }
        Self::evaluate_layers(compiled, &active_layers, state, canvas_size)
    }

    fn evaluate_layers(
        compiled: &ConfigDoc,
        active_layers: &[&LayerProps],
        state: &RuntimeState,
        canvas_size: Size<i32, Physical>,
    ) -> Self {
        let mut input = Input::default();
        let mut theme = Theme::default();
        let mut res_w = None;
        let mut res_h = None;
        let mut clear_remaps = false;

        for layer in active_layers {
            if let Some(ref layer_input) = layer.input {
                if let Some(ref layout) = layer_input.layout {
                    input.layout.clone_from(layout);
                }
                if let Some(repeat_rate) = layer_input.repeat_rate {
                    input.repeat_rate = repeat_rate;
                }
                if let Some(repeat_delay) = layer_input.repeat_delay {
                    input.repeat_delay = repeat_delay;
                }
                if let Some(sensitivity) = layer_input.sensitivity {
                    input.sensitivity = sensitivity;
                }
            }

            if let Some(ref layer_theme) = layer.theme {
                if let Some(background) = layer_theme.background {
                    theme.background = background;
                }
                if let Some(ref cursor_theme) = layer_theme.cursor_theme {
                    theme.cursor_theme = Some(cursor_theme.clone());
                }
                if let Some(ref cursor_icon) = layer_theme.cursor_icon {
                    theme.cursor_icon = Some(cursor_icon.clone());
                }
                if let Some(cursor_size) = layer_theme.cursor_size {
                    theme.cursor_size = Some(cursor_size);
                }
            }

            if let Some(ref layer_res) = layer.resolution {
                if let Some(w) = layer_res.w {
                    res_w = Some(w);
                }
                if let Some(h) = layer_res.h {
                    res_h = Some(h);
                }
            }

            clear_remaps |= layer.clear_remaps;
        }

        let resolution = (res_w.is_some() || res_h.is_some()).then(|| {
            let res = Resolution { w: res_w, h: res_h };
            resolve_resolution(&res, canvas_size)
        });
        let guest_size = resolution.map_or_else(
            || Size::new(canvas_size.w.max(0), canvas_size.h.max(0)),
            |(w, h)| Size::new(saturate_i32(w), saturate_i32(h)),
        );
        let (objects, window_states) =
            resolve_objects(compiled, active_layers, state, guest_size, canvas_size);

        Self {
            resolution,
            input,
            theme,
            clear_remaps,
            objects,
            window_states,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_float_relative_units() {
        let outer = Size::new(1920, 1080);
        let nf = |v: f64| NonNaNFinite::try_from(v).unwrap();

        assert_eq!(resolve_scalar(Scalar::Px(384), outer), 384);
        assert_eq!(resolve_scalar(Scalar::WPercent(nf(12.5)), outer), 240);
        assert_eq!(resolve_scalar(Scalar::HPercent(nf(28.5)), outer), 308);

        assert_eq!(resolve_offset(Scalar::Px(-10), outer), -10);
        assert_eq!(resolve_offset(Scalar::WPercent(nf(-2.5)), outer), -48);
        assert_eq!(resolve_offset(Scalar::HPercent(nf(12.5)), outer), 135);

        let res = Resolution {
            w: Some(Scalar::HPercent(nf(28.5))),
            h: None,
        };
        assert_eq!(resolve_resolution(&res, outer), (308, 1080));
    }

    #[test]
    fn resolution_above_max_dim() {
        assert_eq!(
            resolve_resolution(
                &Resolution {
                    w: Some(Scalar::Px(16385)),
                    h: None,
                },
                Size::new(1920, 1080),
            ),
            (16384, 1080)
        );

        assert_eq!(
            resolve_resolution(
                &Resolution {
                    w: None,
                    h: Some(Scalar::Px(16385)),
                },
                Size::new(1920, 1080),
            ),
            (1920, 16384)
        );

        assert_eq!(
            resolve_resolution(
                &Resolution {
                    w: None,
                    h: Some(Scalar::HPercent(NonNaNFinite::try_from(10_000.0).unwrap())),
                },
                Size::new(1920, 1080),
            ),
            (1920, 16384)
        );

        assert_eq!(
            resolve_resolution(
                &Resolution {
                    w: Some(Scalar::HPercent(NonNaNFinite::try_from(10_000.0).unwrap())),
                    h: None,
                },
                Size::new(1920, 1080),
            ),
            (16384, 1080)
        );
    }
}
