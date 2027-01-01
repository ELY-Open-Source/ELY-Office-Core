use std::io::Cursor;
use std::num::NonZeroU64;

use png::{ColorType, Transformations};

use super::{
    ImageError, ImagePage, MAX_PIXEL_BYTES, canvas, color, field, packed_index, pixel_bytes,
};

struct Frame {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

impl Frame {
    fn expand(
        &self,
        page: &mut ImagePage,
        stride: usize,
        pixel: impl Fn(&[u8], usize) -> Result<[u8; 4], ImageError>,
    ) -> Result<(), ImageError> {
        let row_bytes = page.width as usize * 4;
        if self.width == 0
            || self.height == 0
            || self.left + self.width > page.width as usize
            || self.top + self.height > page.height as usize
            || stride > row_bytes
        {
            return Err(ImageError::InvalidData);
        }
        // The packed first frame shares the canvas allocation. Expand from the far end.
        for y in (0..self.height).rev() {
            let source = y * stride;
            let row = (self.top + y) * row_bytes;
            let start = row + self.left * 4;
            for x in (0..self.width).rev() {
                let rgba = pixel(&page.rgba[source..source + stride], x)?;
                let dest = start + x * 4;
                page.rgba[dest..dest + 4].copy_from_slice(&rgba);
            }
            page.rgba[row..start].fill(0);
            page.rgba[start + self.width * 4..row + row_bytes].fill(0);
        }
        page.rgba[..self.top * row_bytes].fill(0);
        Ok(())
    }
}

pub(super) fn gif(data: &[u8]) -> Result<ImagePage, ImageError> {
    let mut options = gif::DecodeOptions::new();
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    let limit = NonZeroU64::new(MAX_PIXEL_BYTES as u64).ok_or(ImageError::ResourceLimit)?;
    options.set_memory_limit(gif::MemoryLimit::Bytes(limit));
    let mut reader = options.read_info(data).map_err(gif_error)?;
    let (width, height) = (u32::from(reader.width()), u32::from(reader.height()));
    pixel_bytes(width, height)?;
    let info = reader
        .next_frame_info()
        .map_err(gif_error)?
        .ok_or(ImageError::InvalidData)?;
    let frame = Frame {
        left: usize::from(info.left),
        top: usize::from(info.top),
        width: usize::from(info.width),
        height: usize::from(info.height),
    };
    if frame.width == 0 || frame.height == 0 {
        return Err(ImageError::InvalidData);
    }
    let transparent = info.transparent;
    let mut page = canvas(width, height)?;
    reader.read_into_buffer(&mut page.rgba).map_err(gif_error)?;
    if reader.fill_buffer(&mut [0]).map_err(gif_error)? {
        return Err(ImageError::InvalidData);
    }
    let palette = reader.palette().map_err(gif_error)?.as_chunks::<3>().0;
    if transparent.is_some_and(|index| usize::from(index) >= palette.len()) {
        return Err(ImageError::InvalidData);
    }
    frame.expand(&mut page, frame.width, |row, x| {
        let alpha = if Some(row[x]) == transparent { 0 } else { 255 };
        color(palette, usize::from(row[x]), alpha)
    })?;
    Ok(page)
}

fn gif_error(error: gif::DecodingError) -> ImageError {
    match error {
        gif::DecodingError::MemoryLimit | gif::DecodingError::OutOfMemory => {
            ImageError::ResourceLimit
        }
        _ => ImageError::InvalidData,
    }
}

type PngReader<'a> = png::Reader<Cursor<&'a [u8]>>;

fn png_reader(data: &[u8]) -> Result<(PngReader<'_>, u32, u32), ImageError> {
    let limits = png::Limits {
        bytes: MAX_PIXEL_BYTES,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(data), limits);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.ignore_checksums(false);
    let header = decoder.read_header_info().map_err(png_error)?;
    let (width, height) = header.size();
    pixel_bytes(width, height)?;
    if header.color_type != ColorType::Indexed {
        decoder.set_transformations(Transformations::ALPHA | Transformations::STRIP_16);
    }
    let reader = decoder.read_info().map_err(png_error)?;
    Ok((reader, width, height))
}

/// Reads everything before the pixels and follows the chunks to the end of the file.
pub(super) fn png_size(data: &[u8]) -> Result<(u32, u32), ImageError> {
    let (_, width, height) = png_reader(data)?;
    let mut chunks = data.get(8..).ok_or(ImageError::InvalidData)?;
    loop {
        let size = u32::from_be_bytes(field(chunks, 0)?) as usize;
        let tag: [u8; 4] = field(chunks, 4)?;
        let end = size.checked_add(12).ok_or(ImageError::InvalidData)?;
        chunks = chunks.get(end..).ok_or(ImageError::InvalidData)?;
        if &tag == b"IEND" {
            return Ok((width, height));
        }
    }
}

pub(super) fn png(data: &[u8]) -> Result<ImagePage, ImageError> {
    let (mut reader, width, height) = png_reader(data)?;
    // A separate APNG poster precedes the first animation frame.
    if reader.info().animation_control.is_some() && reader.info().frame_control.is_none() {
        reader.next_frame_info().map_err(png_error)?;
    }
    let mut page = canvas(width, height)?;
    let output = reader.next_frame(&mut page.rgba).map_err(png_error)?;
    let info = reader.info();
    let stride = if info.interlaced {
        reader
            .output_line_size(width)
            .ok_or(ImageError::ResourceLimit)?
    } else {
        output.line_size
    };
    let frame = Frame {
        left: info.frame_control.map_or(0, |f| f.x_offset as usize),
        top: info.frame_control.map_or(0, |f| f.y_offset as usize),
        width: output.width as usize,
        height: output.height as usize,
    };
    match output.color_type {
        ColorType::Indexed => {
            let bits = output.bit_depth as usize;
            let (palette, extra) = info
                .palette
                .as_deref()
                .ok_or(ImageError::InvalidData)?
                .as_chunks::<3>();
            let alpha = info.trns.as_deref().unwrap_or_default();
            if !extra.is_empty()
                || palette.is_empty()
                || palette.len() > 1 << bits
                || alpha.len() > palette.len()
            {
                return Err(ImageError::InvalidData);
            }
            frame.expand(&mut page, stride, |row, x| {
                let index = packed_index(row, x, bits);
                color(palette, index, alpha.get(index).copied().unwrap_or(255))
            })?;
        }
        ColorType::GrayscaleAlpha => frame.expand(&mut page, stride, |row, x| {
            let gray = row[x * 2];
            Ok([gray, gray, gray, row[x * 2 + 1]])
        })?,
        ColorType::Rgba if (width, height) == (output.width, output.height) => {}
        ColorType::Rgba => {
            frame.expand(&mut page, stride, |row, x| Ok(row.as_chunks::<4>().0[x]))?
        }
        _ => return Err(ImageError::Unsupported),
    }
    reader.finish().map_err(png_error)?;
    Ok(page)
}

fn png_error(error: png::DecodingError) -> ImageError {
    match error {
        png::DecodingError::LimitsExceeded => ImageError::ResourceLimit,
        _ => ImageError::InvalidData,
    }
}
