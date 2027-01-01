use crate::compositor::fit::retag;
use crate::compositor::host::elements::{SpyglassRenderElement, collect_scene_elements};
use crate::config::{DebugWindow, SceneObject};
use crate::{ADWAITA_MONO_BYTES, ADWAITA_SANS_ITALIC_BYTES, ADWAITA_SANS_REGULAR_BYTES};
use backend_kdl::schema::TextSpan;
use backend_kdl::types::COLOUR_KEY_MAX_MAPS;
use cosmic_text::fontdb::Source;
use cosmic_text::{FontSystem, SwashCache};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::element::texture::{TextureBuffer, TextureRenderElement};
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::input::pointer::CursorIcon;
use std::borrow::BorrowMut;
use std::num::NonZeroU32;
use std::sync::LazyLock;
use std::{
    collections::HashMap,
    ffi::c_void,
    path::{Path, PathBuf},
    sync::Arc,
};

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
use smithay::backend::renderer::gles::{
    GlesRenderer, GlesTexProgram, GlesTexture, UniformName, UniformType,
};
use smithay::backend::renderer::glow::GlowRenderer;
use smithay::backend::renderer::{Bind, Color32F, Frame, Offscreen, Renderer, TextureFilter};
use smithay::egl_platform;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform};
use tracing::{trace, warn};
use wayland_client::QueueHandle;
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

use crate::compositor::APP_ID;
use crate::compositor::colour::premultiply_alpha;
use crate::compositor::guest::OverlayTextures;
use crate::compositor::host::egui_state::EguiContext;
use crate::error::SpyglassError;
use crate::image_thread::LoadImageResult;

pub const COLOUR_KEY_NOTHING_MAP: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
pub const COLOUR_KEY_DEFAULT_TOLERANCE: u8 = 0;

pub static COLOUR_KEY_U_IN_NAMES: LazyLock<[String; COLOUR_KEY_MAX_MAPS]> =
    LazyLock::new(|| std::array::from_fn(|i| format!("u_in[{i}]")));
pub static COLOUR_KEY_U_OUT_NAMES: LazyLock<[String; COLOUR_KEY_MAX_MAPS]> =
    LazyLock::new(|| std::array::from_fn(|i| format!("u_out[{i}]")));

#[derive(Default)]
pub struct CachedImage {
    /// when a newer generation comes, we should forget the old texture
    generation: u64,

    /// `None` if loading failed or has not produced a texture yet.
    pub buffer: Option<(Size<u32, Logical>, MemoryRenderBuffer)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CursorImagePixelsType {
    Premultiplied,
    StraightAlpha,
}

#[derive(Debug)]
pub struct CursorImage {
    pub size: Size<i32, Buffer>,
    pub hotspot: Point<u32, Logical>,
    pub base_size: NonZeroU32,
    pub loaded_size: u32,
    pub pixels: RgbaImage,
    pub pixels_type: CursorImagePixelsType,
}

pub struct CachedCursor {
    hotspot: Point<u32, Logical>,
    base_size: NonZeroU32,
    loaded_size: u32,
    size: Size<i32, Buffer>,
    buffer: MemoryRenderBuffer,
}

pub struct CachedText {
    pub buffer: Option<(Size<i32, Physical>, MemoryRenderBuffer)>,
}

#[derive(Default)]
pub struct CursorCache {
    active: CursorIcon,
    by_icon: HashMap<CursorIcon, PathBuf>,
    by_path: HashMap<PathBuf, CachedCursor>,
    mul_div: MulDiv,
}

impl CursorCache {
    pub fn clear(&mut self) {
        self.by_icon.clear();
        self.by_path.clear();
    }

    #[must_use]
    pub fn has_icon(&self, icon: CursorIcon) -> bool {
        self.by_icon
            .get(&icon)
            .is_some_and(|path| self.by_path.contains_key(path))
    }

    #[must_use]
    pub fn has_path(&self, path: &Path) -> bool {
        self.by_path.contains_key(path)
    }

    #[must_use]
    pub fn icon_path(&self, icon: CursorIcon) -> Option<&PathBuf> {
        self.by_icon.get(&icon)
    }

    pub fn insert_path(&mut self, path: PathBuf, cursor: CursorImage) -> Result<(), SpyglassError> {
        let cached = CachedCursor::new(cursor, &self.mul_div)?;
        self.by_path.insert(path, cached);
        Ok(())
    }

    pub fn map_icon(&mut self, icon: CursorIcon, path: PathBuf) {
        self.by_icon.insert(icon, path);
    }

    pub const fn set_active(&mut self, icon: CursorIcon) {
        self.active = icon;
    }

    fn get(&self, icon: CursorIcon) -> Option<&CachedCursor> {
        self.by_icon
            .get(&icon)
            .and_then(|path| self.by_path.get(path))
            .or_else(|| {
                self.by_icon
                    .get(&CursorIcon::Default)
                    .and_then(|path| self.by_path.get(path))
            })
    }
}

pub struct ElementCache {
    pub images: HashMap<PathBuf, CachedImage>,
    pub texts: HashMap<Vec<TextSpan>, CachedText>,
    pub cursor: CursorCache,
}

// used to host the visual editor
pub struct OffscreenTarget {
    texture: GlesTexture,
    egui_id: egui::TextureId,
    size: Size<i32, Physical>,
}

pub struct EguiTarget {
    texture: GlesTexture,
    buffer: TextureBuffer<GlesTexture>,
    size: Size<i32, Physical>,
}

pub struct TextData {
    pub font_system: FontSystem,
    pub swash_cache: SwashCache,
}

pub struct PresenterShaders {
    pub colour_key: GlesTexProgram,
}

pub struct HostPresenter {
    pub(crate) offscreen: Option<OffscreenTarget>,
    gl: Arc<glow::Context>,

    pub egl_surface: EGLSurface,
    pub renderer: GlowRenderer,
    /// device the renderer allocates on
    pub(crate) main_device: Option<u64>,

    element_cache: ElementCache,
    shaders: PresenterShaders,

    /// number of images the loader has queued for decoding
    pending: usize,

    pub egui_context: EguiContext,
    egui_target: Option<EguiTarget>,

    text_data: TextData,
}

impl HostPresenter {
    pub fn new(
        surface: &WlSurface,
        connection: &Connection,
        default_cursor_path: PathBuf,
        default_cursor: CursorImage,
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

        let mut cursor_cache = CursorCache::default();
        cursor_cache.insert_path(default_cursor_path.clone(), default_cursor)?;
        cursor_cache.map_icon(CursorIcon::Default, default_cursor_path);
        cursor_cache.set_active(CursorIcon::Default);

        let egui_context = EguiContext::new(Arc::clone(&glow_context))?;

        let mut font_system = FontSystem::new_with_fonts([
            Source::Binary(Arc::new(ADWAITA_SANS_REGULAR_BYTES)),
            Source::Binary(Arc::new(ADWAITA_SANS_ITALIC_BYTES)),
            Source::Binary(Arc::new(ADWAITA_MONO_BYTES)),
        ]);

        font_system.db_mut().set_sans_serif_family("Adwaita Sans");
        font_system.db_mut().set_monospace_family("Adwaita Mono");

        let colour_key = BorrowMut::<GlesRenderer>::borrow_mut(&mut renderer)
            .compile_custom_texture_shader(
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../gpu/colour_key.frag"
                )),
                &(COLOUR_KEY_U_IN_NAMES
                    .iter()
                    .chain(COLOUR_KEY_U_OUT_NAMES.iter())
                    .map(|n| UniformName::new(n, UniformType::_4f)))
                .chain(std::iter::once(UniformName::new(
                    "key_count",
                    UniformType::_1i,
                )))
                .collect::<Vec<_>>(),
            )?;

        Ok(Self {
            offscreen: None,
            egui_target: None,
            gl: glow_context,
            egl_surface,
            renderer,
            main_device,
            pending: 0,
            egui_context,
            element_cache: ElementCache {
                images: HashMap::new(),
                texts: HashMap::new(),
                cursor: cursor_cache,
            },
            text_data: TextData {
                font_system,
                swash_cache: SwashCache::new(),
            },
            shaders: PresenterShaders { colour_key },
        })
    }

    fn clear_egui_target(&mut self) -> Result<(), SpyglassError> {
        if let Some(old) = self.egui_target.take() {
            drop(old);

            self.renderer.cleanup_texture_cache()?;
        }

        Ok(())
    }

    fn ensure_egui_target(&mut self, size: Size<i32, Physical>) -> Result<(), SpyglassError> {
        if self
            .egui_target
            .as_ref()
            .is_some_and(|target| target.size == size)
        {
            return Ok(());
        }

        self.clear_egui_target()?;

        let texture: GlesTexture = Offscreen::<GlesTexture>::create_buffer(
            &mut self.renderer,
            Fourcc::Abgr8888,
            retag(size),
        )?;

        let buffer = TextureBuffer::from_texture(
            &self.renderer,
            texture.clone(),
            1,
            Transform::Flipped180,
            None,
        );

        self.egui_target = Some(EguiTarget {
            texture,
            buffer,
            size,
        });

        Ok(())
    }

    fn render_egui_element(
        &mut self,
        size: Size<i32, Physical>,
        paint: impl FnOnce(&mut EguiContext),
    ) -> Result<SpyglassRenderElement, SpyglassError> {
        self.ensure_egui_target(size)?;

        let render_result: Result<(), SpyglassError> = (|| {
            let egui_target = self.egui_target.as_mut().expect("egui target just ensured");
            let mut target = self.renderer.bind(&mut egui_target.texture)?;
            let mut frame =
                self.renderer
                    .render(&mut target, egui_target.size, Transform::Normal)?;

            let damage = [Rectangle::from_size(egui_target.size)];
            frame.clear(Color32F::new(0.0, 0.0, 0.0, 0.0), &damage)?;

            paint(&mut self.egui_context);

            frame.finish().map(drop).map_err(Into::into)
        })();

        if let Err(err) = render_result {
            let _ = self.clear_egui_target();
            return Err(err);
        }

        let egui_target = self.egui_target.as_ref().expect("egui target just ensured");

        Ok(TextureRenderElement::from_texture_buffer(
            Point::from((0.0, 0.0)),
            &egui_target.buffer,
            Some(1.0),
            None,
            None,
            Kind::Unspecified,
        )
        .into())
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

    pub const fn cursor_cache(&self) -> &CursorCache {
        &self.element_cache.cursor
    }

    pub const fn cursor_cache_mut(&mut self) -> &mut CursorCache {
        &mut self.element_cache.cursor
    }

    pub fn resize(&mut self, size: Size<i32, Physical>) -> Result<(), SpyglassError> {
        self.egl_surface.resize(size.w, size.h, 0, 0);
        self.clear_egui_target()?;

        Ok(())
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
        textures: OverlayTextures,
        egui_data: &[DebugWindow],
        cursor_position: Option<Point<f64, Logical>>,
    ) -> Result<(), SpyglassError> {
        let mut elements = Vec::new();

        if let Some(pos) = cursor_position
            && let Some(cursor) = self
                .element_cache
                .cursor
                .get(self.element_cache.cursor.active)
        {
            elements.push(cursor.element(&mut self.renderer, pos, host_size)?);
        }

        if !egui_data.is_empty() {
            elements.push(self.render_egui_element(host_size.0, |egui| {
                egui.render_config_egui(host_size.1.to_f64(), host_size.0, egui_data);
            })?);
        }

        elements.extend(collect_scene_elements(
            &mut self.renderer,
            host_size.0,
            objects,
            textures,
            &mut self.element_cache,
            &mut self.text_data,
            &self.shaders,
        )?);

        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        {
            let mut frame =
                self.renderer
                    .render(&mut target, host_size.0, Transform::Flipped180)?;

            let damage = [Rectangle::from_size(host_size.0)];

            frame.clear(to_color(bg_colour), &damage)?;

            draw_render_elements(&mut frame, 1.0, &elements, &damage)?;

            drop(frame.finish()?);
        }

        drop(elements);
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
        textures: OverlayTextures,
        cursor_position: Option<Point<f64, Logical>>,
        mut build_ui: impl FnMut(&mut egui::Ui, egui::TextureId, Size<i32, Physical>),
    ) -> Result<(), SpyglassError> {
        let (offscreen_egui_id, offscreen_size) = {
            let offscreen = self.ensure_offscreen(host_size.0)?;
            (offscreen.egui_id, offscreen.size)
        };

        let offscreen_result: Result<(), SpyglassError> = (|| {
            let scene_elements = collect_scene_elements(
                &mut self.renderer,
                host_size.0,
                objects,
                textures,
                &mut self.element_cache,
                &mut self.text_data,
                &self.shaders,
            )?;

            let offscreen = self.offscreen.as_mut().expect("offscreen just ensured");
            let mut target = self.renderer.bind(&mut offscreen.texture)?;
            let mut frame = self
                .renderer
                .render(&mut target, offscreen_size, Transform::Normal)?;

            let damage = [Rectangle::from_size(offscreen_size)];

            frame.clear(to_color(bg_colour), &damage)?;
            draw_render_elements(&mut frame, 1.0, &scene_elements, &damage)?;

            drop(scene_elements);
            frame.finish().map(drop).map_err(Into::into)
        })();

        if let Err(err) = offscreen_result {
            let _ = self.clear_offscreen();
            return Err(err);
        }

        let mut elements = Vec::with_capacity(2);
        if let Some(pos) = cursor_position
            && let Some(cursor) = self.element_cache.cursor.get(CursorIcon::Default)
        {
            elements.push(cursor.element(&mut self.renderer, pos, host_size)?);
        }
        elements.push(self.render_egui_element(host_size.0, |egui| {
            egui.paint_ui(host_size.1.to_f64(), host_size.0, |ui| {
                build_ui(ui, offscreen_egui_id, offscreen_size);
            });
        })?);

        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        {
            let mut frame =
                self.renderer
                    .render(&mut target, host_size.0, Transform::Flipped180)?;

            let damage = [Rectangle::from_size(host_size.0)];

            frame.clear(to_color(bg_colour), &damage)?;
            draw_render_elements(&mut frame, 1.0, &elements, &damage)?;

            drop(frame.finish()?);
        }

        drop(elements);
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

    pub fn handle_image_load_event(&mut self, result: &LoadImageResult) {
        match result {
            LoadImageResult::Loaded {
                path,
                generation,
                buffer,
            } => {
                trace!(?path, ?generation, "recv image");

                let image = self.element_cache.images.entry(path.clone()).or_default();

                // this event is for an older version of the image, discard
                if *generation < image.generation {
                    return;
                }

                let (w, h) = buffer.dimensions();
                let (Ok(buf_w), Ok(buf_h)) = (i32::try_from(w), i32::try_from(h)) else {
                    warn!(?path, w, h, "image dimensions exceed i32::MAX");
                    return;
                };

                let buffer = MemoryRenderBuffer::from_slice(
                    buffer,
                    Fourcc::Abgr8888,
                    Size::new(buf_w, buf_h),
                    1,
                    Transform::Normal,
                    None,
                );

                image.generation = *generation;
                image.buffer = Some((Size::new(w, h), buffer));
            }
            LoadImageResult::Failed { path, generation } => {
                let image = self.element_cache.images.entry(path.clone()).or_default();

                // this event is for an older version of the image, discard
                if *generation < image.generation {
                    return;
                }

                image.generation = *generation;
            }
            LoadImageResult::Progress { pending } => {
                self.pending = *pending;
            }
        }
    }
}

impl CachedCursor {
    fn new(mut cursor: CursorImage, mul_div: &MulDiv) -> Result<Self, SpyglassError> {
        if cursor.pixels_type == CursorImagePixelsType::StraightAlpha {
            premultiply_alpha(mul_div, &mut cursor.pixels)?;
        }

        let buffer = MemoryRenderBuffer::from_slice(
            &cursor.pixels,
            Fourcc::Abgr8888,
            (cursor.size.w, cursor.size.h),
            1,
            Transform::Normal,
            None,
        );

        Ok(Self {
            hotspot: cursor.hotspot,
            base_size: cursor.base_size,
            loaded_size: cursor.loaded_size,
            size: cursor.size,
            buffer,
        })
    }

    fn element(
        &self,
        renderer: &mut GlowRenderer,
        cursor_pos: Point<f64, Logical>,
        (physical, logical): (Size<i32, Physical>, Size<i32, Logical>),
    ) -> Result<SpyglassRenderElement, SpyglassError> {
        let sx = f64::from(physical.w) / f64::from(logical.w);
        let sy = f64::from(physical.h) / f64::from(logical.h);

        let loaded_size = f64::from(self.loaded_size.max(1));
        let base_size = f64::from(self.base_size.get());
        let scale_x = (base_size * sx) / loaded_size;
        let scale_y = (base_size * sy) / loaded_size;

        let dst_loc = Point::<f64, Physical>::new(
            f64::mul_add(f64::from(self.hotspot.x), -scale_x, cursor_pos.x * sx).round(),
            f64::mul_add(f64::from(self.hotspot.y), -scale_y, cursor_pos.y * sy).round(),
        );
        #[expect(clippy::cast_possible_truncation)]
        let dst_size = Size::<i32, Logical>::new(
            (f64::from(self.size.w) * scale_x)
                .round()
                .clamp(0.0, f64::from(i32::MAX)) as i32,
            (f64::from(self.size.h) * scale_y)
                .round()
                .clamp(0.0, f64::from(i32::MAX)) as i32,
        );

        let src = Rectangle::from_size(Size::new(f64::from(self.size.w), f64::from(self.size.h)));

        Ok(MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            dst_loc,
            &self.buffer,
            None,
            Some(src),
            Some(dst_size),
            Kind::Cursor,
        )?
        .into())
    }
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
