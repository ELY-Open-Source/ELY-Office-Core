use super::{Id, PdfError, Result, Writer, pt, real};
use eoc_doc::{OutputPage, PrintedImage};
use eoc_model::{Crop, EMU_PER_PT, Model, Object, Picture, Shape};
use eoc_render::{ImageError, ImagePage, decode_image_with_fonts};
use eoc_text::Fonts;
use std::ops::Range;

struct Axis {
    visible: Range<i64>,
    samples: Range<usize>,
    start: f64,
    size: f64,
}

// Clip before serializing pixels. Fractional first and last samples retain their original scale.
fn axis(
    origin: i64,
    size: i64,
    extent: i64,
    pixels: u32,
    first: u32,
    last: u32,
) -> Result<Option<Axis>> {
    let end = origin.checked_add(size).ok_or(PdfError::ResourceLimit)?;
    let visible = origin.max(0)..end.min(extent);
    if visible.is_empty() {
        return Ok(None);
    }
    let span = i128::from(pixels) * i128::from(Crop::SCALE - first - last);
    let full = i128::from(Crop::SCALE) * i128::from(size);
    let at = |edge: i64| {
        i128::from(pixels) * i128::from(first) * i128::from(size)
            + (i128::from(edge) - i128::from(origin)) * span
    };
    let low = at(visible.start);
    let high = at(visible.end);
    let samples = (low / full) as usize..((high + full - 1) / full) as usize;
    let start = visible.start as f64 - (low % full) as f64 / span as f64;
    let size = samples.len() as f64 * full as f64 / span as f64;
    Ok(Some(Axis {
        visible,
        samples,
        start,
        size,
    }))
}

fn pixels(out: &mut Writer<'_>, page: ImagePage, x: &Axis, y: &Axis) -> Result<Id> {
    let width = x.samples.len();
    let height = y.samples.len();
    let len = width.checked_mul(height).ok_or(PdfError::ResourceLimit)?;
    let mut rgb = Vec::new();
    let mut alpha = Vec::new();
    rgb.try_reserve_exact(len.checked_mul(3).ok_or(PdfError::ResourceLimit)?)
        .map_err(|_| PdfError::ResourceLimit)?;
    alpha
        .try_reserve_exact(len)
        .map_err(|_| PdfError::ResourceLimit)?;
    let source = page.rgba.as_chunks::<4>().0;
    let mut opaque = true;
    for row in y.samples.clone() {
        if row.is_multiple_of(128) {
            out.check()?;
        }
        let first = row * page.width as usize + x.samples.start;
        for (index, &[r, g, b, a]) in source[first..first + width].iter().enumerate() {
            if index != 0 && index.is_multiple_of(65536) {
                out.check()?;
            }
            rgb.extend_from_slice(&if a == 0 { [0; 3] } else { [r, g, b] });
            alpha.push(a);
            opaque &= a == 255;
        }
    }
    drop(page);
    let base = format!(
        " /Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 /Interpolate true"
    );
    let mask = if opaque {
        String::new()
    } else {
        let id = out.stream(&format!("{base} /ColorSpace /DeviceGray"), &alpha)?;
        format!(" /SMask {id} 0 R")
    };
    out.stream(&format!("{base} /ColorSpace /DeviceRGB{mask}"), &rgb)
}

pub(super) struct Placed<'a> {
    pub(super) id: Id,
    pub(super) alt: &'a str,
    pub(super) commands: String,
}

pub(super) fn place<'a>(
    out: &mut Writer<'_>,
    model: &'a Model,
    fonts: &Fonts,
    page: &OutputPage,
    image: &PrintedImage,
) -> Result<Option<Placed<'a>>> {
    out.check()?;
    let object = image.object;
    let Object::Drawing(drawing) = model.object(object)? else {
        return Err(PdfError::Unsupported(object));
    };
    let Shape::Picture(Picture {
        data,
        crop,
        alt_text,
    }) = &drawing.shape
    else {
        return Err(PdfError::Unsupported(object));
    };
    if image.width <= 0 || image.height <= 0 {
        return Err(PdfError::InvalidPage(page.physical));
    }
    let Some(x) = axis(
        image.x,
        image.width,
        page.width,
        data.width_px(),
        crop.left(),
        crop.right(),
    )?
    else {
        return Ok(None);
    };
    let Some(y) = axis(
        image.y,
        image.height,
        page.height,
        data.height_px(),
        crop.top(),
        crop.bottom(),
    )?
    else {
        return Ok(None);
    };
    let decoded = decode_image_with_fonts(data.bytes(), 0, fonts)
        .map_err(|source| PdfError::Image { object, source })?;
    if (decoded.page.width, decoded.page.height) != (data.width_px(), data.height_px()) {
        return Err(PdfError::Image {
            object,
            source: ImageError::DimensionMismatch,
        });
    }
    out.check()?;
    let id = pixels(out, decoded.page, &x, &y)?;
    let points = |emu: f64| real(emu / EMU_PER_PT as f64);
    let commands = format!(
        "q\n{} {} {} {} re W n\n{} 0 0 {} {} {} cm\n/Im{id} Do\nQ\n",
        pt(x.visible.start),
        pt(page.height - y.visible.end),
        pt(x.visible.end - x.visible.start),
        pt(y.visible.end - y.visible.start),
        points(x.size),
        points(y.size),
        points(x.start),
        points(page.height as f64 - y.start - y.size)
    );
    Ok(Some(Placed {
        id,
        alt: alt_text,
        commands,
    }))
}
