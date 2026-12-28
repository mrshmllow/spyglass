use std::num::NonZeroU32;
use std::{collections::HashMap, ffi::c_void, path::PathBuf, sync::Arc};

use cosmic_text::{FontSystem, SwashCache};
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::{
    MemoryRenderBuffer, MemoryRenderBufferRenderElement,
};
use smithay::backend::renderer::utils::draw_render_elements;

use crate::compositor::host::elements::{SpyglassRenderElement, collect_scene_elements};
use crate::config::{DebugWindow, SceneObject};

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
use smithay::backend::renderer::glow::GlowRenderer;
use smithay::backend::renderer::{
    Bind, Color32F, Frame, Offscreen, Renderer, Texture, TextureFilter,
};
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

#[derive(Default)]
pub struct CachedImage {
    /// when a newer generation comes, we should forget the old texture
    generation: u64,

    /// `None` if loading failed or has not produced a texture yet.
    pub buffer: Option<(Size<u32, Logical>, MemoryRenderBuffer)>,
}

pub struct CursorImage {
    pub size: Size<i32, Buffer>,
    pub hotspot: Point<u32, Logical>,
    pub base_size: u32,
    pub loaded_size: u32,
    pub pixels: RgbaImage,
}

pub struct CachedCursor {
    hotspot: Point<u32, Logical>,
    base_size: u32,
    loaded_size: u32,
    size: Size<i32, Buffer>,
    buffer: MemoryRenderBuffer,
}

pub struct CachedText {
    pub buffer: Option<MemoryRenderBuffer>,
}

pub struct ElementCache {
    pub images: HashMap<PathBuf, CachedImage>,
    pub texts: HashMap<String, CachedText>,
    pub cursor: CachedCursor,
}

// used to host the visual editor
pub struct OffscreenTarget {
    texture: GlesTexture,
    egui_id: egui::TextureId,
    size: Size<i32, Physical>,
}

pub struct TextData {
    pub font_system: FontSystem,
    pub swash_cache: SwashCache,
}

pub struct HostPresenter {
    pub(crate) offscreen: Option<OffscreenTarget>,
    gl: Arc<glow::Context>,

    pub egl_surface: EGLSurface,
    pub renderer: GlowRenderer,
    /// device the renderer allocates on
    pub(crate) main_device: Option<u64>,

    element_cache: ElementCache,

    /// number of images the loader has queued for decoding
    pending: usize,

    pub egui_context: EguiContext,

    text_data: TextData,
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

        let cursor = CachedCursor::new(cursor)?;

        let egui_context = EguiContext::new(Arc::clone(&glow_context))?;

        Ok(Self {
            offscreen: None,
            gl: glow_context,
            egl_surface,
            renderer,
            main_device,
            pending: 0,
            egui_context,
            element_cache: ElementCache {
                images: HashMap::new(),
                texts: HashMap::new(),
                cursor,
            },
            text_data: TextData {
                font_system: FontSystem::new(),
                swash_cache: SwashCache::new(),
            },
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
        self.element_cache.cursor = CachedCursor::new(cursor)?;

        Ok(())
    }

    pub fn resize(&self, size: Size<i32, Physical>) {
        self.egl_surface.resize(size.w, size.h, 0, 0);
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

        if let Some(pos) = cursor_position {
            elements.push(
                self.element_cache
                    .cursor
                    .element(&mut self.renderer, pos, host_size)?,
            );
        }

        elements.extend(collect_scene_elements(
            &mut self.renderer,
            host_size.0,
            objects,
            textures,
            &mut self.element_cache,
            &mut self.text_data,
        )?);

        let mut target = self.renderer.bind(&mut self.egl_surface)?;

        {
            let mut frame =
                self.renderer
                    .render(&mut target, host_size.0, Transform::Flipped180)?;

            let damage = [Rectangle::from_size(host_size.0)];

            frame.clear(to_color(bg_colour), &damage)?;

            draw_render_elements(&mut frame, 1.0, &elements, &damage)?;

            if !egui_data.is_empty() {
                self.egui_context
                    .render_config_egui(host_size.1.to_f64(), host_size.0, egui_data);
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
        textures: OverlayTextures,
        cursor_position: Option<Point<f64, Logical>>,
        mut build_ui: impl FnMut(&mut egui::Ui, egui::TextureId, Size<i32, Physical>),
    ) -> Result<(), SpyglassError> {
        let (offscreen_egui_id, offscreen_size) = {
            let offscreen = self.ensure_offscreen(host_size.0)?;
            (offscreen.egui_id, offscreen.size)
        };

        let scene_elements = collect_scene_elements(
            &mut self.renderer,
            host_size.0,
            objects,
            textures,
            &mut self.element_cache,
            &mut self.text_data,
        )?;

        let cursor_element = cursor_position
            .map(|pos| {
                self.element_cache
                    .cursor
                    .element(&mut self.renderer, pos, host_size)
            })
            .transpose()?;

        let offscreen_result: Result<(), SpyglassError> = (|| {
            let offscreen = self.offscreen.as_mut().expect("offscreen just ensured");
            let mut target = self.renderer.bind(&mut offscreen.texture)?;
            let mut frame = self
                .renderer
                .render(&mut target, offscreen_size, Transform::Normal)?;

            let damage = [Rectangle::from_size(offscreen_size)];

            frame.clear(to_color(bg_colour), &damage)?;
            draw_render_elements(&mut frame, 1.0, &scene_elements, &damage)?;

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

            let damage = [Rectangle::from_size(host_size.0)];

            frame.clear(to_color(bg_colour), &damage)?;

            self.egui_context
                .paint_ui(host_size.1.to_f64(), host_size.0, |ui| {
                    build_ui(ui, offscreen_egui_id, offscreen_size);
                });

            if let Some(ref cursor_element) = cursor_element {
                draw_render_elements(
                    &mut frame,
                    1.0,
                    std::slice::from_ref(cursor_element),
                    &damage,
                )?;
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

                let buffer = MemoryRenderBuffer::from_slice(
                    buffer,
                    Fourcc::Abgr8888,
                    Size::new(w.cast_signed(), h.cast_signed()),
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
    fn new(mut cursor: CursorImage) -> Result<Self, SpyglassError> {
        premultiply_alpha(&MulDiv::default(), &mut cursor.pixels)?;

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
        let base_size = f64::from(self.base_size);
        let scale_x = (base_size * sx) / loaded_size;
        let scale_y = (base_size * sy) / loaded_size;

        let dst_loc = Point::<f64, Physical>::new(
            f64::mul_add(f64::from(self.hotspot.x), -scale_x, cursor_pos.x * sx).round(),
            f64::mul_add(f64::from(self.hotspot.y), -scale_y, cursor_pos.y * sy).round(),
        );
        let dst_size = Size::<i32, Logical>::new(
            (f64::from(self.size.w) * scale_x).round() as i32,
            (f64::from(self.size.h) * scale_y).round() as i32,
        );

        Ok(MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            dst_loc,
            &self.buffer,
            None,
            None,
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
