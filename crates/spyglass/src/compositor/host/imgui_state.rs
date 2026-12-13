use crate::{compositor::APP_ID, config::spyglass::config::types::Element};
use std::time::{Duration, Instant};

use glow::{HasContext, NativeTexture};
use imgui::{Condition, Key, MouseButton, StyleVar, TextureId, Textures, WindowFlags};
use smithay::utils::{Logical, Physical, Point, Size};
use wayland_client::protocol::wl_pointer::{self, Axis};

use crate::error::SpyglassError;

const SPYGLASS_ICON: &[u8; 198] = include_bytes!("../../../../../spyglass.webp");
const STATUS_TEXT_PADDING: f32 = 20.0;

const STATUS_WINDOW_FLAGS: WindowFlags = WindowFlags::from_bits(
    WindowFlags::NO_DECORATION.bits()
        | WindowFlags::ALWAYS_AUTO_RESIZE.bits()
        | WindowFlags::NO_SAVED_SETTINGS.bits()
        | WindowFlags::NO_FOCUS_ON_APPEARING.bits()
        | WindowFlags::NO_NAV.bits(),
)
.unwrap();

#[derive(Default)]
pub struct ImguiInputState {
    pub pos: Option<Point<f64, Logical>>,
    pub buttons: Vec<(
        // button key code
        u32,
        // is pressed or released
        bool,
    )>,
    pub keys: Vec<(
        // key code
        u32,
        // is pressed or released
        bool,
    )>,
    pub scroll: (f32, f32),
}

pub struct ImguiContext {
    context: imgui::Context,
    renderer: imgui_glow_renderer::Renderer,
    texture_map: Textures<NativeTexture>,

    state: ImguiInputState,

    icon_texture_id: TextureId,
    icon_texture_size: Size<f64, Logical>,

    /// used to derive delta time
    last_frame: Instant,
}

impl ImguiContext {
    pub fn new(glow_context: &glow::Context) -> Result<Self, SpyglassError> {
        let icon = image::load_from_memory(SPYGLASS_ICON)
            .expect("spyglass logo to load")
            .into_rgba8();

        let icon_texture_size = {
            let (w, h) = icon.dimensions();
            Size::<u32, Logical>::new(w, h)
        };

        let icon_texture = unsafe {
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

        let mut context = imgui::Context::create();
        context.set_ini_filename(None);
        let mut texture_map = Textures::<glow::Texture>::new();

        let renderer =
            imgui_glow_renderer::Renderer::new(glow_context, &mut context, &mut texture_map, true)?;

        let icon_texture_id = texture_map.insert(icon_texture);

        Ok(Self {
            context,
            renderer,
            texture_map,
            state: ImguiInputState::default(),
            icon_texture_id,
            icon_texture_size: icon_texture_size.to_f64(),
            last_frame: Instant::now(),
        })
    }

    pub const fn set_pos(&mut self, pos: Option<Point<f64, Logical>>) {
        self.state.pos = pos;
    }

    pub fn push_button(&mut self, button: (u32, bool)) {
        self.state.buttons.push(button);
    }

    pub fn push_key(&mut self, key: (u32, bool)) {
        self.state.keys.push(key);
    }

    #[expect(clippy::cast_possible_truncation)]
    pub fn recieve_scroll(&mut self, axis: Axis, value: f64) {
        match axis {
            wl_pointer::Axis::HorizontalScroll => {
                self.state.scroll.0 -= value as f32;
            }
            wl_pointer::Axis::VerticalScroll => {
                self.state.scroll.1 -= value as f32;
            }
            _ => {}
        }
    }

    pub fn get_set_delta_time(&mut self) -> Duration {
        let last = self.last_frame;
        self.last_frame = Instant::now();

        self.last_frame.duration_since(last)
    }

    /// Gets & Sets the restored timestamp and will affect deltatime
    /// Consumes the current input state
    #[expect(clippy::cast_possible_truncation)]
    pub fn update_imgui_io(&mut self, logical: Size<f64, Logical>, physical: Size<f64, Physical>) {
        let dt = self.get_set_delta_time();

        let io = self.context.io_mut();
        io.display_size = [logical.w as f32, logical.h as f32];
        io.display_framebuffer_scale = [
            physical.w as f32 / logical.w as f32,
            physical.h as f32 / logical.h as f32,
        ];
        io.delta_time = dt.as_secs_f32();

        match self.state.pos {
            Some(point) => io.add_mouse_pos_event([point.x as f32, point.y as f32]),
            // unavailable sentinel
            None => io.add_mouse_pos_event([f32::MAX, f32::MAX]),
        }

        for (button, down) in self.state.buttons.drain(..) {
            let button = match button {
                input_event_codes::BTN_LEFT!() => MouseButton::Left,
                input_event_codes::BTN_RIGHT!() => MouseButton::Right,
                input_event_codes::BTN_MIDDLE!() => MouseButton::Middle,
                input_event_codes::BTN_SIDE!() => MouseButton::Extra1,
                input_event_codes::BTN_EXTRA!() => MouseButton::Extra2,
                // eat unknown value
                _ => continue,
            };

            io.add_mouse_button_event(button, down);
        }

        for (button, down) in self.state.keys.drain(..) {
            let Some(button) = evdev_to_imgui(button) else {
                continue;
            };

            io.add_key_event(button, down);
        }

        io.add_mouse_wheel_event(self.state.scroll.into());
        self.state.scroll = (0.0, 0.0);
    }

    #[expect(clippy::tuple_array_conversions, clippy::cast_possible_truncation)]
    pub fn render_config_imgui(
        &mut self,
        windows: &[crate::config::spyglass::config::types::Window],
        has_guest_texture: bool,
        images_loading: Option<usize>,
        glow_context: &glow::Context,
    ) -> Result<(), SpyglassError> {
        let [width, height] = self.context.io().display_size;

        let draw_data = {
            let ui = self.context.new_frame();

            if let Some(count) = images_loading {
                let _rounding = ui.push_style_var(StyleVar::WindowRounding(6.0));

                ui.window("##image-status")
                    .position(
                        [STATUS_TEXT_PADDING, STATUS_TEXT_PADDING],
                        Condition::Always,
                    )
                    .position_pivot([0.0, 0.0])
                    .bg_alpha(0.6)
                    .flags(STATUS_WINDOW_FLAGS)
                    .build(|| {
                        ui.text(format!("{APP_ID}: loading {count} images..."));
                    });
            }

            for window in windows {
                ui.window(&window.title)
                    .size(
                        [window.size.0, window.size.1],
                        imgui::Condition::FirstUseEver,
                    )
                    .build(|| {
                        for element in &window.elements {
                            match element {
                                Element::Text(text) => ui.text(text),
                            }
                        }
                    });
            }

            if !has_guest_texture {
                let _style_vars = [
                    ui.push_style_var(StyleVar::WindowRounding(6.0)),
                    // roomier padding around the status content
                    ui.push_style_var(StyleVar::WindowPadding([24.0, 16.0])),
                ];

                ui.window("##splash")
                    .position([width * 0.5, height * 0.5], Condition::Always)
                    .position_pivot([0.5, 0.5])
                    .flags(STATUS_WINDOW_FLAGS)
                    .build(|| {
                        const ICON_HEIGHT: f32 = 32.0;
                        const TEXT_GAP: f32 = 10.0;

                        let icon_width = (f64::from(ICON_HEIGHT) * self.icon_texture_size.w
                            / self.icon_texture_size.h.max(1.0))
                            as f32;

                        imgui::Image::new(self.icon_texture_id, [icon_width, ICON_HEIGHT])
                            .build(ui);

                        ui.same_line();

                        let mut cursor_pos = ui.cursor_pos();
                        cursor_pos[0] += TEXT_GAP;
                        cursor_pos[1] =
                            (ICON_HEIGHT - ui.text_line_height()).mul_add(0.5, cursor_pos[1]);
                        ui.set_cursor_pos(cursor_pos);

                        ui.text("waiting for guest to display to the screen");
                    });
            }

            self.context.render()
        };

        self.renderer
            .render(glow_context, &self.texture_map, draw_data)
            .map_err(SpyglassError::ImguiRenderError)?;

        Ok(())
    }
}

#[expect(clippy::too_many_lines)]
#[mutants::skip]
pub const fn evdev_to_imgui(code: u32) -> Option<Key> {
    Some(match code {
        // navigation / editing
        input_event_codes::KEY_TAB!() => Key::Tab,
        input_event_codes::KEY_LEFT!() => Key::LeftArrow,
        input_event_codes::KEY_RIGHT!() => Key::RightArrow,
        input_event_codes::KEY_UP!() => Key::UpArrow,
        input_event_codes::KEY_DOWN!() => Key::DownArrow,
        input_event_codes::KEY_PAGEUP!() => Key::PageUp,
        input_event_codes::KEY_PAGEDOWN!() => Key::PageDown,
        input_event_codes::KEY_HOME!() => Key::Home,
        input_event_codes::KEY_END!() => Key::End,
        input_event_codes::KEY_INSERT!() => Key::Insert,
        input_event_codes::KEY_DELETE!() => Key::Delete,
        input_event_codes::KEY_BACKSPACE!() => Key::Backspace,
        input_event_codes::KEY_SPACE!() => Key::Space,
        input_event_codes::KEY_ENTER!() => Key::Enter,
        input_event_codes::KEY_ESC!() => Key::Escape,

        // modifiers
        input_event_codes::KEY_LEFTCTRL!() => Key::LeftCtrl,
        input_event_codes::KEY_LEFTSHIFT!() => Key::LeftShift,
        input_event_codes::KEY_LEFTALT!() => Key::LeftAlt,
        input_event_codes::KEY_LEFTMETA!() => Key::LeftSuper,
        input_event_codes::KEY_RIGHTCTRL!() => Key::RightCtrl,
        input_event_codes::KEY_RIGHTSHIFT!() => Key::RightShift,
        input_event_codes::KEY_RIGHTALT!() => Key::RightAlt,
        input_event_codes::KEY_RIGHTMETA!() => Key::RightSuper,
        input_event_codes::KEY_COMPOSE!() | input_event_codes::KEY_MENU!() => Key::Menu,

        // digits
        input_event_codes::KEY_0!() => Key::Alpha0,
        input_event_codes::KEY_1!() => Key::Alpha1,
        input_event_codes::KEY_2!() => Key::Alpha2,
        input_event_codes::KEY_3!() => Key::Alpha3,
        input_event_codes::KEY_4!() => Key::Alpha4,
        input_event_codes::KEY_5!() => Key::Alpha5,
        input_event_codes::KEY_6!() => Key::Alpha6,
        input_event_codes::KEY_7!() => Key::Alpha7,
        input_event_codes::KEY_8!() => Key::Alpha8,
        input_event_codes::KEY_9!() => Key::Alpha9,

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
        input_event_codes::KEY_APOSTROPHE!() => Key::Apostrophe,
        input_event_codes::KEY_COMMA!() => Key::Comma,
        input_event_codes::KEY_MINUS!() => Key::Minus,
        input_event_codes::KEY_DOT!() => Key::Period,
        input_event_codes::KEY_SLASH!() => Key::Slash,
        input_event_codes::KEY_SEMICOLON!() => Key::Semicolon,
        input_event_codes::KEY_EQUAL!() => Key::Equal,
        input_event_codes::KEY_LEFTBRACE!() => Key::LeftBracket,
        input_event_codes::KEY_BACKSLASH!() => Key::Backslash,
        input_event_codes::KEY_RIGHTBRACE!() => Key::RightBracket,
        input_event_codes::KEY_GRAVE!() => Key::GraveAccent,

        // lock keys
        input_event_codes::KEY_CAPSLOCK!() => Key::CapsLock,
        input_event_codes::KEY_SCROLLLOCK!() => Key::ScrollLock,
        input_event_codes::KEY_NUMLOCK!() => Key::NumLock,
        input_event_codes::KEY_SYSRQ!() => Key::PrintScreen,
        input_event_codes::KEY_PAUSE!() => Key::Pause,

        // keypad
        input_event_codes::KEY_KP0!() => Key::Keypad0,
        input_event_codes::KEY_KP1!() => Key::Keypad1,
        input_event_codes::KEY_KP2!() => Key::Keypad2,
        input_event_codes::KEY_KP3!() => Key::Keypad3,
        input_event_codes::KEY_KP4!() => Key::Keypad4,
        input_event_codes::KEY_KP5!() => Key::Keypad5,
        input_event_codes::KEY_KP6!() => Key::Keypad6,
        input_event_codes::KEY_KP7!() => Key::Keypad7,
        input_event_codes::KEY_KP8!() => Key::Keypad8,
        input_event_codes::KEY_KP9!() => Key::Keypad9,
        input_event_codes::KEY_KPDOT!() => Key::KeypadDecimal,
        input_event_codes::KEY_KPSLASH!() => Key::KeypadDivide,
        input_event_codes::KEY_KPASTERISK!() => Key::KeypadMultiply,
        input_event_codes::KEY_KPMINUS!() => Key::KeypadSubtract,
        input_event_codes::KEY_KPPLUS!() => Key::KeypadAdd,
        input_event_codes::KEY_KPENTER!() => Key::KeypadEnter,
        input_event_codes::KEY_KPEQUAL!() => Key::KeypadEqual,

        input_event_codes::BTN_START!() => Key::GamepadStart,
        input_event_codes::BTN_SELECT!() => Key::GamepadBack,
        input_event_codes::BTN_SOUTH!() => Key::GamepadFaceDown,
        input_event_codes::BTN_EAST!() => Key::GamepadFaceRight,
        input_event_codes::BTN_WEST!() => Key::GamepadFaceLeft,
        input_event_codes::BTN_NORTH!() => Key::GamepadFaceUp,
        input_event_codes::BTN_DPAD_UP!() => Key::GamepadDpadUp,
        input_event_codes::BTN_DPAD_DOWN!() => Key::GamepadDpadDown,
        input_event_codes::BTN_DPAD_LEFT!() => Key::GamepadDpadLeft,
        input_event_codes::BTN_DPAD_RIGHT!() => Key::GamepadDpadRight,
        input_event_codes::BTN_TL!() => Key::GamepadL1,
        input_event_codes::BTN_TR!() => Key::GamepadR1,
        input_event_codes::BTN_TL2!() => Key::GamepadL2,
        input_event_codes::BTN_TR2!() => Key::GamepadR2,
        input_event_codes::BTN_THUMBL!() => Key::GamepadL3,
        input_event_codes::BTN_THUMBR!() => Key::GamepadR3,

        // eat unknown value
        _ => return None,
    })
}
