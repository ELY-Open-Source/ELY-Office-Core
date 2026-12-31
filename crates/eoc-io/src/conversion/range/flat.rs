use std::io::Write;

use eoc_model::{Crop, Picture};
use eoc_render::{ImageFormat, decode_picture, picture_data};
use flate2::{Compression, Crc, write::ZlibEncoder};

use crate::{Error, Result};

fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) -> Result<()> {
    let size = u32::try_from(data.len()).map_err(|_| Error::Limit)?;
    let mut crc = Crc::new();
    crc.update(tag);
    crc.update(data);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    Ok(())
}

fn span(size: u32, before: u32, after: u32) -> (usize, usize) {
    let at = |part: u32| {
        (u64::from(size) * u64::from(part) + u64::from(Crop::SCALE / 2)) / u64::from(Crop::SCALE)
    };
    let start = at(before).min(u64::from(size) - 1);
    let end = (u64::from(size) - at(after)).max(start + 1);
    (start as usize, end as usize)
}

/// Keeps the visible pixels of the first frame and no other byte of the original file.
pub(super) fn picture(source: &Picture) -> Result<Picture> {
    // An SVG needs the document fonts to draw its text.
    if ImageFormat::detect(source.data.bytes())? == ImageFormat::Svg {
        return Err(Error::Unrepresentable);
    }
    let page = decode_picture(&source.data)?.page;
    let (left, right) = span(page.width, source.crop.left(), source.crop.right());
    let (top, bottom) = span(page.height, source.crop.top(), source.crop.bottom());
    let stride = page.width as usize * 4;
    let mut pixels = ZlibEncoder::new(Vec::new(), Compression::default());
    let failed = |e: std::io::Error| Error::Io(e.kind());
    for row in page.rgba.chunks_exact(stride).take(bottom).skip(top) {
        pixels.write_all(&[0]).map_err(failed)?;
        for pixel in row[left * 4..right * 4].as_chunks::<4>().0 {
            let visible = if pixel[3] == 0 { &[0; 4] } else { pixel };
            pixels.write_all(visible).map_err(failed)?;
        }
    }
    let mut header = Vec::from(((right - left) as u32).to_be_bytes());
    header.extend_from_slice(&((bottom - top) as u32).to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header)?;
    chunk(&mut out, b"IDAT", &pixels.finish().map_err(failed)?)?;
    chunk(&mut out, b"IEND", &[])?;
    Ok(Picture {
        data: picture_data(out.into())?,
        crop: Crop::default(),
        alt_text: source.alt_text.clone(),
    })
}
