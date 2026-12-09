use std::time::{Duration, Instant, SystemTime};
use std::{
    collections::HashMap,
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use glow::{HasContext, NativeTexture};
use imgui::{Condition, Key, MouseButton, StyleVar, TextureId, Textures, WindowFlags};
use rgb::Rgba;
use smithay::backend::allocator::Fourcc;
use smithay::backend::egl::EGLDevice;
use smithay::backend::egl::display::EGLDisplayHandle;
use smithay::backend::egl::native::{EGLNativeDisplay, EGLNativeSurface, EGLPlatform};
use smithay::backend::egl::{EGLContext, EGLDisplay, EGLError, EGLSurface, ffi, wrap_egl_call_ptr};
use smithay::backend::renderer::gles::{GlesTarget, GlesTexture};
use smithay::backend::renderer::glow::GlowRenderer;
use smithay::backend::renderer::{
    Bind, Color32F, Frame, ImportAll, ImportMem, Renderer, Texture, TextureFilter,
    buffer_dimensions,
};
use smithay::egl_platform;
use smithay::reexports::wayland_server;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform};
use tracing::{error, warn};
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

use crate::compositor::app::{Image, Mirror};
use crate::compositor::fit::Fit;
use crate::compositor::{APP_ID, colour::premultiply, colour::premultiply_rgba8};
use crate::config::spyglass::config::types::Element;
use crate::error::SpyglassError;

const STATUS_WINDOW_FLAGS: WindowFlags = WindowFlags::from_bits(
    WindowFlags::NO_DECORATION.bits()
        | WindowFlags::ALWAYS_AUTO_RESIZE.bits()
        | WindowFlags::NO_SAVED_SETTINGS.bits()
        | WindowFlags::NO_FOCUS_ON_APPEARING.bits()
        | WindowFlags::NO_NAV.bits(),
)
.unwrap();

const SPYGLASS_ICON: &[u8; 198] = include_bytes!("../../../../../spyglass.webp");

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

struct CachedImage {
    /// modification time of the file the texture was read from
    ///
    /// `None` means the file could not be loaded at this point.
    mtime: Option<SystemTime>,

    /// `None` if loading failed.
    texture: Option<(Size<u32, Logical>, GlesTexture)>,
}

pub struct HostPresenter {
    pub egl_surface: EGLSurface,
    pub renderer: GlowRenderer,
    glow_context: glow::Context,
    /// device the renderer allocates on
    pub(crate) main_device: Option<u64>,

    imgui_context: imgui::Context,
    imgui_renderer: imgui_glow_renderer::Renderer,
    imgui_texture_map: Textures<NativeTexture>,

    /// used to derive delta time
    last_frame: Instant,

    image_textures: HashMap<PathBuf, CachedImage>,

    pub(crate) state: ImguiInputState,

    icon_texture_id: TextureId,
    icon_texture_size: Size<f64, Logical>,
}

impl HostPresenter {
    pub fn new(surface: &WlSurface, connection: &Connection) -> Result<Self, SpyglassError> {
        let egl_window = WlEglSurface::new(surface.id(), 1, 1)?;

        let wl_display = connection.backend().display_ptr().cast();
        let egl_display = unsafe { EGLDisplay::new(WaylandNativeDisplay(wl_display))? };

        let context = EGLContext::new_with_config(
            &egl_display,
            smithay::backend::egl::context::GlAttributes {
                version: (3, 0),
                profile: None,
                debug: false,
                vsync: false,
            },
            smithay::backend::egl::context::PixelFormatRequirements::_8_bit(),
        )?;
        let egl_surface = unsafe {
            EGLSurface::new(
                &egl_display,
                context.pixel_format().unwrap(),
                context.config_id(),
                WlEglWindow(egl_window),
            )?
        };

        // the device dmabufs must be allocated on for multigpu systems
        let main_device = EGLDevice::device_for_display(&egl_display)
            .ok()
            .and_then(|device| device.try_get_render_node().ok().flatten())
            .map(|node| node.dev_id());

        let renderer = unsafe { GlowRenderer::new(context)? };

        // `GlowRenderer::new` unbinds the EGL context? To construct `glow::Context` we
        // need to re-bind it
        unsafe {
            renderer
                .egl_context()
                .make_current_with_surface(&egl_surface)?;
        }

        let glow_context = unsafe {
            glow::Context::from_loader_function(|s| {
                smithay::backend::egl::get_proc_address(s).cast()
            })
        };

        let icon = image::load_from_memory(SPYGLASS_ICON)
            .expect("spyglass logo to load")
            .into_rgba8();

        let (w, h) = icon.dimensions();

        let icon_texture = unsafe {
            let tex = glow_context.create_texture().unwrap();
            glow_context.bind_texture(glow::TEXTURE_2D, Some(tex));
            glow_context.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::SRGB8_ALPHA8.cast_signed(),
                w.cast_signed(),
                h.cast_signed(),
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

        let mut imgui_context = imgui::Context::create();
        imgui_context.set_ini_filename(None);
        let mut imgui_texture_map = Textures::<glow::Texture>::new();

        let imgui_renderer = imgui_glow_renderer::Renderer::new(
            &glow_context,
            &mut imgui_context,
            &mut imgui_texture_map,
            true,
        )?;

        let icon_texture_id = imgui_texture_map.insert(icon_texture);

        Ok(Self {
            glow_context,
            egl_surface,
            renderer,
            main_device,
            imgui_context,
            imgui_renderer,
            imgui_texture_map,
            last_frame: Instant::now(),
            image_textures: HashMap::new(),
            state: ImguiInputState::default(),
            icon_texture_id,
            icon_texture_size: Size::new(w, h).to_f64(),
        })
    }

    pub fn resize(&self, size: Size<i32, Logical>) {
        self.egl_surface.resize(size.w, size.h, 0, 0);
    }

    pub fn get_set_delta_time(&mut self) -> Duration {
        let last = self.last_frame;
        self.last_frame = Instant::now();

        self.last_frame.duration_since(last)
    }

    /// Gets & Sets the restored timestamp and will affect deltatime
    /// Consumes the current input state
    #[expect(clippy::cast_possible_truncation)]
    fn update_imgui_io(&mut self, size: Size<f64, Logical>) {
        let dt = self.get_set_delta_time();

        let io = self.imgui_context.io_mut();
        io.display_size = [size.w as f32, size.h as f32];
        io.display_framebuffer_scale = [1.0, 1.0];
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

    pub(crate) fn import_guest_buffer(
        &mut self,
        buffer: &wayland_server::protocol::wl_buffer::WlBuffer,
    ) -> Option<GlesTexture> {
        let Some(buffer_size) = buffer_dimensions(buffer) else {
            error!("buffer has no size");
            return None;
        };

        let damage = [Rectangle::<i32, Buffer>::from_size(buffer_size)];
        let texture = match self.renderer.import_buffer(buffer, None, &damage) {
            Some(Ok(t)) => t,
            Some(Err(err)) => {
                error!(?err, ?buffer_size, "failed to import buffer");
                return None;
            }
            None => {
                error!("unsupported buffer type");
                return None;
            }
        };

        Some(texture)
    }

    pub(crate) fn draw(
        &mut self,
        host_size: Size<i32, Logical>,
        mirrors: &[Mirror],
        images: &[Image],
        bg_colour: Rgba<u8>,
        guest_buffer: Option<&wayland_server::protocol::wl_buffer::WlBuffer>,
        imgui_data: &[crate::config::spyglass::config::types::Window],
    ) -> Result<(), SpyglassError> {
        self.update_imgui_io(host_size.to_f64());
        let guest_texture = guest_buffer.and_then(|buffer| self.import_guest_buffer(buffer));

        let host_size = host_size.to_physical(Scale::from(1));
        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        {
            let mut frame = self
                .renderer
                .render(&mut target, host_size, Transform::Normal)?;
            frame.clear(to_color(bg_colour), &[Rectangle::from_size(host_size)])?;
            drop(frame.finish()?);
        }
        let has_guest_buffer = guest_buffer.is_some();

        if let Some(guest_texture) = guest_texture {
            draw_guest(&mut self.renderer, &guest_texture, &mut target);

            if !mirrors.is_empty() {
                draw_mirrors(
                    &mut self.renderer,
                    &guest_texture,
                    &mut target,
                    host_size,
                    mirrors,
                )?;
            }
        }

        Self::ensure_image_textures(&mut self.renderer, &mut self.image_textures, images);

        {
            let mut frame = self
                .renderer
                .render(&mut target, host_size, Transform::Flipped180)?;

            for image in images {
                let Some(cached) = self.image_textures.get(&image.path) else {
                    continue;
                };

                let Some((size, texture)) = cached.texture.as_ref() else {
                    continue;
                };

                let size = size.to_f64();

                let src =
                    Rectangle::<f64, Buffer>::new(Point::new(0.0, 0.0), (size.w, size.h).into());

                frame.render_texture_from_to(
                    texture,
                    src,
                    image.dst,
                    &[Rectangle::from_size(image.dst.size)],
                    &[],
                    Transform::Normal,
                    1.0,
                )?;
            }
        }

        drop(target);

        self.render_config_imgui(imgui_data, has_guest_buffer)?;

        self.egl_surface.swap_buffers(None)?;

        Ok(())
    }

    /// Ensures every configured image has an up-to-date imported GL texture.
    ///
    /// Textures are cached by file path and re-loaded only when the file's modification
    /// time changes.
    fn ensure_image_textures(
        renderer: &mut GlowRenderer,
        image_textures: &mut HashMap<PathBuf, CachedImage>,
        images: &[Image],
    ) {
        for image in images {
            let mtime = fs::metadata(&image.path)
                .ok()
                .and_then(|metadata| metadata.modified().ok());

            if image_textures
                .get(&image.path)
                .is_some_and(|cached| cached.mtime == mtime)
            {
                continue;
            }

            let texture = if mtime.is_none() {
                warn!(path = ?image.path, "image overlay file is missing");
                None
            } else {
                match load_image(renderer, &image.path) {
                    Ok(texture) => Some(texture),
                    Err(error) => {
                        warn!(path = ?image.path, ?error, "failed to load image overlay");
                        None
                    }
                }
            };

            image_textures.insert(image.path.clone(), CachedImage { mtime, texture });
        }
    }

    #[expect(clippy::tuple_array_conversions, clippy::cast_possible_truncation)]
    fn render_config_imgui(
        &mut self,
        windows: &[crate::config::spyglass::config::types::Window],
        has_guest_buffer: bool,
    ) -> Result<(), SpyglassError> {
        let [width, height] = self.imgui_context.io().display_size;

        let draw_data = {
            let ui = self.imgui_context.new_frame();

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

            if !has_guest_buffer {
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

            self.imgui_context.render()
        };

        self.imgui_renderer
            .render(&self.glow_context, &self.imgui_texture_map, draw_data)
            .map_err(SpyglassError::ImguiRenderError)?;

        Ok(())
    }
}

/// Loads an image from disk, premultiplies it in place and imports it into a GL texture.
#[expect(clippy::cast_possible_wrap)]
fn load_image(
    renderer: &mut GlowRenderer,
    path: &Path,
) -> Result<(Size<u32, Logical>, GlesTexture), SpyglassError> {
    let mut image = image::ImageReader::open(path)?
        .decode()
        .map_err(|error| SpyglassError::ImageError {
            error,
            path: path.to_path_buf(),
        })?
        .into_rgba8();

    premultiply_rgba8(&mut image);

    let (w, h) = image.dimensions();

    let size = Size::new(w, h);

    let texture =
        renderer.import_memory(&image, Fourcc::Abgr8888, (w as i32, h as i32).into(), false)?;

    Ok((size, texture))
}

fn draw_guest(renderer: &mut GlowRenderer, screen: &GlesTexture, target: &mut GlesTarget) {
    let target_size = target.size();
    let guest_size = screen.size();

    let output: Size<i32, Physical> = crate::compositor::fit::retag(target_size);
    let guest: Size<i32, Physical> = crate::compositor::fit::retag(guest_size);

    let src = Rectangle::<i32, Buffer>::from_size(guest_size).to_f64();
    let fit = Fit::centered(output, guest);
    let dst = fit.dst;

    let visible = Rectangle::<i32, Physical>::from_size(output)
        .intersection(dst)
        .map(|r| Rectangle::new(r.loc - dst.loc, r.size));

    {
        let mut frame = match renderer.render(target, output, Transform::Flipped180) {
            Ok(frame) => frame,
            Err(err) => {
                error!(?err, "failed to start guest frame");
                return;
            }
        };

        // this render is visible for the host, mirrors are sampled from the GlesTexture so it
        // does not affect the possible sampling space.
        if let Some(local) = visible
            && let Err(err) = Frame::render_texture_from_to(
                &mut frame,
                screen,
                src,
                dst,
                &[local],
                &[],
                Transform::Normal,
                1.0,
            )
        {
            error!(?err, "failed to render buffer");
        }

        if let Err(err) = frame.finish() {
            error!(?err, "failed to finish frame");
        }
    }
}

#[expect(clippy::cast_possible_wrap)]
fn draw_mirrors(
    renderer: &mut GlowRenderer,
    screen: &GlesTexture,
    target: &mut GlesTarget,
    size: Size<i32, Physical>,
    mirrors: &[Mirror],
) -> Result<(), SpyglassError> {
    // looks blurry without setting to nearest and then reseting to linear at the end of the
    // function
    renderer.upscale_filter(TextureFilter::Nearest)?;

    {
        let mut frame = renderer.render(target, size, Transform::Flipped180)?;

        for (src, dst) in mirrors {
            let src_f = Rectangle::<f64, Buffer>::new(
                (f64::from(src.loc.x), f64::from(src.loc.y)).into(),
                (f64::from(src.size.w), f64::from(src.size.h)).into(),
            );

            let dst_p = Rectangle::<i32, Physical>::new(
                (dst.loc.x as i32, dst.loc.y as i32).into(),
                (dst.size.w as i32, dst.size.h as i32).into(),
            );

            frame.render_texture_from_to(
                screen,
                src_f,
                dst_p,
                &[Rectangle::from_size(dst_p.size)],
                &[],
                Transform::Normal,
                1.0,
            )?;
        }

        drop(frame.finish()?);
    }

    renderer.upscale_filter(TextureFilter::Linear)?;

    Ok(())
}

struct WaylandNativeDisplay(*mut c_void);

unsafe impl Send for WaylandNativeDisplay {}

impl EGLNativeDisplay for WaylandNativeDisplay {
    fn supported_platforms(&self) -> Vec<EGLPlatform<'_>> {
        vec![
            // see: https://www.khronos.org/registry/EGL/extensions/KHR/EGL_KHR_platform_wayland.txt
            egl_platform!(PLATFORM_WAYLAND_KHR, self.0, &["EGL_KHR_platform_wayland"]),
            // see: https://www.khronos.org/registry/EGL/extensions/EXT/EGL_EXT_platform_wayland.txt
            egl_platform!(PLATFORM_WAYLAND_EXT, self.0, &["EGL_EXT_platform_wayland"]),
        ]
    }
}

struct WlEglWindow(WlEglSurface);

unsafe impl EGLNativeSurface for WlEglWindow {
    unsafe fn create(
        &self,
        display: &Arc<EGLDisplayHandle>,
        config_id: ffi::egl::types::EGLConfig,
    ) -> Result<*const c_void, EGLError> {
        // Same surface attributes as Smithay's winit backend.
        static ATTRIBUTES: [ffi::EGLint; 3] = [
            ffi::egl::RENDER_BUFFER.cast_signed(),
            ffi::egl::BACK_BUFFER.cast_signed(),
            ffi::egl::NONE.cast_signed(),
        ];

        wrap_egl_call_ptr(|| unsafe {
            ffi::egl::CreatePlatformWindowSurfaceEXT(
                display.handle,
                config_id,
                self.0.ptr().cast_mut(),
                ATTRIBUTES.as_ptr(),
            )
        })
    }

    fn resize(&self, width: i32, height: i32, dx: i32, dy: i32) -> bool {
        self.0.resize(width, height, dx, dy);
        true
    }

    fn identifier(&self) -> Option<String> {
        Some(APP_ID.to_string())
    }
}

fn to_color(colour: Rgba<u8>) -> Color32F {
    let colour = premultiply(colour);

    Color32F::new(
        f32::from(colour.r) / 255.0,
        f32::from(colour.g) / 255.0,
        f32::from(colour.b) / 255.0,
        f32::from(colour.a) / 255.0,
    )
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
