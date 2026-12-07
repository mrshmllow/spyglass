use rgb::{ColorComponentMap as _, Rgba};

pub fn premultiply(colour: Rgba<u8>) -> Rgba<u8> {
    let a = u16::from(colour.a);

    colour.map_colors(|c| u8::try_from(u16::from(c) * a / 255).expect("at most u8::MAX"))
}

/// Premultiplies a raw RGBA8 buffer in place, rounding each component
pub fn premultiply_rgba8(buffer: &mut [u8]) {
    let (pixels, ..) = buffer.as_chunks_mut::<4>();

    for px in pixels {
        let a = u16::from(px[3]);

        for c in &mut px[..3] {
            *c = u8::try_from((u16::from(*c) * a + 127) / 255)
                .expect("premultiplied component is at most u8::MAX");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::premultiply_rgba8;

    #[test]
    fn premultiplies_rgb_by_alpha_in_place() {
        let mut buffer = [255, 128, 0, 255, 255, 128, 0, 128];
        premultiply_rgba8(&mut buffer);

        // fully opaque pixel is unchanged
        assert_eq!(&buffer[..4], &[255, 128, 0, 255]);

        // half alpha: (255*128+127)/255 = 128, (128*128+127)/255 = 64, 0 stays 0
        assert_eq!(&buffer[4..], &[128, 64, 0, 128]);
    }

    #[test]
    fn transparent_pixels_become_black() {
        let mut buffer = [255, 255, 255, 0];
        premultiply_rgba8(&mut buffer);

        assert_eq!(buffer, [0, 0, 0, 0]);
    }
}
