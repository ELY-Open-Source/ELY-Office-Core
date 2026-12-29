use std::io::Cursor;

use ::image::ImageDecoder;
use ::image::codecs::bmp::BmpDecoder;

use super::{
    ImageError, ImagePage, canvas, codec_error, color, field, packed_index, pixel_bytes, pixels,
};

pub(super) fn decode(data: &[u8]) -> Result<ImagePage, ImageError> {
    if !data.starts_with(b"BM") {
        return Err(ImageError::InvalidData);
    }
    let file_size = u32::from_le_bytes(field(data, 2)?) as usize;
    let data = bounded(data, file_size)?;
    let offset = u32::from_le_bytes(field(data, 10)?) as usize;
    let dib = u32::from_le_bytes(field(data, 14)?) as usize;
    let core = dib == 12;
    let (compression, colors, size, top_down) = if core {
        (0, 0, 0, false)
    } else {
        let height = i32::from_le_bytes(field(data, 22)?);
        if height == i32::MIN {
            return Err(ImageError::InvalidData);
        }
        (
            u32::from_le_bytes(field(data, 30)?),
            u32::from_le_bytes(field(data, 46)?) as usize,
            u32::from_le_bytes(field(data, 34)?) as usize,
            height < 0,
        )
    };
    let decoder = BmpDecoder::new(Cursor::new(data)).map_err(codec_error)?;
    let (width, height) = decoder.dimensions();
    pixel_bytes(width, height)?;
    let bits = usize::from(u16::from_le_bytes(field(data, if core { 24 } else { 28 })?));
    let count = if colors == 0 && bits <= 8 {
        1 << bits
    } else {
        colors
    };
    let masks = if compression == 3 && dib == 40 { 12 } else { 0 };
    let header = 14 + dib + masks;
    let available = offset.checked_sub(header).ok_or(ImageError::InvalidData)?;
    if count > available / if core { 3 } else { 4 } {
        return Err(ImageError::InvalidData);
    }
    let rows = bounded(data.get(offset..).ok_or(ImageError::InvalidData)?, size)?;
    let stride = (width as usize * bits).div_ceil(32) * 4;
    if matches!(compression, 0 | 3) && rows.len() / stride < height as usize {
        return Err(ImageError::InvalidData);
    }
    let Some(palette) = decoder.get_palette() else {
        return pixels(decoder);
    };
    // The codec pads the palette to 256 entries. Only the declared entries are addressable.
    let palette = palette.get(..count).ok_or(ImageError::InvalidData)?;
    let mut page = canvas(width, height)?;
    if compression == 0 {
        for (y, line) in page.rgba.chunks_exact_mut(width as usize * 4).enumerate() {
            let source = if top_down { y } else { height as usize - 1 - y };
            let row = &rows[source * stride..(source + 1) * stride];
            for (x, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = color(palette, packed_index(row, x, bits), 255)?;
            }
        }
    } else {
        rle(&mut page, palette, bits, rows)?;
    }
    Ok(page)
}

fn bounded(bytes: &[u8], len: usize) -> Result<&[u8], ImageError> {
    if len == 0 {
        Ok(bytes)
    } else {
        bytes.get(..len).ok_or(ImageError::InvalidData)
    }
}

fn rle(
    page: &mut ImagePage,
    palette: &[[u8; 3]],
    bits: usize,
    mut data: &[u8],
) -> Result<(), ImageError> {
    let (width, height) = (page.width as usize, page.height as usize);
    let pixels = page.rgba.as_chunks_mut::<4>().0;
    pixels.fill(color(palette, 0, 255)?);
    let (mut x, mut y) = (0, 0);
    loop {
        let [run, value] = field(data, 0)?;
        data = &data[2..];
        match (run, value) {
            (0, 1) => return Ok(()),
            _ if y >= height => return Err(ImageError::InvalidData),
            (0, 0) => {
                x = 0;
                y += 1;
            }
            (0, 2) => {
                let [dx, dy] = field(data, 0)?;
                data = &data[2..];
                x += usize::from(dx);
                y += usize::from(dy);
                if x > width || y >= height {
                    return Err(ImageError::InvalidData);
                }
            }
            _ => {
                let length = usize::from(if run == 0 { value } else { run });
                if length > width - x {
                    return Err(ImageError::InvalidData);
                }
                let start = (height - y - 1) * width + x;
                let target = &mut pixels[start..start + length];
                if run == 0 {
                    let padded = (length * bits).div_ceil(16) * 2;
                    let (literal, rest) = data
                        .split_at_checked(padded)
                        .ok_or(ImageError::InvalidData)?;
                    data = rest;
                    for (i, pixel) in target.iter_mut().enumerate() {
                        *pixel = color(palette, packed_index(literal, i, bits), 255)?;
                    }
                } else {
                    for (i, pixel) in target.iter_mut().enumerate() {
                        let index = packed_index(&[value], i % (8 / bits), bits);
                        *pixel = color(palette, index, 255)?;
                    }
                }
                x += length;
            }
        }
    }
}
