use std::num::NonZeroU32;
use std::time::{Duration, Instant};
use std::{collections::HashMap, ffi::c_void, path::Path, path::PathBuf, sync::Arc};

use backend_kdl::schema::AnchorPosition;

use crate::config::{DebugWindow, SceneObject, resolved::resolve_rect};

use fast_image_resize::MulDiv;
use glow::HasContext;
use image::RgbaImage;
use rgb::Rgb;
use smithay::backend::allocator::Fourcc;
use smithay::backend::egl::EGLDevice;
use smithay::backend::egl::context::PixelFormatRequirements;
use smithay::backend::egl::display::EGLDisplayHandle;
use smithay::backend::egl::native::{EGLNativeDisplay, EGLNativeSurface, EGLPlatform};
use smithay::backend::egl::{EGLContext, EGLDisplay, EGLError, EGLSurface, ffi, wrap_egl_call_ptr};
use smithay::backend::renderer::gles::GlesTexture;
use smithay::backend::renderer::glow::{GlowFrame, GlowRenderer};
use smithay::backend::renderer::{
    Bind, Color32F, Frame, ImportMem, Offscreen, Renderer, Texture, TextureFilter,
};
use smithay::egl_platform;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform};
use tracing::{trace, warn};
use wayland_client::QueueHandle;
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

use crate::compositor::APP_ID;
use crate::compositor::colour::premultiply_alpha;
use crate::compositor::fit::Fit;
use crate::compositor::guest::{OverlayQuad, OverlayTextures};
use crate::compositor::host::egui_state::EguiContext;
use crate::error::SpyglassError;
use crate::image_thread::LoadImageResult;

/// cadence at which the animation timer re-checks while images are still loading or
/// streaming frames in, about 30 fps
pub const ANIMATION_TICK: Duration = Duration::from_millis(33);

/// upper bound on how long the animation timer sleeps once every image has finished
/// loading
const IDLE_TICK: Duration = Duration::from_secs(1);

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

// used to host the visual editor
pub struct OffscreenTarget {
    texture: GlesTexture,
    egui_id: egui::TextureId,
    size: Size<i32, Physical>,
}

pub struct HostPresenter {
    pub(crate) offscreen: Option<OffscreenTarget>,
    gl: Arc<glow::Context>,

    pub egl_surface: EGLSurface,
    pub renderer: GlowRenderer,
    /// device the renderer allocates on
    pub(crate) main_device: Option<u64>,

    image_textures: HashMap<PathBuf, CachedImage>,

    /// number of images the loader has queued for decoding
    pending: usize,

    cursor: CursorTexture,

    pub egui_context: EguiContext,
}

impl HostPresenter {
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

        renderer.downscale_filter(TextureFilter::Nearest)?;
        renderer.upscale_filter(TextureFilter::Nearest)?;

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

        let glow_context = Arc::new(unsafe {
            glow::Context::from_loader_function(|s| {
                smithay::backend::egl::get_proc_address(s).cast()
            })
        });

        let cursor = import_cursor_texture(&mut renderer, cursor)?;

        let egui_context = EguiContext::new(Arc::clone(&glow_context))?;

        Ok(Self {
            offscreen: None,
            gl: glow_context,
            cursor,
            egl_surface,
            renderer,
            main_device,
            image_textures: HashMap::new(),
            pending: 0,
            egui_context,
        })
    }

    fn clear_offscreen(&mut self) -> Result<(), SpyglassError> {
        if let Some(old) = self.offscreen.take() {
            let egui_id = old.egui_id;
            drop(old);

            self.renderer.cleanup_texture_cache()?;
            self.egui_context.painter.free_texture(egui_id);
        }

        Ok(())
    }

    pub(crate) fn ensure_offscreen(
        &mut self,
        size: Size<i32, Physical>,
    ) -> Result<&OffscreenTarget, SpyglassError> {
        if self
            .offscreen
            .as_ref()
            .is_some_and(|offscreen| offscreen.size == size)
        {
            return Ok(self.offscreen.as_ref().unwrap());
        }

        self.clear_offscreen()?;

        let texture: GlesTexture = self
            .renderer
            .create_buffer(Fourcc::Abgr8888, crate::compositor::fit::retag(size))?;

        let native =
            glow::NativeTexture(NonZeroU32::new(texture.tex_id()).expect("valid GL texture id"));

        unsafe {
            self.gl.bind_texture(glow::TEXTURE_2D, Some(native));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR.cast_signed(),
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR.cast_signed(),
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            self.gl.bind_texture(glow::TEXTURE_2D, None);
        }

        let egui_id = self.egui_context.painter.register_native_texture(native);

        Ok(self.offscreen.insert(OffscreenTarget {
            texture,
            egui_id,
            size,
        }))
    }

    pub fn load_cursor(&mut self, cursor: CursorImage) -> Result<(), SpyglassError> {
        self.cursor = import_cursor_texture(&mut self.renderer, cursor)?;

        Ok(())
    }

    pub fn resize(&self, size: Size<i32, Physical>) {
        self.egl_surface.resize(size.w, size.h, 0, 0);
    }

    /// How long the animation timer should sleep before its next wakeup.
    ///
    /// - due frame: immediately
    ///
    /// - an image is still loading: capped at [`ANIMATION_TICK`]
    ///
    /// - otherwise: exactly until the next frame switch, capped at [`IDLE_TICK`]
    pub(crate) fn animation_wait(&self, objects: &[SceneObject]) -> Duration {
        let now = Instant::now();
        let mut wait = IDLE_TICK;

        for object in objects {
            let SceneObject::Image { path, .. } = object else {
                continue;
            };

            let Some(cached) = self.image_textures.get(path) else {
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

    pub(crate) const fn is_loading_images(&self) -> bool {
        self.pending > 0
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        surface: &WlSurface,
        qh: &QueueHandle<super::Host>,
        request_frame: bool,
        host_size: (Size<i32, Physical>, Size<i32, Logical>),
        objects: &[SceneObject],
        bg_colour: Rgb<u8>,
        textures: &OverlayTextures,
        egui_data: &[DebugWindow],
        cursor_position: Option<Point<f64, Logical>>,
    ) -> Result<(), SpyglassError> {
        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        {
            let mut frame =
                self.renderer
                    .render(&mut target, host_size.0, Transform::Flipped180)?;

            render_scene_to_frame(
                &mut frame,
                host_size,
                objects,
                bg_colour,
                textures,
                &mut self.image_textures,
            )?;

            if !egui_data.is_empty() {
                self.egui_context
                    .render_config_egui(host_size.1.to_f64(), host_size.0, egui_data);
            }

            if let Some(cursor_pos) = cursor_position {
                draw_cursor_quad(&mut frame, &self.cursor, cursor_pos, host_size)?;
            }

            drop(frame.finish()?);
        }

        drop(target);

        self.commit_egl_frame(surface, qh, request_frame)
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn draw_visual_edit(
        &mut self,
        surface: &WlSurface,
        qh: &QueueHandle<super::Host>,
        request_frame: bool,
        host_size: (Size<i32, Physical>, Size<i32, Logical>),
        objects: &[SceneObject],
        bg_colour: Rgb<u8>,
        textures: &OverlayTextures,
        cursor_position: Option<Point<f64, Logical>>,
        mut build_ui: impl FnMut(&mut egui::Ui, egui::TextureId, Size<i32, Physical>),
    ) -> Result<(), SpyglassError> {
        let (offscreen_egui_id, offscreen_size) = {
            let offscreen = self.ensure_offscreen(host_size.0)?;
            (offscreen.egui_id, offscreen.size)
        };

        let offscreen_result: Result<(), SpyglassError> = (|| {
            let offscreen = self.offscreen.as_mut().expect("offscreen just ensured");
            let mut target = self.renderer.bind(&mut offscreen.texture)?;
            let mut frame = self
                .renderer
                .render(&mut target, offscreen_size, Transform::Normal)?;

            render_scene_to_frame(
                &mut frame,
                host_size,
                objects,
                bg_colour,
                textures,
                &mut self.image_textures,
            )?;

            frame.finish().map(drop).map_err(Into::into)
        })();

        if let Err(err) = offscreen_result {
            let _ = self.clear_offscreen();
            return Err(err);
        }

        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        {
            let mut frame =
                self.renderer
                    .render(&mut target, host_size.0, Transform::Flipped180)?;

            frame.clear(to_color(bg_colour), &[Rectangle::from_size(host_size.0)])?;

            self.egui_context
                .paint_ui(host_size.1.to_f64(), host_size.0, |ui| {
                    build_ui(ui, offscreen_egui_id, offscreen_size);
                });

            if let Some(cursor_pos) = cursor_position {
                draw_cursor_quad(&mut frame, &self.cursor, cursor_pos, host_size)?;
            }

            drop(frame.finish()?);
        }

        drop(target);

        self.commit_egl_frame(surface, qh, request_frame)
    }

    fn commit_egl_frame(
        &self,
        surface: &WlSurface,
        qh: &QueueHandle<super::Host>,
        request_frame: bool,
    ) -> Result<(), SpyglassError> {
        if request_frame {
            surface.frame(qh, ());
        }

        self.egl_surface.swap_buffers(None)?;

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

// renders the scene to a generic target
fn render_scene_to_frame(
    frame: &mut GlowFrame,
    host_size: (Size<i32, Physical>, Size<i32, Logical>),
    objects: &[SceneObject],
    bg_colour: Rgb<u8>,
    textures: &OverlayTextures,
    image_textures: &mut HashMap<PathBuf, CachedImage>,
) -> Result<(), SpyglassError> {
    frame.clear(to_color(bg_colour), &[Rectangle::from_size(host_size.0)])?;

    // split the objects into too sides, before and after minecraft
    // minecraft is a virtual object with index 0.
    let split = objects.partition_point(|obj| obj.depth() < 0);
    for object in &objects[..split] {
        draw_scene_object(
            frame,
            object,
            textures.main.as_ref(),
            image_textures,
            &textures.overlays,
            host_size.0,
        )?;
    }

    if let Some(ref guest_texture) = textures.main {
        draw_main_guest_quad(frame, guest_texture, host_size.0)?;
    }

    for object in &objects[split..] {
        draw_scene_object(
            frame,
            object,
            textures.main.as_ref(),
            image_textures,
            &textures.overlays,
            host_size.0,
        )?;
    }

    for overlay in &textures.unmanaged_overlays {
        draw_overlay_guest_quad(frame, overlay, host_size.0)?;
    }

    Ok(())
}

/// draws an overlay texture (aka, ninb)
fn draw_overlay_guest_quad(
    frame: &mut GlowFrame,
    overlay: &OverlayQuad,
    host_size: Size<i32, Physical>,
) -> Result<(), SpyglassError> {
    let tex_size = overlay.texture.size();
    let src = Rectangle::<i32, Buffer>::from_size(tex_size).to_f64();
    let dst = overlay.dest;

    let Some(local) = Rectangle::<i32, Physical>::from_size(host_size)
        .intersection(dst)
        .map(|r| Rectangle::new(r.loc - dst.loc, r.size))
    else {
        return Ok(());
    };

    frame.render_texture_from_to(
        &overlay.texture,
        src,
        dst,
        &[local],
        &[],
        Transform::Normal,
        overlay.alpha,
    )?;

    Ok(())
}

/// draws the main guest texture (aka, minecraft)
fn draw_main_guest_quad(
    frame: &mut GlowFrame,
    guest_texture: &GlesTexture,
    host_size: Size<i32, Physical>,
) -> Result<(), SpyglassError> {
    let guest_size = guest_texture.size();

    let guest: Size<i32, Physical> = crate::compositor::fit::retag(guest_size);
    let src = Rectangle::<i32, Buffer>::from_size(guest_size).to_f64();
    let dst = Fit::centred(host_size, guest).dst;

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

fn draw_scene_object(
    frame: &mut GlowFrame,
    object: &SceneObject,
    guest_texture: Option<&GlesTexture>,
    image_textures: &mut HashMap<PathBuf, CachedImage>,
    overlays: &HashMap<u32, OverlayQuad>,
    host_size: Size<i32, Physical>,
) -> Result<(), SpyglassError> {
    match object {
        SceneObject::Image {
            path,
            anchor,
            offset,
            size,
            ..
        } => draw_image_quad(
            frame,
            path,
            *anchor,
            *offset,
            *size,
            host_size,
            image_textures,
        ),
        SceneObject::Mirror { src, dst, .. } => {
            let Some(guest_texture) = guest_texture else {
                return Ok(());
            };
            draw_mirror_quad(frame, guest_texture, *src, *dst)
        }
        SceneObject::Overlay { window_id, .. } => {
            if let Some(quad) = overlays.get(window_id) {
                draw_overlay_guest_quad(frame, quad, host_size)?;
            }
            Ok(())
        }
    }
}

fn draw_mirror_quad(
    frame: &mut GlowFrame,
    guest_texture: &GlesTexture,
    src: Rectangle<i32, Physical>,
    dst: Rectangle<i32, Physical>,
) -> Result<(), SpyglassError> {
    if src.size.w <= 0 || src.size.h <= 0 || dst.size.w <= 0 || dst.size.h <= 0 {
        return Ok(());
    }

    let src_f = Rectangle::<f64, Buffer>::new(
        (f64::from(src.loc.x), f64::from(src.loc.y)).into(),
        (f64::from(src.size.w), f64::from(src.size.h)).into(),
    );

    frame.render_texture_from_to(
        guest_texture,
        src_f,
        dst,
        &[Rectangle::from_size(dst.size)],
        &[],
        Transform::Normal,
        1.0,
    )?;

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

fn draw_image_quad(
    frame: &mut GlowFrame,
    path: &Path,
    anchor: Option<AnchorPosition>,
    offset: Point<i32, Physical>,
    size: (Option<i32>, Option<i32>),
    host_size: Size<i32, Physical>,
    image_textures: &mut HashMap<PathBuf, CachedImage>,
) -> Result<(), SpyglassError> {
    let Some(cached) = image_textures.get_mut(path) else {
        return Ok(());
    };

    let Some(image_frame) = cached.frame_at() else {
        return Ok(());
    };

    let w = size
        .0
        .unwrap_or_else(|| i32::try_from(image_frame.size.w).unwrap_or(i32::MAX));
    let h = size
        .1
        .unwrap_or_else(|| i32::try_from(image_frame.size.h).unwrap_or(i32::MAX));
    if w <= 0 || h <= 0 {
        return Ok(());
    }

    let dst = resolve_rect(anchor, offset, Size::new(w, h), host_size);

    let tex_size = image_frame.size.to_f64();
    let src = Rectangle::<f64, Buffer>::new(Point::new(0.0, 0.0), (tex_size.w, tex_size.h).into());

    frame.render_texture_from_to(
        &image_frame.texture,
        src,
        dst,
        &[Rectangle::from_size(dst.size)],
        &[],
        Transform::Normal,
        1.0,
    )?;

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
