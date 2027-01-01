mod bmp;
mod frames;

#[cfg(test)]
mod tests;

use std::io::Cursor;

use ::image::codecs::{jpeg::JpegDecoder, webp::WebPDecoder};
use ::image::metadata::Orientation;
use ::image::{ColorType, DynamicImage, ImageDecoder, Limits, RgbaImage};

use eoc_model::memory::{Category, pledge, reserve, scratch};

use super::{ImageError, ImageFormat, ImagePage, MAX_PIXEL_BYTES, claim_pixels, pixel_bytes};

pub(super) fn decode(data: &[u8], format: ImageFormat) -> Result<ImagePage, ImageError> {
    if data.len() > MAX_PIXEL_BYTES {
        return Err(ImageError::ResourceLimit);
    }
    match format {
        ImageFormat::Png => frames::png(data),
        ImageFormat::Gif => frames::gif(data),
        ImageFormat::Bmp => bmp::decode(data),
        ImageFormat::Jpeg => pixels(jpeg(data)?),
        ImageFormat::WebP => webp(data),
        _ => Err(ImageError::Unsupported),
    }
}

/// The size of a PNG or JPEG as `decode` would return it, without decoding its pixels.
pub(super) fn dimensions(data: &[u8], format: ImageFormat) -> Result<(u32, u32), ImageError> {
    if data.len() > MAX_PIXEL_BYTES {
        return Err(ImageError::ResourceLimit);
    }
    match format {
        ImageFormat::Png => frames::png_size(data),
        ImageFormat::Jpeg => {
            let mut decoder = jpeg(data)?;
            let (width, height) = decoder.dimensions();
            pixel_bytes(width, height)?;
            Ok(match decoder.orientation().map_err(codec_error)? {
                Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH => (height, width),
                _ => (width, height),
            })
        }
        _ => Err(ImageError::Unsupported),
    }
}

fn jpeg(data: &[u8]) -> Result<JpegDecoder<Cursor<&[u8]>>, ImageError> {
    if !data.windows(2).rev().any(|bytes| bytes == [0xff, 0xd9]) {
        return Err(ImageError::InvalidData);
    }
    JpegDecoder::new(Cursor::new(data)).map_err(codec_error)
}

fn webp(data: &[u8]) -> Result<ImagePage, ImageError> {
    let size = u32::from_le_bytes(field(data, 4)?) as usize;
    let end = size.checked_add(8).ok_or(ImageError::InvalidData)?;
    let riff = data.get(..end).ok_or(ImageError::InvalidData)?;
    let mut chunks = riff.get(12..).ok_or(ImageError::InvalidData)?;
    while !chunks.is_empty() {
        let (tag, content) = webp_chunk(&mut chunks)?;
        if &tag == b"ANMF" {
            let mut frame = content.get(16..).ok_or(ImageError::InvalidData)?;
            while !frame.is_empty() {
                let (tag, _) = webp_chunk(&mut frame)?;
                if !matches!(&tag, b"ALPH" | b"VP8 " | b"VP8L") {
                    return Err(ImageError::InvalidData);
                }
            }
        }
    }
    pixels(WebPDecoder::new(Cursor::new(riff)).map_err(codec_error)?)
}

fn webp_chunk<'a>(data: &mut &'a [u8]) -> Result<([u8; 4], &'a [u8]), ImageError> {
    let tag = field(data, 0)?;
    let size = u32::from_le_bytes(field(data, 4)?) as usize;
    let end = size.checked_add(8).ok_or(ImageError::InvalidData)?;
    let content = data.get(8..end).ok_or(ImageError::InvalidData)?;
    *data = data.get(end + size % 2..).ok_or(ImageError::InvalidData)?;
    Ok((tag, content))
}

fn pixels(mut decoder: impl ImageDecoder) -> Result<ImagePage, ImageError> {
    let (width, height) = decoder.dimensions();
    pixel_bytes(width, height)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_PIXEL_BYTES as u64);
    limits.reserve(decoder.total_bytes()).map_err(codec_error)?;
    decoder.set_limits(limits).map_err(codec_error)?;
    let orientation = decoder.orientation().map_err(codec_error)?;
    let len = pixel_bytes(width, height)?;
    let rgba = match decoder.color_type() {
        ColorType::Rgba8 => {
            let mut page = canvas(width, height)?;
            decoder.read_image(&mut page.rgba).map_err(codec_error)?;
            page.rgba
        }
        ColorType::Rgb8 => {
            let mut page = canvas(width, height)?;
            let packed = len / 4 * 3;
            decoder
                .read_image(&mut page.rgba[..packed])
                .map_err(codec_error)?;
            // The packed pixels share the canvas allocation. Expand from the far end.
            for index in (0..len / 4).rev() {
                let [r, g, b] = field(&page.rgba, index * 3)?;
                page.rgba[index * 4..index * 4 + 4].copy_from_slice(&[r, g, b, 255]);
            }
            page.rgba
        }
        _ => {
            let _native = reserve(Category::Scratch, decoder.total_bytes())?;
            claim_pixels(width, height)?;
            let image = DynamicImage::from_decoder(decoder).map_err(codec_error)?;
            image.into_rgba8().into_raw()
        }
    };
    if orientation == Orientation::NoTransforms {
        return Ok(ImagePage {
            width,
            height,
            rgba,
        });
    }
    // Quarter turns write into a second buffer.
    let _turned = reserve(Category::Scratch, len as u64)?;
    let upright = RgbaImage::from_raw(width, height, rgba).ok_or(ImageError::InvalidData)?;
    let mut image = DynamicImage::ImageRgba8(upright);
    image.apply_orientation(orientation);
    let rgba = image.into_rgba8();
    Ok(ImagePage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

fn codec_error(error: ::image::ImageError) -> ImageError {
    match error {
        ::image::ImageError::Limits(_) => ImageError::ResourceLimit,
        ::image::ImageError::Unsupported(_) => ImageError::Unsupported,
        _ => ImageError::InvalidData,
    }
}

fn field<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N], ImageError> {
    data.get(offset..)
        .and_then(|tail| tail.first_chunk())
        .copied()
        .ok_or(ImageError::InvalidData)
}

fn canvas(width: u32, height: u32) -> Result<ImagePage, ImageError> {
    let len = pixel_bytes(width, height)?;
    let (mut rgba, room) = scratch(Category::Decode, len)?;
    pledge(room);
    rgba.resize(len, 0);
    Ok(ImagePage {
        width,
        height,
        rgba,
    })
}

fn packed_index(row: &[u8], x: usize, bits: usize) -> usize {
    let bit = x * bits;
    let shift = 8 - bits - bit % 8;
    (usize::from(row[bit / 8]) >> shift) & ((1 << bits) - 1)
}

fn color(palette: &[[u8; 3]], index: usize, alpha: u8) -> Result<[u8; 4], ImageError> {
    let &[r, g, b] = palette.get(index).ok_or(ImageError::InvalidData)?;
    Ok([r, g, b, alpha])
}
