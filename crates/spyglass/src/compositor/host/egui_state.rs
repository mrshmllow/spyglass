use std::{sync::Arc, time::Instant};

use backend_kdl::types::Window;
use egui::{FontData, FontDefinitions, FontFamily, RawInput};
use egui_glow::Painter;
use glow::HasContext;
use smithay::utils::{Logical, Physical, Point, Size};
use tracing::info;
use wayland_client::protocol::wl_pointer::{self, Axis};

use crate::{error::SpyglassError, ui::about::About};

const SPYGLASS_ICON: &[u8; 198] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/spyglass.webp"
));

#[derive(Default)]
pub struct EguiInputState {
    pub pos: Option<Point<f64, Logical>>,
    events: Vec<egui::Event>,
}

pub struct EguiContext {
    context: egui::Context,
    painter: Painter,
    // texture_map: Textures<NativeTexture>,
    state: EguiInputState,
    //
    // // icon_texture_id: TextureId,
    // icon_texture_size: Size<f64, Logical>,
    start: Instant,
    last_frame: Instant,

    about: About,
}

impl EguiContext {
    pub fn new(glow_context: Arc<glow::Context>) -> Result<Self, SpyglassError> {
        let icon = image::load_from_memory(SPYGLASS_ICON)
            .expect("spyglass logo to load")
            .into_rgba8();

        let icon_texture_size = {
            let (w, h) = icon.dimensions();
            Size::<u32, Logical>::new(w, h)
        };

        let _icon_texture = unsafe {
            let tex = glow_context.create_texture().unwrap();
            glow_context.bind_texture(glow::TEXTURE_2D, Some(tex));
            glow_context.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::SRGB8_ALPHA8.cast_signed(),
                icon_texture_size.w.cast_signed(),
                icon_texture_size.h.cast_signed(),
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&icon)),
            );
            glow_context.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST.cast_signed(),
            );
            glow_context.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST.cast_signed(),
            );
            glow_context.bind_texture(glow::TEXTURE_2D, None);
            tex
        };

        let painter = Painter::new(glow_context, "", None, false)?;
        let context = egui::Context::default();

        let mut fonts = FontDefinitions::default();

        fonts.font_data.insert(
            "adwaita-sans".to_owned(),
            std::sync::Arc::new(FontData::from_static(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/fonts/adwaita/adwaita-sans/AdwaitaSans-Regular.ttf"
            )))),
        );

        fonts.font_data.insert(
            "adwaita-mono".to_owned(),
            std::sync::Arc::new(FontData::from_static(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../assets/fonts/adwaita/adwaita-mono/AdwaitaMono-Regular.ttf"
            )))),
        );

        fonts
            .families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .insert(0, "adwaita-sans".to_owned());

        fonts
            .families
            .get_mut(&FontFamily::Monospace)
            .unwrap()
            .insert(0, "adwaita-mono".to_owned());

        context.set_fonts(fonts);

        Ok(Self {
            painter,
            state: EguiInputState::default(),
            context,
            last_frame: Instant::now(),
            start: Instant::now(),
            about: About {
                open: true,
                ..Default::default()
            },
        })
    }

    #[expect(clippy::cast_possible_truncation)]
    pub fn set_pos(&mut self, pos: Option<Point<f64, Logical>>) {
        if self.state.pos == pos {
            return;
        }

        self.state.pos = pos;

        self.state
            .events
            .push(pos.map_or(egui::Event::PointerGone, |p| {
                egui::Event::PointerMoved(egui::pos2(p.x as f32, p.y as f32))
            }));
    }

    #[expect(clippy::cast_possible_truncation)]
    pub fn push_button(&mut self, button_pair: (u32, bool)) {
        if let Some(pos) = self.state.pos {
            let button = match button_pair.0 {
                input_event_codes::BTN_LEFT!() => egui::PointerButton::Primary,
                input_event_codes::BTN_RIGHT!() => egui::PointerButton::Secondary,
                input_event_codes::BTN_MIDDLE!() => egui::PointerButton::Middle,
                input_event_codes::BTN_SIDE!() => egui::PointerButton::Extra1,
                input_event_codes::BTN_EXTRA!() => egui::PointerButton::Extra2,
                // eat unknown value
                _ => return,
            };

            info!(?pos, ?button, "button");

            self.state.events.push(egui::Event::PointerButton {
                pos: egui::pos2(pos.x as f32, pos.y as f32),
                button,
                pressed: button_pair.1,
                modifiers: egui::Modifiers::default(),
            });
        }
    }

    pub const fn push_key(&self, _key: (u32, bool)) {
        // self.state.events.push(egui::Event::Key {
        //     key: (),
        //     physecal_key: None,
        //     pressed: key.1,
        //     repeat: false,
        //     modifiers: egui::Modifiers::default(),
        // });
    }

    pub fn recieve_scroll(&mut self, axis: Axis, value: f32) {
        let delta = match axis {
            wl_pointer::Axis::HorizontalScroll => egui::vec2(value, 0.0),
            wl_pointer::Axis::VerticalScroll => egui::vec2(0.0, value),
            _ => return,
        };

        self.state.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            modifiers: egui::Modifiers::default(),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
    }

    /// Gets & Sets the restored timestamp and will affect deltatime
    /// Consumes the current input state
    #[expect(clippy::cast_possible_truncation)]
    #[must_use]
    pub fn update_input(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<f64, Physical>,
    ) -> RawInput {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;

        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::default(),
                egui::vec2(logical.w as f32, logical.h as f32),
            )),
            ..Default::default()
        };

        self.context
            .set_pixels_per_point((physical.w / logical.w) as f32);

        raw_input.time = Some(now.duration_since(self.start).as_secs_f64());
        raw_input.predicted_dt = dt;

        raw_input.events.append(&mut self.state.events);

        raw_input
    }

    fn render_ui(&mut self, ui: &mut egui::Ui, windows: &[Window]) {
        // #[cfg(debug_assertions)]
        // ui.ctx().global_style_mut(|s| s.debug.debug_on_hover = true);

        self.about.ui(ui);

        for window in windows {
            egui::Window::new(&window.title)
                .open(&mut true) // Adds a close button tied to a bool
                .default_size(window.size) //
                .resizable(true)
                .collapsible(true)
                .movable(true)
                .show(ui, |ui| {
                    for element in &window.elements {
                        match element {
                            backend_kdl::types::Element::Text(string) => ui.label(string),
                        };
                    }
                });
        }
    }

    pub fn render_config_egui(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<i32, Physical>,
        windows: &[Window],
        _has_guest_texture: bool,
        _images_loading: Option<usize>,
    ) {
        let input = self.update_input(logical, physical.to_f64());
        let context = self.context.clone();

        let mut full_output = context.run_ui(input, |ui| self.render_ui(ui, windows));

        let primitives = self
            .context
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        self.painter.paint_and_update_textures(
            [physical.w.cast_unsigned(), physical.h.cast_unsigned()],
            full_output.pixels_per_point,
            &primitives,
            &mut full_output.textures_delta,
        );
    }
}
