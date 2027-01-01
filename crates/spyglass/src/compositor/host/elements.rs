use std::collections::{HashMap, hash_map::Entry};

use crate::{
    compositor::{
        fit::retag,
        guest::OverlayTextures,
        host::{
            Size,
            presenter::{
                COLOUR_KEY_DEFAULT_TOLERANCE, COLOUR_KEY_NOTHING_MAP, COLOUR_KEY_U_IN_NAMES,
                COLOUR_KEY_U_OUT_NAMES, CachedImage, ElementCache, PresenterShaders,
            },
        },
    },
    config::{SceneObject, resolved::resolve_rect},
};
use backend_kdl::schema::{AnchorPosition, TextSpan};
use cosmic_text::{Attrs, Color, Metrics, Shaping, Style, Weight};
use hex_color::HexColor;
use indexmap::IndexMap;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::WaylandSurfaceRenderElement,
                texture::{TextureBuffer, TextureRenderElement},
            },
            gles::{GlesTexture, Uniform, UniformValue, element::TextureShaderElement},
            glow::GlowRenderer,
        },
    },
    utils::{Buffer, Logical, Physical, Point, Rectangle, Transform},
};
use tiny_skia::{Paint, PixmapMut, Rect};

use crate::{
    compositor::host::presenter::{CachedText, TextData},
    error::SpyglassError,
};

smithay::render_elements! {
    pub SpyglassRenderElement<=GlowRenderer>;
    Wayland = WaylandSurfaceRenderElement<GlowRenderer>,
    Memory = MemoryRenderBufferRenderElement<GlowRenderer>,

    Texture = TextureRenderElement<GlesTexture> ,
    TextureShader = TextureShaderElement
}

impl CachedText {
    fn rasterize(text_data: &mut TextData, spans: &[TextSpan]) -> Result<Self, SpyglassError> {
        let metrics = Metrics::new(24.0, 40.0);
        let mut buffer = cosmic_text::Buffer::new(&mut text_data.font_system, metrics);

        let attrs = Attrs::new();
        buffer.set_size(None, None);

        buffer.set_rich_text(
            spans.iter().map(|span| {
                (
                    span.text.as_str(),
                    Attrs::new()
                        .color(Color::rgba(
                            span.colour.r,
                            span.colour.g,
                            span.colour.b,
                            span.colour.a,
                        ))
                        .weight(if span.bold {
                            Weight::BOLD
                        } else {
                            Weight::NORMAL
                        })
                        .style(if span.italic {
                            Style::Italic
                        } else {
                            Style::Normal
                        }),
                )
            }),
            &attrs,
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut text_data.font_system, false);

        let (mut max_w, mut max_h) = (0.0_f32, 0.0_f32);

        for run in buffer.layout_runs() {
            max_w = max_w.max(run.line_w);
            max_h = max_h.max(run.line_top + run.line_height);
        }

        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size =
            Size::<u32, Logical>::new(max_w.ceil().max(0.0) as u32, max_h.ceil().max(0.0) as u32);

        if size.w == 0 || size.h == 0 {
            return Ok(Self { buffer: None });
        }

        let (Ok(w), Ok(h)) = (i32::try_from(size.w), i32::try_from(size.h)) else {
            return Ok(Self { buffer: None });
        };
        let buffer_size = Size::<i32, Buffer>::new(w, h);

        let text_color = cosmic_text::Color::rgb(0xFF, 0xFF, 0xFF);

        let mut pixels =
            MemoryRenderBuffer::new(Fourcc::Abgr8888, buffer_size, 1, Transform::Normal, None);

        pixels.render().draw(|mem| {
            mem.fill(0);

            let mut pixmap = PixmapMut::from_bytes(mem, size.w, size.h).unwrap();
            let mut paint = Paint::default();

            buffer.draw(
                &mut text_data.font_system,
                &mut text_data.swash_cache,
                text_color,
                |x, y, rw, rh, c| {
                    paint.set_color_rgba8(c.r(), c.g(), c.b(), c.a());

                    #[expect(clippy::cast_precision_loss)]
                    let rect = Rect::from_xywh(x as f32, y as f32, rw as f32, rh as f32);
                    if let Some(rect) = rect {
                        pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
                    }
                },
            );

            Ok::<_, SpyglassError>(vec![Rectangle::from_size(buffer_size)])
        })?;

        Ok(Self {
            buffer: Some((retag(buffer_size), pixels)),
        })
    }

    fn element(
        &self,
        renderer: &mut GlowRenderer,
        anchor: AnchorPosition,
        offset: Point<i32, Physical>,
        host_size: Size<i32, Physical>,
    ) -> Result<Option<SpyglassRenderElement>, SpyglassError> {
        let Some((text_size, ref buffer)) = self.buffer else {
            return Ok(None);
        };

        let dst = resolve_rect(Some(anchor), offset, text_size, host_size);

        Ok(Some(
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                dst.loc.to_f64(),
                buffer,
                None,
                None,
                Some(retag(dst.size)),
                Kind::Unspecified,
            )?
            .into(),
        ))
    }
}

impl CachedImage {
    fn element(
        &self,
        renderer: &mut GlowRenderer,
        anchor: Option<AnchorPosition>,
        offset: Point<i32, Physical>,
        host_size: Size<i32, Physical>,
        size: (Option<i32>, Option<i32>),
    ) -> Result<Option<SpyglassRenderElement>, SpyglassError> {
        let Some((ref tex_size, ref buffer)) = self.buffer else {
            return Ok(None);
        };

        let w = size
            .0
            .unwrap_or_else(|| i32::try_from(tex_size.w).unwrap_or(i32::MAX));
        let h = size
            .1
            .unwrap_or_else(|| i32::try_from(tex_size.h).unwrap_or(i32::MAX));

        if w <= 0 || h <= 0 {
            return Ok(None);
        }

        let dst = resolve_rect(anchor, offset, Size::new(w, h), host_size);
        let src = Rectangle::from_size(tex_size.to_f64());

        Ok(Some(
            MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                dst.loc.to_f64(),
                buffer,
                None,
                Some(src),
                Some(retag(dst.size)),
                Kind::Unspecified,
            )?
            .into(),
        ))
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn mirror_element(
    guest_texture: &TextureBuffer<GlesTexture>,
    src: Rectangle<i32, Physical>,
    dst: Rectangle<i32, Physical>,
    colour_keys: &IndexMap<HexColor, (Option<HexColor>, Option<u8>)>,
    shaders: &PresenterShaders,
) -> Option<SpyglassRenderElement> {
    if src.size.w <= 0 || src.size.h <= 0 || dst.size.w <= 0 || dst.size.h <= 0 {
        return None;
    }

    let src_f = Rectangle::<f64, Logical>::new(
        (f64::from(src.loc.x), f64::from(src.loc.y)).into(),
        (f64::from(src.size.w), f64::from(src.size.h)).into(),
    );

    let inner = TextureRenderElement::from_texture_buffer(
        dst.loc.to_f64(),
        guest_texture,
        Some(1.0),
        Some(src_f),
        Some(retag(dst.size)),
        Kind::Unspecified,
    );

    if colour_keys.is_empty() {
        return Some(inner.into());
    }

    let floatify = |c: &HexColor| c.to_be_bytes().map(|c| f32::from(c) / 255.0);

    let uniform = colour_keys
        .iter()
        .map(|(r#in, (out, tolerance))| {
            (
                floatify(r#in),
                out.as_ref().map_or(COLOUR_KEY_NOTHING_MAP, floatify),
                (f32::from(tolerance.unwrap_or(COLOUR_KEY_DEFAULT_TOLERANCE)) + 0.5) / 255.0,
            )
        })
        .enumerate()
        .flat_map(|(i, (r#in, out, tolerance))| {
            [
                (
                    &COLOUR_KEY_U_IN_NAMES[i],
                    [r#in[0], r#in[1], r#in[2], tolerance],
                ),
                (&COLOUR_KEY_U_OUT_NAMES[i], out),
            ]
        })
        .map(|(name, v)| Uniform::new(name, UniformValue::_4f(v[0], v[1], v[2], v[3])))
        .chain(std::iter::once(Uniform::new(
            "key_count",
            colour_keys.len() as i32,
        )))
        .collect();

    Some(TextureShaderElement::new(inner, shaders.colour_key.clone(), uniform).into())
}

pub struct GetSceneElementArguments<'a> {
    pub renderer: &'a mut GlowRenderer,
    pub host_size: Size<i32, Physical>,
    pub object: &'a SceneObject,
    pub cache: &'a mut ElementCache,
    pub text_data: &'a mut TextData,
    pub overlays: &'a mut HashMap<u32, Vec<WaylandSurfaceRenderElement<GlowRenderer>>>,
    pub guest_texture: Option<&'a TextureBuffer<GlesTexture>>,
    pub out: &'a mut Vec<SpyglassRenderElement>,
    pub shaders: &'a PresenterShaders,
}

fn get_scene_element(arguments: GetSceneElementArguments) -> Result<(), SpyglassError> {
    let GetSceneElementArguments {
        renderer,
        host_size,
        object,
        cache,
        text_data,
        overlays,
        guest_texture,
        out,
        shaders,
    } = arguments;

    match object {
        SceneObject::Image {
            path,
            anchor,
            offset,
            size,
            ..
        } => {
            let Some(image) = cache.images.get(path) else {
                return Ok(());
            };

            let Some(elem) = image.element(renderer, *anchor, *offset, host_size, *size)? else {
                return Ok(());
            };

            out.push(elem);
        }
        SceneObject::Mirror {
            src,
            dst,
            colour_keys,
            ..
        } => {
            let Some(guest_texture) = guest_texture else {
                return Ok(());
            };

            let Some(mirror) = mirror_element(guest_texture, *src, *dst, colour_keys, shaders)
            else {
                return Ok(());
            };

            out.push(mirror);
        }
        SceneObject::Overlay { window_id, .. } => {
            let Some(elements) = overlays.remove(window_id) else {
                return Ok(());
            };

            out.extend(elements.into_iter().map(Into::into));
        }
        SceneObject::Text {
            anchor,
            offset,
            spans,
            ..
        } => {
            let cached = match cache.texts.entry(spans.to_vec()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(CachedText::rasterize(text_data, spans)?),
            };

            if let Some(elem) = cached.element(renderer, *anchor, *offset, host_size)? {
                out.push(elem);
            }
        }
    }

    Ok(())
}

pub fn collect_scene_elements(
    renderer: &mut GlowRenderer,
    host_size: Size<i32, Physical>,
    objects: &[SceneObject],
    mut overlay_textures: OverlayTextures,
    cache: &mut ElementCache,
    text_data: &mut TextData,
    shaders: &PresenterShaders,
) -> Result<Vec<SpyglassRenderElement>, SpyglassError> {
    let mut elements = Vec::new();

    let split = objects.partition_point(|obj| obj.depth() < 0);

    // elements array is built front to back
    // floating elements
    elements.extend(
        overlay_textures
            .unmanaged_overlays
            .into_iter()
            .rev()
            .flatten()
            .map(Into::into),
    );

    // next highest
    for object in objects[split..].iter().rev() {
        get_scene_element(GetSceneElementArguments {
            renderer,
            host_size,
            object,
            cache,
            text_data,
            overlays: &mut overlay_textures.overlays,
            guest_texture: overlay_textures.main_texture.as_ref(),
            out: &mut elements,
            shaders,
        })?;
    }

    if let Some(main) = overlay_textures.main {
        elements.extend(main.into_iter().map(Into::into));
    }

    for object in objects[..split].iter().rev() {
        get_scene_element(GetSceneElementArguments {
            renderer,
            host_size,
            object,
            cache,
            text_data,
            overlays: &mut overlay_textures.overlays,
            guest_texture: overlay_textures.main_texture.as_ref(),
            out: &mut elements,
            shaders,
        })?;
    }

    Ok(elements)
}
