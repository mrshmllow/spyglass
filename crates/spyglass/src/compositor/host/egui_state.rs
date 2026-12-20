use std::{
    process::{Command, Stdio},
    sync::Arc,
    time::Instant,
};

use egui::{FontData, FontDefinitions, FontFamily, Key, RawInput};
use egui_glow::Painter;
use smithay::utils::{Logical, Physical, Point, Size};
use tracing::info;
use wayland_client::protocol::wl_pointer::{self, Axis};

use crate::{config::DebugWindow, error::SpyglassError, ui::settings::Settings};

#[derive(Default)]
pub struct EguiInputState {
    pub pos: Option<Point<f64, Logical>>,
    events: Vec<egui::Event>,
}

pub struct EguiContext {
    context: egui::Context,
    pub painter: Painter,
    // texture_map: Textures<NativeTexture>,
    state: EguiInputState,
    //
    // // icon_texture_id: TextureId,
    // icon_texture_size: Size<f64, Logical>,
    start: Instant,
    last_frame: Instant,

    settings: Settings,
}

impl EguiContext {
    pub fn new(glow_context: Arc<glow::Context>) -> Result<Self, SpyglassError> {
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

        egui_extras::install_image_loaders(&context);

        Ok(Self {
            painter,
            state: EguiInputState::default(),
            context,
            last_frame: Instant::now(),
            start: Instant::now(),
            settings: Settings {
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
    pub fn push_button(
        &mut self,
        button_pair: (u32, bool),
        modifiers: Option<crate::xkb_state::Modifiers>,
    ) {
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
                modifiers: modifiers.map_or_default(crate::xkb_state::modifiers_to_egui),
            });
        }
    }

    pub fn set_modifiers(&mut self, modifiers: crate::xkb_state::Modifiers) {
        self.state.events.push(egui::Event::ModifiersChanged(
            crate::xkb_state::modifiers_to_egui(modifiers),
        ));
    }

    pub fn push_key(
        &mut self,
        key_pair: (u32, bool),
        modifiers: Option<crate::xkb_state::Modifiers>,
    ) {
        let Some(key) = evdev_to_egui(key_pair.0) else {
            return;
        };

        self.state.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed: key_pair.1,
            repeat: false,
            modifiers: modifiers.map_or_default(crate::xkb_state::modifiers_to_egui),
        });
    }

    pub fn push_text(&mut self, text: String) {
        self.state.events.push(egui::Event::Text(text));
    }

    pub fn receive_scroll(&mut self, axis: Axis, value: f32) {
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

    fn render_ui(&mut self, ui: &egui::Ui, windows: &[DebugWindow]) {
        // #[cfg(debug_assertions)]
        // ui.ctx().global_style_mut(|s| s.debug.debug_on_hover = true);

        self.settings.ui(ui);

        for window in windows {
            egui::Window::new(&window.title)
                .open(&mut true) // Adds a close button tied to a bool
                .default_size(window.size) //
                .resizable(true)
                .collapsible(true)
                .movable(true)
                .show(ui, |ui| {
                    for line in &window.lines {
                        ui.label(line);
                    }
                });
        }
    }

    fn run_and_paint(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<i32, Physical>,
        mut build_ui: impl FnMut(&mut Self, &mut egui::Ui),
    ) {
        let input = self.update_input(logical, physical.to_f64());
        let context = self.context.clone();

        let mut full_output = context.run_ui(input, |ui| build_ui(self, ui));

        for command in full_output.platform_output.commands {
            if let egui::OutputCommand::OpenUrl(open_url) = command {
                let _ = Command::new("xdg-open")
                    .arg(&open_url.url)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }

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

    pub fn render_config_egui(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<i32, Physical>,
        windows: &[DebugWindow],
        _has_guest_texture: bool,
        _images_loading: Option<usize>,
    ) {
        self.run_and_paint(logical, physical, |this, ui| this.render_ui(ui, windows));
    }

    #[expect(clippy::cast_precision_loss)]
    pub fn render_visual_edit_egui(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<i32, Physical>,
        preview_texture: egui::TextureId,
        preview_size: Size<i32, Physical>,
    ) {
        self.run_and_paint(logical, physical, |_this, ui| {
            egui::Panel::left("my_panel").show(ui, |ui| {
                ui.label("hello :3");
            });

            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    let size = egui::vec2(preview_size.w as f32, preview_size.h as f32);

                    ui.add(
                        egui::Image::new(egui::load::SizedTexture::new(preview_texture, size))
                            .shrink_to_fit(),
                    );
                });
            });
        });
    }

    pub fn wants_pointer_input(&self) -> bool {
        self.context.egui_wants_pointer_input()
    }

    pub fn wants_keyboard_input(&self) -> bool {
        self.context.egui_wants_keyboard_input()
    }
}

pub const fn evdev_to_egui(code: u32) -> Option<Key> {
    Some(match code {
        // navigation / editing
        input_event_codes::KEY_TAB!() => Key::Tab,
        input_event_codes::KEY_LEFT!() => Key::ArrowLeft,
        input_event_codes::KEY_RIGHT!() => Key::ArrowRight,
        input_event_codes::KEY_UP!() => Key::ArrowUp,
        input_event_codes::KEY_DOWN!() => Key::ArrowDown,
        input_event_codes::KEY_PAGEUP!() => Key::PageUp,
        input_event_codes::KEY_PAGEDOWN!() => Key::PageDown,
        input_event_codes::KEY_HOME!() => Key::Home,
        input_event_codes::KEY_END!() => Key::End,
        input_event_codes::KEY_INSERT!() => Key::Insert,
        input_event_codes::KEY_DELETE!() => Key::Delete,
        input_event_codes::KEY_BACKSPACE!() => Key::Backspace,
        input_event_codes::KEY_SPACE!() => Key::Space,
        input_event_codes::KEY_ENTER!() | input_event_codes::KEY_KPENTER!() => Key::Enter,
        input_event_codes::KEY_ESC!() => Key::Escape,

        // modifiers
        input_event_codes::KEY_LEFTCTRL!() => Key::ControlLeft,
        input_event_codes::KEY_LEFTSHIFT!() => Key::ShiftLeft,
        input_event_codes::KEY_LEFTALT!() => Key::AltLeft,
        input_event_codes::KEY_LEFTMETA!() => Key::SuperLeft,
        input_event_codes::KEY_RIGHTCTRL!() => Key::ControlRight,
        input_event_codes::KEY_RIGHTSHIFT!() => Key::ShiftRight,
        input_event_codes::KEY_RIGHTALT!() => Key::AltRight,
        input_event_codes::KEY_RIGHTMETA!() => Key::SuperRight,
        input_event_codes::KEY_COMPOSE!() | input_event_codes::KEY_MENU!() => Key::Menu,

        // digits (main row and keypad)
        input_event_codes::KEY_0!() | input_event_codes::KEY_KP0!() => Key::Num0,
        input_event_codes::KEY_1!() | input_event_codes::KEY_KP1!() => Key::Num1,
        input_event_codes::KEY_2!() | input_event_codes::KEY_KP2!() => Key::Num2,
        input_event_codes::KEY_3!() | input_event_codes::KEY_KP3!() => Key::Num3,
        input_event_codes::KEY_4!() | input_event_codes::KEY_KP4!() => Key::Num4,
        input_event_codes::KEY_5!() | input_event_codes::KEY_KP5!() => Key::Num5,
        input_event_codes::KEY_6!() | input_event_codes::KEY_KP6!() => Key::Num6,
        input_event_codes::KEY_7!() | input_event_codes::KEY_KP7!() => Key::Num7,
        input_event_codes::KEY_8!() | input_event_codes::KEY_KP8!() => Key::Num8,
        input_event_codes::KEY_9!() | input_event_codes::KEY_KP9!() => Key::Num9,

        // letters
        input_event_codes::KEY_A!() => Key::A,
        input_event_codes::KEY_B!() => Key::B,
        input_event_codes::KEY_C!() => Key::C,
        input_event_codes::KEY_D!() => Key::D,
        input_event_codes::KEY_E!() => Key::E,
        input_event_codes::KEY_F!() => Key::F,
        input_event_codes::KEY_G!() => Key::G,
        input_event_codes::KEY_H!() => Key::H,
        input_event_codes::KEY_I!() => Key::I,
        input_event_codes::KEY_J!() => Key::J,
        input_event_codes::KEY_K!() => Key::K,
        input_event_codes::KEY_L!() => Key::L,
        input_event_codes::KEY_M!() => Key::M,
        input_event_codes::KEY_N!() => Key::N,
        input_event_codes::KEY_O!() => Key::O,
        input_event_codes::KEY_P!() => Key::P,
        input_event_codes::KEY_Q!() => Key::Q,
        input_event_codes::KEY_R!() => Key::R,
        input_event_codes::KEY_S!() => Key::S,
        input_event_codes::KEY_T!() => Key::T,
        input_event_codes::KEY_U!() => Key::U,
        input_event_codes::KEY_V!() => Key::V,
        input_event_codes::KEY_W!() => Key::W,
        input_event_codes::KEY_X!() => Key::X,
        input_event_codes::KEY_Y!() => Key::Y,
        input_event_codes::KEY_Z!() => Key::Z,

        // function keys
        input_event_codes::KEY_F1!() => Key::F1,
        input_event_codes::KEY_F2!() => Key::F2,
        input_event_codes::KEY_F3!() => Key::F3,
        input_event_codes::KEY_F4!() => Key::F4,
        input_event_codes::KEY_F5!() => Key::F5,
        input_event_codes::KEY_F6!() => Key::F6,
        input_event_codes::KEY_F7!() => Key::F7,
        input_event_codes::KEY_F8!() => Key::F8,
        input_event_codes::KEY_F9!() => Key::F9,
        input_event_codes::KEY_F10!() => Key::F10,
        input_event_codes::KEY_F11!() => Key::F11,
        input_event_codes::KEY_F12!() => Key::F12,

        // punctuation
        input_event_codes::KEY_APOSTROPHE!() => Key::Quote,
        input_event_codes::KEY_COMMA!() => Key::Comma,
        input_event_codes::KEY_MINUS!() | input_event_codes::KEY_KPMINUS!() => Key::Minus,
        input_event_codes::KEY_DOT!() | input_event_codes::KEY_KPDOT!() => Key::Period,
        input_event_codes::KEY_SLASH!() | input_event_codes::KEY_KPSLASH!() => Key::Slash,
        input_event_codes::KEY_SEMICOLON!() => Key::Semicolon,
        input_event_codes::KEY_EQUAL!() | input_event_codes::KEY_KPEQUAL!() => Key::Equals,
        input_event_codes::KEY_LEFTBRACE!() => Key::OpenBracket,
        input_event_codes::KEY_BACKSLASH!() => Key::Backslash,
        input_event_codes::KEY_RIGHTBRACE!() => Key::CloseBracket,
        input_event_codes::KEY_GRAVE!() => Key::Backtick,
        input_event_codes::KEY_KPPLUS!() => Key::Plus,

        // lock keys
        input_event_codes::KEY_CAPSLOCK!() => Key::CapsLock,
        input_event_codes::KEY_SCROLLLOCK!() => Key::ScrollLock,
        input_event_codes::KEY_NUMLOCK!() => Key::NumLock,
        input_event_codes::KEY_SYSRQ!() => Key::PrintScreen,
        input_event_codes::KEY_PAUSE!() => Key::Pause,

        // eat unknown value
        _ => return None,
    })
}
