use super::{Result, multiply};
use crate::{ImageError, ImageFormat, ImageNotice, decode_image_with_fonts, image::svg};
use eoc_model::{Crop, Picture};
use eoc_text::Fonts;
use tiny_skia::Pixmap;

fn sample(
    start: u32,
    end: u32,
    source: u32,
    pixels: u32,
) -> impl Iterator<Item = (usize, usize, f64)> + Clone {
    let lo = f64::from(start) * f64::from(source) / f64::from(Crop::SCALE);
    let hi = f64::from(Crop::SCALE - end) * f64::from(source) / f64::from(Crop::SCALE);
    let step = (hi - lo) / f64::from(pixels);
    let first = lo.floor().min(f64::from(source - 1));
    let last = (hi.ceil() - 1.).max(first);
    (0..pixels).map(move |index| {
        let at = (lo + (f64::from(index) + 0.5) * step - 0.5).clamp(first, last);
        (at.floor() as usize, at.ceil() as usize, at.fract())
    })
}

pub(super) fn draw(
    canvas: &mut Pixmap,
    picture: &Picture,
    index: u32,
    fonts: &Fonts,
) -> Result<Option<ImageNotice>> {
    let data = &picture.data;
    let crop = picture.crop;
    if ImageFormat::detect(data.bytes())? == ImageFormat::Svg {
        if index != 0 {
            return Err(ImageError::InvalidPage.into());
        }
        svg::paint(canvas, picture, fonts)?;
        return Ok(None);
    }
    if index != 0 {
        crate::check_picture(data)?;
    }
    let image = decode_image_with_fonts(data.bytes(), index, fonts)?;
    let notice = image.notice();
    let mut page = image.page;
    if index == 0 && (page.width, page.height) != (data.width_px(), data.height_px()) {
        return Err(ImageError::DimensionMismatch.into());
    }
    let width = canvas.width() as usize;
    let cols = sample(crop.left(), crop.right(), page.width, canvas.width());
    let rows = sample(crop.top(), crop.bottom(), page.height, canvas.height());
    let stride = page.width as usize;
    let src = page.rgba.as_chunks_mut::<4>().0;
    for [r, g, b, a] in src.iter_mut() {
        *r = multiply(*r, *a);
        *g = multiply(*g, *a);
        *b = multiply(*b, *a);
    }
    let out = canvas.data_mut().as_chunks_mut::<4>().0;
    for (row, (top, bottom, dy)) in out.chunks_exact_mut(width).zip(rows) {
        for (dst, (left, right, dx)) in row.iter_mut().zip(cols.clone()) {
            let mut sample = src[top * stride + left];
            if left != right || top != bottom {
                for (i, channel) in sample.iter_mut().enumerate() {
                    let line = |y: usize| {
                        f64::from(src[y * stride + left][i]) * (1. - dx)
                            + f64::from(src[y * stride + right][i]) * dx
                    };
                    *channel = (line(top) * (1. - dy) + line(bottom) * dy).round() as u8;
                }
            }
            let remaining = 255 - sample[3];
            for (out, fg) in dst.iter_mut().zip(sample) {
                *out = fg + multiply(*out, remaining);
            }
        }
    }
    Ok(notice)
}
