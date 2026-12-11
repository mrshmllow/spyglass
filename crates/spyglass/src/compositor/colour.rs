use fast_image_resize::{MulDiv, PixelType, images::Image};
use image::RgbaImage;

use crate::error::SpyglassError;

pub fn premultiply_alpha(mul_div: &MulDiv, img: &mut RgbaImage) -> Result<(), SpyglassError> {
    let (w, h) = img.dimensions();

    let mut view = Image::from_slice_u8(w, h, img, PixelType::U8x4)?;
    mul_div.multiply_alpha_inplace(&mut view)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use fast_image_resize::MulDiv;
    use image::RgbaImage;

    use super::premultiply_alpha;

    #[test]
    fn premultiplies_rgb_by_alpha_in_place() {
        let mul_div = MulDiv::default();
        let mut img = RgbaImage::from_raw(2, 1, vec![255, 128, 0, 255, 255, 128, 0, 128]).unwrap();
        premultiply_alpha(&mul_div, &mut img).unwrap();

        // fully opaque pixel is unchanged
        assert_eq!(&img.as_raw()[..4], &[255, 128, 0, 255]);

        // half alpha: (255*128+127)/255 = 128, (128*128+127)/255 = 64, 0 stays 0
        assert_eq!(&img.as_raw()[4..], &[128, 64, 0, 128]);
    }

    #[test]
    fn transparent_pixels_become_black() {
        let mul_div = MulDiv::default();
        let mut img = RgbaImage::from_raw(1, 1, vec![255, 255, 255, 0]).unwrap();
        premultiply_alpha(&mul_div, &mut img).unwrap();

        assert_eq!(img.as_raw(), &[0, 0, 0, 0]);
    }
}
