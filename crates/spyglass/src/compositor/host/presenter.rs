use std::time::{Duration, Instant};
use std::{collections::HashMap, ffi::c_void, path::PathBuf, sync::Arc};

use fast_image_resize::MulDiv;
use glow::{HasContext, NativeTexture};
use image::RgbaImage;
use imgui::{Condition, Key, MouseButton, StyleVar, TextureId, Textures, WindowFlags};
use rgb::Rgb;
use smithay::backend::allocator::Fourcc;
use smithay::backend::egl::EGLDevice;
use smithay::backend::egl::context::PixelFormatRequirements;
use smithay::backend::egl::display::EGLDisplayHandle;
use smithay::backend::egl::native::{EGLNativeDisplay, EGLNativeSurface, EGLPlatform};
use smithay::backend::egl::{EGLContext, EGLDisplay, EGLError, EGLSurface, ffi, wrap_egl_call_ptr};
use smithay::backend::renderer::gles::GlesTexture;
use smithay::backend::renderer::glow::{GlowFrame, GlowRenderer};
use smithay::backend::renderer::{Bind, Color32F, Frame, ImportMem, Renderer, Texture};
use smithay::egl_platform;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform};
use tracing::{trace, warn};
use wayland_client::QueueHandle;
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

use crate::compositor::APP_ID;
use crate::compositor::app::{Image, Mirror};
use crate::compositor::colour::premultiply_alpha;
use crate::compositor::fit::Fit;
use crate::config::spyglass::config::types::Element;
use crate::error::SpyglassError;
use crate::image_thread::LoadImageResult;

/// cadence at which the animation timer re-checks while images are still loading or
/// streaming frames in, about 30 fps
pub const ANIMATION_TICK: Duration = Duration::from_millis(33);

/// upper bound on how long the animation timer sleeps once every image has finished
/// loading
const IDLE_TICK: Duration = Duration::from_secs(1);

const STATUS_TEXT_PADDING: f32 = 20.0;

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

#[derive(Debug)]
struct ImageFrame {
    texture: GlesTexture,
    size: Size<u32, Logical>,
}

struct CachedImage {
    /// when a newer generation comes, we should forget the old textures
    generation: u64,

    /// `None` if loading failed or has not produced a frame yet.
    textures: Option<Vec<ImageFrame>>,

    /// cumulative end-times of each frame
    cumulative: Vec<Duration>,

    /// false if the image is animated and the image loader has not sent the final frame. we should
    /// hold the latest loaded frame until this value is true again.
    has_end: bool,

    loaded_at: Instant,

    /// index of the frame last returned by [`CachedImage::frame_at`], `None` if nothing
    /// has been drawn yet.
    drawn: Option<usize>,
}

pub struct CursorImage {
    pub size: Size<i32, Buffer>,
    pub hotspot: Point<u32, Logical>,
    pub base_size: u32,
    pub loaded_size: u32,
    pub pixels: RgbaImage,
}

struct CursorTexture {
    hotspot: Point<u32, Logical>,
    base_size: u32,
    loaded_size: u32,
    texture: GlesTexture,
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

    /// number of images the loader has queued for decoding
    pending: usize,

    pub(crate) state: ImguiInputState,

    icon_texture_id: TextureId,
    icon_texture_size: Size<f64, Logical>,

    cursor: CursorTexture,
}

impl HostPresenter {
    #[expect(clippy::too_many_lines)]
    pub fn new(
        surface: &WlSurface,
        connection: &Connection,
        cursor: CursorImage,
    ) -> Result<Self, SpyglassError> {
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
            PixelFormatRequirements {
                alpha_bits: Some(0),
                ..PixelFormatRequirements::_8_bit()
            },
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

        let mut renderer = unsafe { GlowRenderer::new(context)? };

        // `GlowRenderer::new` unbinds the EGL context? To construct `glow::Context` we
        // need to re-bind it
        unsafe {
            renderer
                .egl_context()
                .make_current_with_surface(&egl_surface)?;

            // prevent swap_buffers from blocking
            if ffi::egl::SwapInterval(egl_display.get_display_handle().handle, 0) == ffi::egl::FALSE
            {
                warn!("eglSwapInterval(0) failed");
            }
        }

        let glow_context = unsafe {
            glow::Context::from_loader_function(|s| {
                smithay::backend::egl::get_proc_address(s).cast()
            })
        };

        let cursor = import_cursor_texture(&mut renderer, cursor)?;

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
            cursor,
            glow_context,
            egl_surface,
            renderer,
            main_device,
            imgui_context,
            imgui_renderer,
            imgui_texture_map,
            last_frame: Instant::now(),
            image_textures: HashMap::new(),
            pending: 0,
            state: ImguiInputState::default(),
            icon_texture_id,
            icon_texture_size: icon_texture_size.to_f64(),
        })
    }

    pub fn load_cursor(&mut self, cursor: CursorImage) -> Result<(), SpyglassError> {
        self.cursor = import_cursor_texture(&mut self.renderer, cursor)?;

        Ok(())
    }

    pub fn resize(&self, size: Size<i32, Physical>) {
        self.egl_surface.resize(size.w, size.h, 0, 0);
    }

    pub fn get_set_delta_time(&mut self) -> Duration {
        let last = self.last_frame;
        self.last_frame = Instant::now();

        self.last_frame.duration_since(last)
    }

    /// How long the animation timer should sleep before its next wakeup.
    ///
    /// - due frame: immediately
    ///
    /// - an image is still loading: capped at [`ANIMATION_TICK`]
    ///
    /// - otherwise: exactly until the next frame switch, capped at [`IDLE_TICK`]
    pub(crate) fn animation_wait(&self, images: &[Image]) -> Duration {
        let now = Instant::now();
        let mut wait = IDLE_TICK;

        for image in images {
            let Some(cached) = self.image_textures.get(&image.path) else {
                // not loaded yet
                wait = wait.min(ANIMATION_TICK);
                continue;
            };

            if !cached.has_end {
                wait = wait.min(ANIMATION_TICK);
            }

            let Some((index, until_switch)) = cached.position(now) else {
                continue;
            };

            // covers scheduled switches and frames still arriving
            if cached.drawn != Some(index) {
                return Duration::ZERO;
            }

            if let Some(remaining) = until_switch {
                wait = wait.min(remaining);
            }
        }

        wait
    }

    /// Gets & Sets the restored timestamp and will affect deltatime
    /// Consumes the current input state
    #[expect(clippy::cast_possible_truncation)]
    fn update_imgui_io(&mut self, logical: Size<f64, Logical>, physical: Size<f64, Physical>) {
        let dt = self.get_set_delta_time();

        let io = self.imgui_context.io_mut();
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

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        surface: &WlSurface,
        qh: &QueueHandle<super::Host>,
        request_frame: bool,
        host_size: (Size<i32, Physical>, Size<i32, Logical>),
        mirrors: &[Mirror],
        images: &[Image],
        bg_colour: Rgb<u8>,
        guest_texture: Option<GlesTexture>,
        imgui_data: &[crate::config::spyglass::config::types::Window],
        cursor_position: Option<Point<f64, Logical>>,
    ) -> Result<(), SpyglassError> {
        self.update_imgui_io(host_size.1.to_f64(), host_size.0.to_f64());
        // let guest_texture = guest_buffer.and_then(|buffer| self.import_guest_buffer(buffer));

        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        let has_guest_texture = guest_texture.is_some();

        {
            let mut frame =
                self.renderer
                    .render(&mut target, host_size.0, Transform::Flipped180)?;

            frame.clear(to_color(bg_colour), &[Rectangle::from_size(host_size.0)])?;

            if let Some(guest_texture) = guest_texture {
                draw_guest_quad(&mut frame, &guest_texture, host_size.0)?;

                if !mirrors.is_empty() {
                    draw_mirror_quads(&mut frame, &guest_texture, mirrors)?;
                }
            }

            draw_image_quads(&mut frame, images, &mut self.image_textures)?;

            if let Some(cursor_pos) = cursor_position {
                draw_cursor_quad(&mut frame, &self.cursor, cursor_pos, host_size)?;
            }
            drop(frame.finish()?);
        }

        drop(target);

        if !imgui_data.is_empty() || self.is_loading_images().is_some() {
            self.render_config_imgui(imgui_data, has_guest_texture)?;
        }

        if request_frame {
            surface.frame(qh, ());
        }

        self.egl_surface.swap_buffers(None)?;

        Ok(())
    }

    pub fn is_loading_images(&self) -> Option<usize> {
        (self.pending > 0).then_some(self.pending)
    }

    #[expect(clippy::tuple_array_conversions, clippy::cast_possible_truncation)]
    fn render_config_imgui(
        &mut self,
        windows: &[crate::config::spyglass::config::types::Window],
        has_guest_buffer: bool,
    ) -> Result<(), SpyglassError> {
        let [width, height] = self.imgui_context.io().display_size;
        let images_loading = self.is_loading_images();

        let draw_data = {
            let ui = self.imgui_context.new_frame();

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

    pub fn handle_image_load_event(
        &mut self,
        result: &LoadImageResult,
    ) -> Result<(), SpyglassError> {
        match result {
            LoadImageResult::Frame {
                path,
                generation,
                buffer,
                delay,
            } => {
                trace!(?path, ?generation, ?delay, "recv frame");

                let image = self.image_textures.entry(path.clone()).or_default();

                // this event is for an older version of the image, discard
                if *generation < image.generation {
                    return Ok(());
                }

                // a newer generation invalidates every frame of the previous one
                if *generation > image.generation {
                    image.generation = *generation;
                    image.textures = None;
                    image.cumulative.clear();
                    image.has_end = false;
                    image.loaded_at = Instant::now();
                }

                let (w, h) = buffer.dimensions();

                // load the image frame into memory
                let texture = self.renderer.import_memory(
                    buffer,
                    Fourcc::Abgr8888,
                    (w.cast_signed(), h.cast_signed()).into(),
                    false,
                )?;

                let frame = ImageFrame {
                    texture,
                    size: Size::new(w, h),
                };

                let previous_end = image.cumulative.last().copied().unwrap_or(Duration::ZERO);
                image.cumulative.push(previous_end + *delay);

                if let Some(textures) = image.textures.as_mut() {
                    textures.push(frame);
                } else {
                    image.textures = Some(vec![frame]);
                }
            }
            LoadImageResult::EndOfStream { path, generation } => {
                let Some(stored) = self.image_textures.get_mut(path) else {
                    return Ok(());
                };

                // this event is for an older version of the image, discard
                if *generation < stored.generation {
                    return Ok(());
                }

                stored.has_end = true;
            }
            LoadImageResult::Failed { path, generation } => {
                let image = self.image_textures.entry(path.clone()).or_default();

                // this event is for an older version of the image, discard
                if *generation < image.generation {
                    return Ok(());
                }

                // mark the load as finished so the animation timer stops polling; the
                // frames of a later generation replace everything anyway
                image.generation = *generation;
                image.has_end = true;
            }
            LoadImageResult::Progress { pending } => {
                self.pending = *pending;
            }
        }

        Ok(())
    }
}

impl CachedImage {
    /// The frame to display at `now`, and how long until it changes.
    #[expect(clippy::cast_possible_truncation)]
    fn position(&self, now: Instant) -> Option<(usize, Option<Duration>)> {
        let last = self.textures.as_ref()?.len().checked_sub(1)?;
        let total = self.cumulative.last().copied().unwrap_or_default();
        let elapsed = now.saturating_duration_since(self.loaded_at);

        // if we either have no frames, if the image is still, or we have not received the final
        // frame. if we haven't received the final frame, and we are being called for some frame
        // after that, we hold still.
        if last == 0 || total.is_zero() || (!self.has_end && elapsed >= total) {
            return Some((last, None));
        }

        let t = if self.has_end {
            Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64)
        } else {
            elapsed
        };

        let index = self.cumulative.partition_point(|&end| end <= t);
        Some((index, Some(self.cumulative[index].checked_sub(t).unwrap())))
    }

    fn frame_at(&mut self) -> Option<&ImageFrame> {
        let (index, _) = self.position(Instant::now())?;
        self.drawn = Some(index);
        self.textures.as_ref()?.get(index)
    }
}

impl Default for CachedImage {
    fn default() -> Self {
        Self {
            generation: 0,
            textures: None,
            cumulative: Vec::new(),
            has_end: false,
            loaded_at: Instant::now(),
            drawn: None,
        }
    }
}

fn draw_guest_quad(
    frame: &mut GlowFrame,
    guest_texture: &GlesTexture,
    host_size: Size<i32, Physical>,
) -> Result<(), SpyglassError> {
    let guest_size = guest_texture.size();

    let guest: Size<i32, Physical> = crate::compositor::fit::retag(guest_size);
    let src = Rectangle::<i32, Buffer>::from_size(guest_size).to_f64();
    let dst = Fit::centered(host_size, guest).dst;

    let Some(local) = Rectangle::<i32, Physical>::from_size(host_size)
        .intersection(dst)
        .map(|r| Rectangle::new(r.loc - dst.loc, r.size))
    else {
        return Ok(());
    };

    frame.render_texture_from_to(
        guest_texture,
        src,
        dst,
        &[local],
        &[],
        Transform::Normal,
        1.0,
    )?;

    Ok(())
}

fn draw_mirror_quads(
    frame: &mut GlowFrame,
    guest_texture: &GlesTexture,
    mirrors: &[Mirror],
) -> Result<(), SpyglassError> {
    for (src, dst) in mirrors {
        let src_f = Rectangle::<f64, Buffer>::new(
            (f64::from(src.loc.x), f64::from(src.loc.y)).into(),
            (f64::from(src.size.w), f64::from(src.size.h)).into(),
        );

        let dst_p = Rectangle::<i32, Physical>::new(
            (dst.loc.x.cast_signed(), dst.loc.y.cast_signed()).into(),
            (dst.size.w.cast_signed(), dst.size.h.cast_signed()).into(),
        );

        frame.render_texture_from_to(
            guest_texture,
            src_f,
            dst_p,
            &[Rectangle::from_size(dst_p.size)],
            &[],
            Transform::Normal,
            1.0,
        )?;
    }

    Ok(())
}

fn import_cursor_texture(
    renderer: &mut GlowRenderer,
    mut cursor: CursorImage,
) -> Result<CursorTexture, SpyglassError> {
    premultiply_alpha(&MulDiv::default(), &mut cursor.pixels)?;

    let texture = renderer.import_memory(
        &cursor.pixels,
        Fourcc::Abgr8888,
        (cursor.size.w, cursor.size.h).into(),
        false,
    )?;

    Ok(CursorTexture {
        hotspot: cursor.hotspot,
        base_size: cursor.base_size,
        loaded_size: cursor.loaded_size,
        texture,
    })
}

#[expect(clippy::cast_possible_truncation)]
fn draw_cursor_quad(
    frame: &mut GlowFrame,
    cursor: &CursorTexture,
    cursor_pos: Point<f64, Logical>,
    (physical, logical): (Size<i32, Physical>, Size<i32, Logical>),
) -> Result<(), SpyglassError> {
    let sx = f64::from(physical.w) / f64::from(logical.w);
    let sy = f64::from(physical.h) / f64::from(logical.h);

    let tex_size: Size<i32, Buffer> = cursor.texture.size();

    let src = Rectangle::<i32, Buffer>::from_size(tex_size).to_f64();

    // scale from the loaded cursor nominal size to the target physical size
    let loaded_size = f64::from(cursor.loaded_size.max(1));
    let base_size = f64::from(cursor.base_size);
    let tex_size_x = (base_size * sx) / loaded_size;
    let tex_size_y = (base_size * sy) / loaded_size;

    let dst_loc = Point::<i32, Physical>::new(
        f64::mul_add(f64::from(cursor.hotspot.x), -tex_size_x, cursor_pos.x * sx).round() as i32,
        f64::mul_add(f64::from(cursor.hotspot.y), -tex_size_y, cursor_pos.y * sy).round() as i32,
    );
    let dst_size = Size::<i32, Physical>::new(
        (f64::from(tex_size.w) * tex_size_x).round() as i32,
        (f64::from(tex_size.h) * tex_size_y).round() as i32,
    );
    let dst = Rectangle::new(dst_loc, dst_size);

    frame.render_texture_from_to(
        &cursor.texture,
        src,
        dst,
        &[Rectangle::from_size(dst.size)],
        &[],
        Transform::Normal,
        1.0,
    )?;

    Ok(())
}

fn draw_image_quads(
    frame: &mut GlowFrame,
    images: &[Image],
    image_textures: &mut HashMap<PathBuf, CachedImage>,
) -> Result<(), SpyglassError> {
    for image in images {
        let Some(cached) = image_textures.get_mut(&image.path) else {
            continue;
        };

        let Some(texture) = cached.frame_at() else {
            continue;
        };

        let size = texture.size.to_f64();

        let src = Rectangle::<f64, Buffer>::new(Point::new(0.0, 0.0), (size.w, size.h).into());

        frame.render_texture_from_to(
            &texture.texture,
            src,
            image.dst,
            &[Rectangle::from_size(image.dst.size)],
            &[],
            Transform::Normal,
            1.0,
        )?;
    }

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

fn to_color(colour: Rgb<u8>) -> Color32F {
    Color32F::new(
        f32::from(colour.r) / 255.0,
        f32::from(colour.g) / 255.0,
        f32::from(colour.b) / 255.0,
        1.0,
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
