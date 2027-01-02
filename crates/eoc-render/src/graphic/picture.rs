use super::scaling::{self, Edge, Medium, Source};
use super::{Result, multiply};
use crate::{
    ImageError, ImageFormat, ImageNotice, decode_image_with_fonts, image::svg, simd::Kernels,
};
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

/// What a crop leaves of `pixels`.
fn shown(start: u32, end: u32, pixels: u32) -> std::ops::Range<f64> {
    let at = |place: u32| f64::from(place) * f64::from(pixels) / f64::from(Crop::SCALE);
    at(start)..at(Crop::SCALE - end)
}

/// Rounds halves up, for values that are never negative.
fn round(value: f64) -> u8 {
    let whole = value as u8;
    whole + u8::from(value - f64::from(whole) >= 0.5 && whole < 255)
}

pub(super) fn draw(
    canvas: &mut Pixmap,
    picture: &Picture,
    index: u32,
    fonts: &Fonts,
    medium: Medium,
) -> Result<Option<ImageNotice>> {
    let data = &picture.data;
    let crop = picture.crop;
    let format = ImageFormat::detect(data.bytes())?;
    if format == ImageFormat::Svg {
        if index != 0 {
            return Err(ImageError::InvalidPage.into());
        }
        svg::paint(canvas, picture, fonts)?;
        return Ok(None);
    }
    if index != 0 {
        crate::check_picture(data)?;
    }
    let mut image = decode_image_with_fonts(data.bytes(), index, fonts)?;
    let notice = image.notice();
    let page = &mut image.page;
    if index == 0 && (page.width, page.height) != (data.width_px(), data.height_px()) {
        return Err(ImageError::DimensionMismatch.into());
    }
    // Drawings are not scaled pixel by pixel in Office, and how print does it is not compared.
    let scaled = !matches!(format, ImageFormat::Emf | ImageFormat::Wmf);
    if scaled && medium != Medium::Paper {
        if format != ImageFormat::Jpeg {
            Kernels::active().premultiply(&mut page.rgba);
        }
        let parts = [
            shown(crop.left(), crop.right(), page.width),
            shown(crop.top(), crop.bottom(), page.height),
        ];
        let size = [canvas.width(), canvas.height()].map(|side| side as usize);
        let source = Source {
            size: [page.width, page.height].map(|side| side as usize),
            pixels: page.rgba.as_chunks_mut::<4>().0,
        };
        let edge = if medium.is_window() {
            Edge::Last
        } else {
            Edge::Mirror
        };
        let mut out = canvas.data_mut().as_chunks_mut::<4>().0.iter_mut();
        scaling::scale(source, parts, size, (medium, edge), |pixel| {
            if let Some(below) = out.next() {
                let rest = 255 - pixel[3];
                *below = std::array::from_fn(|i| pixel[i] + multiply(below[i], rest));
            }
        })?;
        image.recycle();
        return Ok(notice);
    }
    let width = canvas.width() as usize;
    let cols = sample(crop.left(), crop.right(), page.width, canvas.width());
    let rows = sample(crop.top(), crop.bottom(), page.height, canvas.height());
    let stride = page.width as usize;
    if format != ImageFormat::Jpeg {
        Kernels::active().premultiply(&mut page.rgba);
    }
    let src = page.rgba.as_chunks::<4>().0;
    let out = canvas.data_mut().as_chunks_mut::<4>().0;
    for (row, (top, bottom, dy)) in out.chunks_exact_mut(width).zip(rows) {
        let upper = &src[top * stride..(top + 1) * stride];
        let lower = &src[bottom * stride..(bottom + 1) * stride];
        for (dst, (left, right, dx)) in row.iter_mut().zip(cols.clone()) {
            let mut sample = upper[left];
            if left != right || top != bottom {
                let line = |row: &[[u8; 4]]| -> [f64; 4] {
                    let (a, b) = (row[left], row[right]);
                    std::array::from_fn(|i| f64::from(a[i]) * (1. - dx) + f64::from(b[i]) * dx)
                };
                let (above, below) = (line(upper), line(lower));
                sample = std::array::from_fn(|i| round(above[i] * (1. - dy) + below[i] * dy));
            }
            let remaining = 255 - sample[3];
            for (out, fg) in dst.iter_mut().zip(sample) {
                *out = fg + multiply(*out, remaining);
            }
        }
    }
    image.recycle();
    Ok(notice)
}

#[cfg(test)]
mod tests {
    use super::round;

    #[test]
    fn rounding_equals_the_library_around_every_half() {
        for step in 0..=510u32 {
            let half = f64::from(step) * 0.5;
            for value in [half, half.next_down().max(0.), half.next_up(), half + 0.2] {
                assert_eq!(round(value), value.round() as u8, "{value}");
            }
        }
    }
}
