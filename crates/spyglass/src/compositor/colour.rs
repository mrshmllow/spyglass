use fast_image_resize::{MulDiv, PixelType, images::Image};
use image::RgbaImage;

use crate::error::SpyglassError;

pub fn premultiply_alpha(mul_div: &MulDiv, img: &mut RgbaImage) -> Result<(), SpyglassError> {
    let (w, h) = img.dimensions();

    let mut view = Image::from_slice_u8(w, h, img, PixelType::U8x4)?;
    mul_div.multiply_alpha_inplace(&mut view)?;

    Ok(())
}
