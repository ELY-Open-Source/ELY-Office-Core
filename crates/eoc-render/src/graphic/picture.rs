use super::{RenderError, Result, multiply};
use crate::{
    Alpha, Image, ImageError, ImageFormat, ImageFrame, ImageNotice, Join, Mark,
    decode_image_with_fonts, image::svg, simd::Kernels,
};
use eoc_model::memory::{Category, reserve};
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

/// Wider or higher textures are missing on some graphics cards.
const MAX_SIDE: u32 = 8192;

/// The pixels of a picture for `picture_layer`, or `None` when only the CPU can scale it.
pub fn picture_layer(picture: &Picture, fonts: &Fonts) -> Result<Option<Image>> {
    let data = &picture.data;
    if is_vector(picture)? || data.width_px().max(data.height_px()) > MAX_SIDE {
        return Ok(None);
    }
    let page = decode_image_with_fonts(data.bytes(), 0, fonts)?.page;
    if (page.width, page.height) != (data.width_px(), data.height_px()) {
        return Err(ImageError::DimensionMismatch.into());
    }
    Image::owned([page.width, page.height], Alpha::Straight, page.rgba).map(Some)
}

/// A picture without its frame, sampled for a box of this many pixels.
pub fn paint_picture(picture: &Picture, size: [u32; 2], fonts: &Fonts) -> Result<Image> {
    let [width, height] = size;
    let _room = reserve(Category::Scratch, u64::from(width) * u64::from(height) * 4)?;
    let mut canvas = Pixmap::new(width, height).ok_or(RenderError::ResourceLimit)?;
    draw(&mut canvas, picture, 0, fonts)?;
    Image::owned(size, Alpha::Premultiplied, canvas.take())
}

/// Whether the format is drawn for each size instead of sampled.
pub fn is_vector(picture: &Picture) -> Result<bool> {
    Ok(ImageFormat::detect(picture.data.bytes())? == ImageFormat::Svg)
}

impl Mark {
    /// Fills a box of `size` pixels at the origin with the cropped part of a decoded picture.
    pub fn picture(image: std::sync::Arc<Image>, crop: Crop, size: [u32; 2]) -> Self {
        let whole = f64::from(Crop::SCALE);
        let [columns, rows] = image.size();
        let axes = [
            (crop.left(), crop.right(), columns),
            (crop.top(), crop.bottom(), rows),
        ]
        .map(|(start, end, source)| {
            let (low, high, source) = (
                f64::from(start),
                f64::from(Crop::SCALE - end),
                f64::from(source),
            );
            let first = (low * source / whole).floor().min(source - 1.);
            let last = ((high * source / whole).ceil() - 1.).max(first);
            ([low / whole, (high - low) / whole], [first, last])
        });
        let [([left, width], [x0, x1]), ([top, height], [y0, y1])] = axes;
        let [right, bottom] = size.map(f64::from);
        Self::Layer {
            picture: crate::Picture::Image(image),
            frame: ImageFrame {
                crop: [left, top, width, height],
                ..[0., 0., right, bottom].into()
            },
            window: Some([x0, y0, x1, y1]),
            opacity: 1.,
            join: Join::Over,
        }
    }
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
