use std::{
    process::{Command, Stdio},
    sync::Arc,
    time::Instant,
};

use egui::{FontData, FontDefinitions, FontFamily, Key, RawInput};
use egui_glow::Painter;
use smithay::utils::{Logical, Physical, Point, Size};
use wayland_client::protocol::wl_pointer::{self, Axis};
use xkbcommon::xkb::Keysym;

use crate::{config::DebugWindow, error::SpyglassError};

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
        keysym: Keysym,
        pressed: bool,
        modifiers: Option<crate::xkb_state::Modifiers>,
    ) {
        let Some(key) = keysym_to_egui(keysym) else {
            return;
        };

        self.state.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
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

    fn render_ui(ui: &egui::Ui, windows: &[DebugWindow]) {
        // #[cfg(debug_assertions)]
        // ui.ctx().global_style_mut(|s| s.debug.debug_on_hover = true);

        for window in windows {
            egui::Window::new(&window.title)
                .open(&mut true)
                .title_bar(false)
                .default_size(window.size)
                .resizable(true)
                .collapsible(true)
                .movable(true)
                .drag_area(egui::WindowDrag::Anywhere)
                .show(ui, |ui| {
                    for line in &window.lines {
                        ui.label(line);
                    }
                });
        }
    }

    fn run_and_paint_frame(
        context: &egui::Context,
        painter: &mut Painter,
        input: RawInput,
        physical: Size<i32, Physical>,
        mut build_ui: impl FnMut(&mut egui::Ui),
    ) {
        let mut full_output = context.run_ui(input, |ui| build_ui(ui));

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

        let primitives = context.tessellate(full_output.shapes, full_output.pixels_per_point);

        painter.paint_and_update_textures(
            [physical.w.cast_unsigned(), physical.h.cast_unsigned()],
            full_output.pixels_per_point,
            &primitives,
            &mut full_output.textures_delta,
        );
    }

    pub fn paint_ui(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<i32, Physical>,
        build_ui: impl FnMut(&mut egui::Ui),
    ) {
        let input = self.update_input(logical, physical.to_f64());
        Self::run_and_paint_frame(&self.context, &mut self.painter, input, physical, build_ui);
    }

    pub fn render_config_egui(
        &mut self,
        logical: Size<f64, Logical>,
        physical: Size<i32, Physical>,
        windows: &[DebugWindow],
    ) {
        let input = self.update_input(logical, physical.to_f64());
        Self::run_and_paint_frame(&self.context, &mut self.painter, input, physical, |ui| {
            Self::render_ui(ui, windows);
        });
    }

    pub fn wants_pointer_input(&self) -> bool {
        self.context.egui_wants_pointer_input()
    }

    pub fn wants_keyboard_input(&self) -> bool {
        self.context.egui_wants_keyboard_input()
    }
}

pub const fn keysym_to_egui(sym: Keysym) -> Option<Key> {
    Some(match sym {
        // navigation / editing
        Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::KP_Tab => Key::Tab,
        Keysym::Left | Keysym::KP_Left => Key::ArrowLeft,
        Keysym::Right | Keysym::KP_Right => Key::ArrowRight,
        Keysym::Up | Keysym::KP_Up => Key::ArrowUp,
        Keysym::Down | Keysym::KP_Down => Key::ArrowDown,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Insert | Keysym::KP_Insert => Key::Insert,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::BackSpace => Key::Backspace,
        Keysym::space | Keysym::KP_Space => Key::Space,
        Keysym::Return | Keysym::KP_Enter => Key::Enter,
        Keysym::Escape => Key::Escape,

        // modifiers
        Keysym::Control_L => Key::ControlLeft,
        Keysym::Shift_L => Key::ShiftLeft,
        Keysym::Alt_L => Key::AltLeft,
        Keysym::Super_L => Key::SuperLeft,
        Keysym::Control_R => Key::ControlRight,
        Keysym::Shift_R => Key::ShiftRight,
        Keysym::Alt_R | Keysym::ISO_Level3_Shift => Key::AltRight,
        Keysym::Super_R => Key::SuperRight,
        Keysym::Menu | Keysym::Multi_key => Key::Menu,

        // digits (main row and keypad)
        Keysym::_0 | Keysym::KP_0 => Key::Num0,
        Keysym::_1 | Keysym::KP_1 => Key::Num1,
        Keysym::_2 | Keysym::KP_2 => Key::Num2,
        Keysym::_3 | Keysym::KP_3 => Key::Num3,
        Keysym::_4 | Keysym::KP_4 => Key::Num4,
        Keysym::_5 | Keysym::KP_5 => Key::Num5,
        Keysym::_6 | Keysym::KP_6 => Key::Num6,
        Keysym::_7 | Keysym::KP_7 => Key::Num7,
        Keysym::_8 | Keysym::KP_8 => Key::Num8,
        Keysym::_9 | Keysym::KP_9 => Key::Num9,

        // letters
        Keysym::a | Keysym::A => Key::A,
        Keysym::b | Keysym::B => Key::B,
        Keysym::c | Keysym::C => Key::C,
        Keysym::d | Keysym::D => Key::D,
        Keysym::e | Keysym::E => Key::E,
        Keysym::f | Keysym::F => Key::F,
        Keysym::g | Keysym::G => Key::G,
        Keysym::h | Keysym::H => Key::H,
        Keysym::i | Keysym::I => Key::I,
        Keysym::j | Keysym::J => Key::J,
        Keysym::k | Keysym::K => Key::K,
        Keysym::l | Keysym::L => Key::L,
        Keysym::m | Keysym::M => Key::M,
        Keysym::n | Keysym::N => Key::N,
        Keysym::o | Keysym::O => Key::O,
        Keysym::p | Keysym::P => Key::P,
        Keysym::q | Keysym::Q => Key::Q,
        Keysym::r | Keysym::R => Key::R,
        Keysym::s | Keysym::S => Key::S,
        Keysym::t | Keysym::T => Key::T,
        Keysym::u | Keysym::U => Key::U,
        Keysym::v | Keysym::V => Key::V,
        Keysym::w | Keysym::W => Key::W,
        Keysym::x | Keysym::X => Key::X,
        Keysym::y | Keysym::Y => Key::Y,
        Keysym::z | Keysym::Z => Key::Z,

        // function keys
        Keysym::F1 => Key::F1,
        Keysym::F2 => Key::F2,
        Keysym::F3 => Key::F3,
        Keysym::F4 => Key::F4,
        Keysym::F5 => Key::F5,
        Keysym::F6 => Key::F6,
        Keysym::F7 => Key::F7,
        Keysym::F8 => Key::F8,
        Keysym::F9 => Key::F9,
        Keysym::F10 => Key::F10,
        Keysym::F11 => Key::F11,
        Keysym::F12 => Key::F12,

        // punctuation
        Keysym::apostrophe => Key::Quote,
        Keysym::comma => Key::Comma,
        Keysym::minus | Keysym::KP_Subtract => Key::Minus,
        Keysym::period | Keysym::KP_Decimal => Key::Period,
        Keysym::slash | Keysym::KP_Divide => Key::Slash,
        Keysym::semicolon => Key::Semicolon,
        Keysym::colon => Key::Colon,
        Keysym::equal | Keysym::KP_Equal => Key::Equals,
        Keysym::plus | Keysym::KP_Add => Key::Plus,
        Keysym::bracketleft => Key::OpenBracket,
        Keysym::bracketright => Key::CloseBracket,
        Keysym::braceleft => Key::OpenCurlyBracket,
        Keysym::braceright => Key::CloseCurlyBracket,
        Keysym::backslash => Key::Backslash,
        Keysym::bar => Key::Pipe,
        Keysym::grave => Key::Backtick,
        Keysym::question => Key::Questionmark,
        Keysym::exclam => Key::Exclamationmark,

        // lock / system keys
        Keysym::Caps_Lock => Key::CapsLock,
        Keysym::Scroll_Lock => Key::ScrollLock,
        Keysym::Num_Lock => Key::NumLock,
        Keysym::Print => Key::PrintScreen,
        Keysym::Pause => Key::Pause,

        // eat unknown value
        _ => return None,
    })
}
