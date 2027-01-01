use egui::{Color32, Frame, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use hex_color::HexColor;
use tracing::error;

use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

use backend_kdl::{
    schema::{
        AnchorPosition, COLOUR_KEY_DEFAULT_TOLERANCE, ColourKeys, Component, ComponentId,
        ConfigDoc, LayerId, NonNaNFinite, Scalar, WindowMatch,
    },
    types::COLOUR_KEY_MAX_MAPS,
};

use egui::{AsIdSalt, WidgetText, emath::Numeric};

use regex::Regex;
use smithay::utils::{Physical, Size};

use crate::{config::ConfigEngine, ui::about::About};

pub struct ConfigDraft {
    _baseline: ConfigDoc,
    current: ConfigDoc,
    _gesture_start: Option<ConfigDoc>,

    selected_layer: LayerId,
    selected_component: Option<ComponentId>,
}

#[derive(Default)]
pub struct VisualEditor {
    // items: Vec<String>,
    draft: Option<ConfigDraft>,
    pending_file_pick: Option<(ComponentId, mpsc::Receiver<Option<PathBuf>>)>,
    pending_colour_pick: Option<((ComponentId, usize), mpsc::Receiver<Option<[u8; 3]>>)>,

    about: Option<About>,
    about_open: bool,
}

impl ConfigDraft {
    fn new(doc: ConfigDoc) -> Self {
        Self {
            _baseline: doc.clone(),
            current: doc,
            _gesture_start: None,
            selected_component: None,
            selected_layer: LayerId(0),
        }
    }

    const fn selected_layer_id(&self) -> Option<LayerId> {
        if self.selected_layer.0 < self.current.layers.len() {
            Some(self.selected_layer)
        } else {
            None
        }
    }
}

pub enum EditorOutcome {
    SetPreview {
        doc: ConfigDoc,
        layer: Option<LayerId>,
    },
    SetDebug(bool),
    Commit(ConfigDoc),
    Quit,
    Continue,
}

#[derive(Hash, Debug)]
enum ComponentRow {
    Minecraft,
    Component(ComponentId),
}

enum MenuBarOption {
    Quit,
    Save,
    SetDebug(bool),
}

type ComponentTableResponse = (Option<(usize, usize)>, Option<(ComponentId, bool)>);

impl VisualEditor {
    pub fn enter(&mut self, config: &mut ConfigEngine) {
        let draft = self
            .draft
            .get_or_insert_with(|| ConfigDraft::new(config.doc().clone()));
        config.preview(draft.current.clone(), draft.selected_layer_id());
    }

    #[expect(clippy::cast_precision_loss)]
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        preview: (egui::TextureId, Size<i32, Physical>),
        config: &ConfigEngine,
    ) -> EditorOutcome {
        let draft = self
            .draft
            .get_or_insert_with(|| ConfigDraft::new(config.doc().clone()));

        let mut preview_dirty = false;

        if let Some((target_id, rx)) = &self.pending_file_pick {
            match rx.try_recv() {
                Ok(Some(path)) => {
                    let target_id = *target_id;
                    self.pending_file_pick = None;
                    if let Some(Component::Image(image)) =
                        draft.current.components.get_mut(target_id.0)
                    {
                        image.path = path;
                        preview_dirty = true;
                    }
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending_file_pick = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(((target_id, key_index), rx)) = &self.pending_colour_pick {
            let key_index = *key_index;

            match rx.try_recv() {
                Ok(Some(colour)) => {
                    let target_id = *target_id;
                    self.pending_colour_pick = None;

                    if let Some(Component::Mirror(mirror)) =
                        draft.current.components.get_mut(target_id.0)
                        && let Some((key, ..)) = mirror.colour_keys.get_mut(key_index)
                    {
                        *key = HexColor::rgb(colour[0], colour[1], colour[2]);
                        preview_dirty = true;
                    }
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending_colour_pick = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        let mut debug_toggled = None;

        match Self::menu_bar(
            ui,
            &mut self.about,
            &mut self.about_open,
            &mut draft.current.debug,
        ) {
            Some(MenuBarOption::Save) => return EditorOutcome::Commit(draft.current.clone()),
            Some(MenuBarOption::Quit) => return EditorOutcome::Quit,
            Some(MenuBarOption::SetDebug(enabled)) => debug_toggled = Some(enabled),
            None => {}
        }

        let red = Color32::from_rgb(220, 60, 60);
        Frame::new()
            .fill(red.gamma_multiply(0.15))
            .stroke(Stroke::new(1.0, red))
            .corner_radius(6)
            .inner_margin(10)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("This feature is in development.").strong());
                });
            });

        Self::about(ui, &mut self.about, &mut self.about_open);

        egui::Panel::left("layer_components_panel")
            .resizable(true)
            .default_size(500.0)
            .size_range(150.0..=500.0)
            .show(ui, |ui| {
                // without this, the resizable panels are broken.
                ui.set_min_width(ui.available_width());

                preview_dirty |= egui::Panel::top("components_panel")
                    .resizable(true)
                    .default_size(200.0)
                    .size_range(50.0..=600.0)
                    .show(ui, |ui| {
                        ui.set_min_height(ui.available_height());
                        Self::layer_panel(ui, draft)
                    })
                    .inner;

                preview_dirty |= egui::CentralPanel::default()
                    .show(ui, |ui| Self::component_panel(ui, draft))
                    .inner;
            });

        egui::Panel::right("property_panel")
            .resizable(true)
            .default_size(600.0)
            .size_range(150.0..=600.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());

                preview_dirty |= Self::component_properties_panel(
                    ui,
                    draft,
                    &mut self.pending_file_pick,
                    &mut self.pending_colour_pick,
                );
            });

        egui::CentralPanel::default().show(ui, |ui| {
            let available = ui.available_rect_before_wrap();
            let canvas_size = egui::vec2(preview.1.w as f32, preview.1.h as f32);
            let scale = (available.width() / canvas_size.x)
                .min(available.height() / canvas_size.y)
                .min(1.0); // matches shrink_to_fit(); drop .min(1.0) to allow upscaling
            let preview_rect =
                egui::Rect::from_center_size(available.center(), canvas_size * scale);
            egui::Image::new(egui::load::SizedTexture::new(preview.0, canvas_size))
                .paint_at(ui, preview_rect);
        });

        if let Some(enabled) = debug_toggled {
            EditorOutcome::SetDebug(enabled)
        } else if preview_dirty {
            EditorOutcome::SetPreview {
                doc: draft.current.clone(),
                layer: draft.selected_layer_id(),
            }
        } else {
            EditorOutcome::Continue
        }
    }

    fn about(ui: &egui::Ui, about: &mut Option<About>, about_open: &mut bool) {
        if let Some(about) = about.as_mut() {
            egui::Window::new("About Spyglass")
                .resizable(true)
                .open(about_open)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .movable(true)
                .show(ui, |ui| {
                    about.ui(ui);
                });
        }
    }

    fn menu_bar(
        ui: &mut egui::Ui,
        about: &mut Option<About>,
        about_open: &mut bool,
        debug_open: &mut bool,
    ) -> Option<MenuBarOption> {
        let menu_bar = egui::MenuBar::new().ui(ui, |ui| {
            if let Some(option) = ui
                .menu_button("Spyglass", |ui| {
                    if ui.checkbox(debug_open, "Show Debug Window").changed() {
                        return Some(MenuBarOption::SetDebug(*debug_open));
                    }

                    ui.hyperlink_to(
                        "Report Issue",
                        "https://github.com/mrshmllow/spyglass/issues/new",
                    );

                    ui.hyperlink_to("Documentation", "https://mrshmllow.github.io/spyglass/");

                    if ui.button("About").clicked() {
                        *about = Some(About::default());
                        *about_open = true;
                    }

                    None
                })
                .inner
                .flatten()
            {
                return Some(option);
            }

            ui.menu_button("File", |ui| {
                if ui.button("Save").clicked() {
                    return Some(MenuBarOption::Save);
                }

                if ui.button("Close Visual Editor").clicked() {
                    return Some(MenuBarOption::Quit);
                }

                None
            })
            .inner
            .flatten()
        });

        menu_bar.inner
    }

    fn layer_panel(ui: &mut egui::Ui, draft: &mut ConfigDraft) -> bool {
        ui.heading("Layers");

        let mut changed = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (id, layer) in draft.current.layers.iter().enumerate() {
                changed |= ui
                    .radio_value(&mut draft.selected_layer, LayerId(id), layer.name.as_str())
                    .changed();
            }
        });

        changed
    }

    fn component_panel(ui: &mut egui::Ui, draft: &mut ConfigDraft) -> bool {
        let mut order: Vec<ComponentRow> = std::iter::once(ComponentRow::Minecraft)
            .chain(
                draft
                    .current
                    .components
                    .iter()
                    .enumerate()
                    .map(|(id, _)| ComponentRow::Component(ComponentId(id))),
            )
            .collect();

        order.sort_by_key(|id| match id {
            ComponentRow::Minecraft => std::cmp::Reverse(0),
            ComponentRow::Component(component_id) => {
                std::cmp::Reverse(draft.current.components[component_id.0].depth())
            }
        });

        ui.heading("Components");

        let (moved, toggled) = Self::component_table(ui, draft, &order);

        let toggled_dirty = if let Some((component_id, enabled)) = toggled
            && let Some(layer) = draft.current.layers.get_mut(draft.selected_layer.0)
        {
            if enabled {
                if !layer.props.uses.contains(&component_id) {
                    layer.props.uses.push(component_id);
                }
            } else {
                layer.props.uses.retain(|&id| id != component_id);
            }

            true
        } else {
            false
        };

        let moved_dirty = if let Some((from, to)) = moved
            && from != to
        {
            let item = order.remove(from);
            order.insert(to, item);

            let minecraft_pos = order
                .iter()
                .position(|idx| matches!(idx, ComponentRow::Minecraft))
                .and_then(|pos| i32::try_from(pos).ok())
                .unwrap_or(0);

            for (pos, item) in order.iter().enumerate() {
                if let ComponentRow::Component(id) = item
                    && let Ok(pos) = i32::try_from(pos)
                {
                    draft.current.components[id.0].set_depth(minecraft_pos - pos);
                }
            }

            true
        } else {
            false
        };

        toggled_dirty || moved_dirty
    }

    fn component_table(
        ui: &mut egui::Ui,
        draft: &mut ConfigDraft,
        order: &[ComponentRow],
    ) -> ComponentTableResponse {
        let mut moved = None;
        let mut toggled = None;
        let selected_layer_uses = draft
            .current
            .layers
            .get(draft.selected_layer.0)
            .map(|layer| layer.props.uses.as_slice());

        ui.style_mut().interaction.selectable_labels = false;

        TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click_and_drag())
            .column(Column::auto())
            .column(Column::remainder())
            .header(20.0, |mut header| {
                header.col(|ui| {
                    ui.label("Name");
                });
                header.col(|ui| {
                    ui.label("Enable in Layer");
                });
            })
            .body(|mut body| {
                for (i, component) in order.iter().enumerate() {
                    let row_component_id = match component {
                        ComponentRow::Minecraft => None,
                        ComponentRow::Component(id) => Some(*id),
                    };

                    body.row(28.0, |mut row| {
                        row.set_selected(
                            row_component_id.is_some()
                                && draft.selected_component == row_component_id,
                        );
                        row.col(|ui| {
                            ui.label(match component {
                                ComponentRow::Minecraft => "Minecraft",
                                ComponentRow::Component(component_id) => {
                                    draft.current.components[component_id.0].name()
                                }
                            });
                        });

                        let mut disabled_base_hover = false;
                        row.col(|ui| {
                            if let ComponentRow::Component(component_id) = component {
                                let in_base = draft.current.base.uses.contains(component_id);
                                let mut enabled = in_base
                                    || selected_layer_uses
                                        .is_some_and(|uses| uses.contains(component_id));
                                let resp = ui
                                    .add_enabled_ui(
                                        selected_layer_uses.is_some() && !in_base,
                                        |ui| ui.checkbox(&mut enabled, ""),
                                    )
                                    .inner;

                                disabled_base_hover = in_base && resp.contains_pointer();
                                if resp.changed() {
                                    toggled = Some((*component_id, enabled));
                                }
                            }
                        });

                        let mut r = row.response();
                        if r.clicked() {
                            draft.selected_component = row_component_id;
                        }
                        if disabled_base_hover {
                            r = r.on_hover_text("Component enabled at the top level.");
                        }
                        r.dnd_set_drag_payload(i);

                        if let Some(from) = r.dnd_hover_payload::<usize>()
                            && *from != i
                        {
                            let y = if *from < i {
                                r.rect.bottom()
                            } else {
                                r.rect.top()
                            };
                            r.ctx.layer_painter(r.layer_id).hline(
                                r.rect.x_range(),
                                y,
                                egui::Stroke::new(2.0, egui::Color32::LIGHT_BLUE),
                            );
                        }

                        if let Some(from) = r.dnd_release_payload::<usize>() {
                            moved = Some((*from, i));
                        }
                    });
                }
            });

        (moved, toggled)
    }

    fn component_properties_panel(
        ui: &mut egui::Ui,
        draft: &mut ConfigDraft,
        pending_file_pick: &mut Option<(ComponentId, mpsc::Receiver<Option<PathBuf>>)>,
        pending_colour_pick: &mut Option<((ComponentId, usize), mpsc::Receiver<Option<[u8; 3]>>)>,
    ) -> bool {
        let Some(id) = draft.selected_component else {
            return false;
        };

        let selected = &mut draft.current.components[id.0];
        let valid_name = selected.name().clone();
        let name = Arc::make_mut(selected.name());

        let mut preview_dirty = false;

        ui.group(|ui| {
            ui.heading("Component Properties");

            ui.label("Name");
            let name_resp = ui.text_edit_singleline(name);

            if name_resp.changed() {
                if name.is_empty() {
                    *name = valid_name.to_string();
                } else {
                    preview_dirty = true;
                }
            }
        });

        match selected {
            Component::Image(image) => {
                ui.group(|ui| {
                    ui.heading("Image Properties");

                    ui.label(format!("Image: {}", image.path.display()));

                    if ui
                        .add_enabled(pending_file_pick.is_none(), egui::Button::new("Open file…"))
                        .clicked()
                    {
                        let (tx, rx) = mpsc::channel();
                        *pending_file_pick = Some((id, rx));
                        std::thread::spawn(move || {
                            let picked = pollster::block_on(
                                rfd::AsyncFileDialog::new()
                                    .add_filter("Images", &["png", "jpg", "webp"])
                                    .pick_file(),
                            )
                            .map(|file| file.path().to_path_buf());

                            let _ = tx.send(picked);
                        });
                    }
                });

                preview_dirty |= Self::placement_implicit(ui, &mut image.dst, "image.dst");
            }
            Component::Mirror(mirror) => {
                preview_dirty |= Self::placement(ui, &mut mirror.src, "mirror.src");
                preview_dirty |= Self::placement_implicit(ui, &mut mirror.dst, "mirror.dst");
                preview_dirty |=
                    Self::mirror_keys(ui, &mut mirror.colour_keys, pending_colour_pick, &id);
            }
            Component::WindowRule(rule) => {
                preview_dirty |= Self::rule_position(ui, &mut rule.place, &mut rule.opacity);
                preview_dirty |= Self::rule_match(ui, &mut rule.r#match);
            }
            Component::Text(_) => {
                // todo
            }
        }

        preview_dirty
    }

    fn rule_match(ui: &mut egui::Ui, r#match: &mut WindowMatch) -> bool {
        let mut dirty = false;

        ui.group(|ui| {
            ui.heading("Window Rule");

            ui.horizontal(|ui| {
                ui.label("Title Regex (Unimplemented Field)");
                dirty |= Self::regex_input(ui, &mut r#match.title);
            });

            ui.horizontal(|ui| {
                ui.label("appid Regex (Unimplemented Field)");
                dirty |= Self::regex_input(ui, &mut r#match.app_id);
            });
        });

        dirty
    }

    fn regex_input(ui: &mut egui::Ui, _input: &mut Regex) -> bool {
        ui.add(
            egui::TextEdit::singleline(&mut String::new())
                .hint_text("regex...")
                .desired_width(f32::INFINITY),
        )
        .changed()
    }

    fn rule_position(
        ui: &mut egui::Ui,
        position: &mut backend_kdl::schema::Position,
        opacity: &mut f32,
    ) -> bool {
        let mut preview_dirty = false;
        ui.group(|ui| {
            ui.heading("Placement");

            preview_dirty |=
                Self::required_anchor_selector(ui, &mut position.anchor, "rule-placement");

            ui.horizontal(|ui| {
                ui.label("X Offset");
                preview_dirty |= ui
                    .add(egui::DragValue::new(&mut position.x).suffix(ScalarUnit::Px.suffix()))
                    .changed();
            });
            ui.horizontal(|ui| {
                ui.label("Y Offset");
                preview_dirty |= ui
                    .add(egui::DragValue::new(&mut position.y).suffix(ScalarUnit::Px.suffix()))
                    .changed();
            });

            ui.horizontal(|ui| {
                ui.label("Opacity");
                preview_dirty |= ui
                    .add(
                        egui::Slider::new(opacity, 0.0..=1.0)
                            .custom_formatter(|n, _| format!("{:.1}%", n * 100.0))
                            .custom_parser(|s| {
                                s.trim()
                                    .trim_end_matches('%')
                                    .parse::<f64>()
                                    .ok()
                                    .map(|n| n / 100.0)
                            }),
                    )
                    .changed();
            });
        });

        preview_dirty
    }

    fn placement(
        ui: &mut egui::Ui,
        value: &mut backend_kdl::schema::Rect<Scalar<u32>>,
        salt: impl AsIdSalt + Copy,
    ) -> bool {
        let mut preview_dirty = false;
        ui.group(|ui| {
            ui.heading("Source");

            preview_dirty |= Self::anchor_selector(ui, &mut value.anchor, (salt, "anchor"));
            preview_dirty |= Self::required_value(ui, &mut value.x, "X", (salt, "x"));
            preview_dirty |= Self::required_value(ui, &mut value.y, "Y", (salt, "y"));
            preview_dirty |= Self::required_value(ui, &mut value.w, "Width", (salt, "w"));
            preview_dirty |= Self::required_value(ui, &mut value.h, "Height", (salt, "h"));
        });

        preview_dirty
    }

    fn anchor_selector(
        ui: &mut egui::Ui,
        value: &mut Option<AnchorPosition>,
        salt: impl AsIdSalt,
    ) -> bool {
        let mut dirty = false;

        egui::ComboBox::new(salt, "Anchor")
            .selected_text(
                value
                    .as_mut()
                    .map_or_else(|| "No Anchor".to_string(), |anchor| format!("{anchor:?}")),
            )
            .show_ui(ui, |ui| {
                dirty |= ui.selectable_value(value, None, "No Anchor").changed();

                for anchor in [
                    AnchorPosition::TopLeft,
                    AnchorPosition::Top,
                    AnchorPosition::TopRight,
                    AnchorPosition::Left,
                    AnchorPosition::Right,
                    AnchorPosition::BottomLeft,
                    AnchorPosition::BottomRight,
                    AnchorPosition::Bottom,
                    AnchorPosition::Center,
                ] {
                    dirty |= ui
                        .selectable_value(value, Some(anchor), format!("{anchor:?}"))
                        .changed();
                }
            });

        dirty
    }

    fn required_anchor_selector(
        ui: &mut egui::Ui,
        value: &mut AnchorPosition,
        salt: impl AsIdSalt,
    ) -> bool {
        let mut dirty = false;

        egui::ComboBox::new(salt, "Anchor")
            .selected_text(format!("{value:?}"))
            .show_ui(ui, |ui| {
                for anchor in [
                    AnchorPosition::TopLeft,
                    AnchorPosition::Top,
                    AnchorPosition::TopRight,
                    AnchorPosition::Left,
                    AnchorPosition::Right,
                    AnchorPosition::BottomLeft,
                    AnchorPosition::BottomRight,
                    AnchorPosition::Bottom,
                    AnchorPosition::Center,
                ] {
                    dirty |= ui
                        .selectable_value(value, anchor, format!("{anchor:?}"))
                        .changed();
                }
            });

        dirty
    }

    fn placement_implicit(
        ui: &mut egui::Ui,
        value: &mut backend_kdl::schema::Rect<Option<Scalar<u32>>>,
        salt: impl AsIdSalt + Copy,
    ) -> bool {
        let mut preview_dirty = false;
        ui.group(|ui| {
            ui.heading("Placement");

            preview_dirty |= Self::anchor_selector(ui, &mut value.anchor, (salt, "placement"));
            preview_dirty |= Self::required_value(ui, &mut value.x, "X", (salt, "x"));
            preview_dirty |= Self::required_value(ui, &mut value.y, "Y", (salt, "y"));
            preview_dirty |= Self::optional_value(ui, &mut value.w, "Override Width", (salt, "w"));
            preview_dirty |= Self::optional_value(ui, &mut value.h, "Override Height", (salt, "h"));
        });

        preview_dirty
    }

    fn scalar_editor<T: Numeric + Copy>(
        ui: &mut egui::Ui,
        value: &mut Scalar<T>,
        salt: impl AsIdSalt,
    ) -> bool {
        let mut dirty = false;

        let unit = ScalarUnit::of(value);
        dirty |= match value {
            Scalar::Px(v) => ui
                .add(egui::DragValue::new(v).suffix(unit.suffix()))
                .changed(),
            Scalar::WPercent(v) | Scalar::HPercent(v) => {
                let mut raw = v.get();
                let changed = ui
                    .add(
                        egui::DragValue::new(&mut raw)
                            .speed(0.1)
                            .suffix(unit.suffix()),
                    )
                    .changed();
                if changed && let Ok(next) = NonNaNFinite::try_from(raw) {
                    *v = next;
                    true
                } else {
                    false
                }
            }
        };

        ui.label("Unit");

        let mut selected = unit;
        egui::ComboBox::from_id_salt(salt)
            .selected_text(selected.label())
            .show_ui(ui, |ui| {
                for option in [ScalarUnit::Px, ScalarUnit::WPercent, ScalarUnit::HPercent] {
                    ui.selectable_value(&mut selected, option, option.label());
                }
            });

        if selected != unit {
            let current = match *value {
                Scalar::Px(v) => v.to_f64(),
                Scalar::WPercent(v) | Scalar::HPercent(v) => v.get(),
            };
            *value = match selected {
                ScalarUnit::Px => Scalar::Px(T::from_f64(current)),
                ScalarUnit::WPercent => Scalar::WPercent(finite(current)),
                ScalarUnit::HPercent => Scalar::HPercent(finite(current)),
            };
            dirty = true;
        }

        dirty
    }

    fn required_value<T: Numeric + Copy>(
        ui: &mut egui::Ui,
        value: &mut Scalar<T>,
        name: impl Into<WidgetText>,
        salt: impl AsIdSalt,
    ) -> bool {
        let mut dirty = false;
        ui.horizontal(|ui| {
            ui.label(name);
            dirty |= Self::scalar_editor(ui, value, salt);
        });

        dirty
    }

    fn optional_value(
        ui: &mut egui::Ui,
        value: &mut Option<Scalar<u32>>,
        name: impl Into<WidgetText>,
        salt: impl AsIdSalt,
    ) -> bool {
        let mut dirty = false;

        ui.horizontal(|ui| {
            ui.label(name);

            let mut enabled = value.is_some();
            let resp = ui.checkbox(&mut enabled, "");

            if resp.changed() {
                *value = enabled.then_some(Scalar::Px(100));
                dirty = true;
            }

            if let Some(v) = value {
                dirty |= Self::scalar_editor(ui, v, salt);
            } else {
                ui.add_enabled(false, egui::DragValue::new(&mut 100));
                ui.label("Unit");
                ui.add_enabled_ui(false, |ui| {
                    egui::ComboBox::from_id_salt(salt)
                        .selected_text(ScalarUnit::Px.label())
                        .show_ui(ui, |_| {});
                });
            }
            resp
        });

        dirty
    }

    fn mirror_keys(
        ui: &mut egui::Ui,
        keys: &mut ColourKeys,
        pending_colour_pick: &mut Option<((ComponentId, usize), mpsc::Receiver<Option<[u8; 3]>>)>,
        id: &ComponentId,
    ) -> bool {
        let mut dirty = false;

        ui.group(|ui| {
            ui.heading("Colour Keys");

            let mut to_remove = None;

            egui::ScrollArea::vertical().show_rows(
                ui,
                ui.text_style_height(&egui::TextStyle::Body),
                keys.len(),
                |ui, row_range| {
                    for index in row_range {
                        let Some((key, out, tolerance)) = keys.get_mut(index) else {
                            break;
                        };

                        ui.horizontal(|ui| {
                            if ui.add_enabled(pending_colour_pick.is_none(), egui::Button::new("Remove").small()).clicked() {
                                to_remove = Some(index);
                                dirty = true;
                            }

                            let mut rgb = [key.r, key.g, key.b];

                            ui.label("From");
                            if ui.color_edit_button_srgb(&mut rgb).changed() {
                                *key = HexColor::rgb(rgb[0], rgb[1], rgb[2]);
                                dirty = true;
                            }

                            if ui
                                .add_enabled(
                                    pending_colour_pick.is_none(),
                                    egui::Button::new("Pick").small(),
                                )
                                .clicked()
                            {
                                let (tx, rx) = mpsc::channel();

                                *pending_colour_pick = Some(((*id, index), rx));

                                std::thread::spawn(move || {
                                    let colour: ashpd::Result<[u8; 3]> =
                                        pollster::block_on(async {
                                            let c = ashpd::desktop::Color::pick()
                                                .send()
                                                .await?
                                                .response()?;

                                            Ok([c.red(), c.green(), c.blue()]
                                                .map(|v| (v * 255.0).round() as u8))
                                        })
                                        .inspect_err(|err| error!(?err, addr = ?std::env::var("DBUS_SESSION_BUS_ADDRESS"), "failed to pick colour"));

                                    let _ = tx.send(colour.ok());
                                });
                            }

                            ui.label("Tolerance");
                            dirty |= ui.add(egui::Slider::new(tolerance, 0..=255)).changed();

                            let mut out_enabled = out.is_some();

                            if ui.checkbox(&mut out_enabled, "Replace Colour").changed() {
                                *out = out_enabled.then_some(HexColor::BLACK);
                                dirty = true;
                            }

                            ui.add_enabled_ui(out_enabled, |ui| {
                                if let Some(out) = out {
                                    let mut rgba = [out.r, out.g, out.b, out.a];

                                    if ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed()
                                    {
                                        *out = HexColor::rgba(rgba[0], rgba[1], rgba[2], rgba[3]);
                                        dirty = true;
                                    }
                                } else {
                                    ui.color_edit_button_srgba_unmultiplied(&mut [0, 0, 0, 0]);
                                }
                            });
                        });
                    }
                },
            );

            if let Some(index) = to_remove {
                keys.remove(index);
            }

            ui.add_enabled_ui(keys.len() < COLOUR_KEY_MAX_MAPS, |ui| {
                if ui
                    .button("Add Colour Key")
                    .on_disabled_hover_text(format!(
                        "You may only have {COLOUR_KEY_MAX_MAPS} colour keys in a single mirror."
                    ))
                    .clicked()
                {
                    keys.push((HexColor::RED, None, COLOUR_KEY_DEFAULT_TOLERANCE));
                    dirty = true;
                }
            });
        });

        dirty
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarUnit {
    Px,
    WPercent,
    HPercent,
}

impl ScalarUnit {
    const fn of<P>(scalar: &Scalar<P>) -> Self {
        match scalar {
            Scalar::Px(_) => Self::Px,
            Scalar::WPercent(_) => Self::WPercent,
            Scalar::HPercent(_) => Self::HPercent,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Px => "Pixels",
            Self::WPercent => "Screen Width %",
            Self::HPercent => "Screen Height %",
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Px => " px",
            Self::WPercent => " w%",
            Self::HPercent => " h%",
        }
    }
}

fn finite(v: f64) -> NonNaNFinite {
    NonNaNFinite::try_from(v).unwrap_or_else(|_| NonNaNFinite::try_from(0.0).unwrap())
}
