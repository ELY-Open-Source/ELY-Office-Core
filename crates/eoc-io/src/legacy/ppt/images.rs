//! MS-ODRAW §§2.2.20–2.2.32. A picture reference is a one-based BLIP store index.
use std::sync::Arc;

use eoc_model::PictureData;
use eoc_render::{ImageError, ImageFormat, picture_data};
use flate2::{Decompress, FlushDecompress, Status};

use super::records::{Record, u16_at, u32_at};
use super::{ConversionEffect, ConversionSubject, Error, PICTURES, Result, Work, unique};
use Error::InvalidPackage as Invalid;

pub(super) struct Images<'a> {
    entries: Vec<Entry<'a>>,
    extra: bool,
}

struct Entry<'a> {
    record: Record<'a>,
    content: Option<Record<'a>>,
    loaded: Option<Option<PictureData>>,
}

impl<'a> Images<'a> {
    pub fn parse(group: Option<Record<'a>>, pictures: &'a [u8], work: &mut Work) -> Result<Self> {
        let mut store = None;
        if let Some(group) = group {
            group.header(15, 0)?;
            let mut children = group.children();
            let dgg = children.next().ok_or(Invalid)??;
            if dgg.kind != 0xf000 || children.next().is_some() {
                return Err(Invalid);
            }
            dgg.header(15, 0)?;
            for child in dgg.children() {
                work.count()?;
                let child = child?;
                match child.kind {
                    0xf001 => unique(&mut store, child)?,
                    0xf006 => {}
                    _ => work.discard(child)?,
                }
            }
        }
        let mut entries = Vec::new();
        let mut ranges = Vec::new();
        if let Some(store) = store {
            if store.version != 15 {
                return Err(Invalid);
            }
            for child in store.children() {
                work.count()?;
                let record = child?;
                if entries.len() == usize::from(store.instance) {
                    return Err(Invalid);
                }
                let content = if record.kind == 0xf007 {
                    blip(record, pictures, &mut ranges)?
                } else if (0xf018..=0xf117).contains(&record.kind) {
                    Some(record)
                } else {
                    return Err(Invalid);
                };
                entries.push(Entry {
                    record,
                    content,
                    loaded: None,
                });
            }
            if entries.len() != usize::from(store.instance) {
                return Err(Invalid);
            }
        }
        ranges.sort_unstable();
        ranges.dedup();
        let mut end = 0;
        let mut extra = false;
        for (start, next) in ranges {
            if start < end {
                return Err(Invalid);
            }
            extra |= start != end;
            end = next;
        }
        Ok(Self {
            entries,
            extra: extra || end != pictures.len(),
        })
    }

    pub fn get(&mut self, index: u32, work: &mut Work) -> Result<Option<PictureData>> {
        let slot = index.checked_sub(1).ok_or(Invalid)? as usize;
        let entry = self.entries.get_mut(slot).ok_or(Invalid)?;
        if let Some(value) = &entry.loaded {
            return Ok(value.clone());
        }
        let content = entry.content.ok_or(Invalid)?;
        let value = decode(content, work)?;
        if content.kind == 0xf01f && value.is_some() {
            work.mark(entry.record, ConversionEffect::Rewrite)?;
        }
        entry.loaded = Some(value.clone());
        Ok(value)
    }

    pub fn finish(&self, work: &mut Work) -> Result<()> {
        if self.extra {
            work.note(
                ConversionSubject::Part(PICTURES.into()),
                ConversionEffect::Discard,
            )?;
        }
        for entry in &self.entries {
            if !matches!(entry.loaded, Some(Some(_))) {
                work.discard(entry.record)?;
            }
        }
        Ok(())
    }
}

fn blip<'a>(
    record: Record<'a>,
    pictures: &'a [u8],
    ranges: &mut Vec<(usize, usize)>,
) -> Result<Option<Record<'a>>> {
    let b = record.body;
    if record.version != 2
        || b.len() < 36
        || (record.instance != u16::from(b[0]) && record.instance != u16::from(b[1]))
    {
        return Err(Invalid);
    }
    let size = u32_at(b, 20)? as usize;
    let path_bytes = usize::from(b[33]);
    let start = 36 + path_bytes;
    if !path_bytes.is_multiple_of(2)
        || start > b.len()
        || (path_bytes > 0 && b[start - 2..start] != [0, 0])
    {
        return Err(Invalid);
    }
    if u32_at(b, 24)? == 0 {
        return Ok(None);
    }
    let image = if start == b.len() {
        let offset = u32_at(b, 28)? as usize;
        let image = Record::at(pictures, offset)?;
        ranges.push((offset, image.end()));
        image
    } else {
        let image = Record::at(b, start)?;
        if image.end() != b.len() {
            return Err(Invalid);
        }
        image
    };
    if size != 8 + image.body.len() || image.kind != 0xf018 + record.instance {
        return Err(Invalid);
    }
    Ok(Some(image))
}

pub(super) fn embedded(bytes: &[u8], work: &mut Work) -> Result<Option<PictureData>> {
    let record = Record::at(bytes, 0)?;
    if record.end() != bytes.len() {
        return Err(Invalid);
    }
    decode(record, work)
}

fn decode(record: Record<'_>, work: &mut Work) -> Result<Option<PictureData>> {
    let (format, base) = match record.kind {
        0xf01a => (ImageFormat::Emf, 0x3d4),
        0xf01b => (ImageFormat::Wmf, 0x216),
        0xf01d | 0xf02a => (
            ImageFormat::Jpeg,
            if record.instance >= 0x6e2 {
                0x6e2
            } else {
                0x46a
            },
        ),
        0xf01e => (ImageFormat::Png, 0x6e0),
        0xf01f => (ImageFormat::Bmp, 0x7a8),
        0xf029 => (ImageFormat::Tiff, 0x6e4),
        _ => return Ok(None),
    };
    if record.version != 0 || record.instance & !1 != base {
        return Err(Invalid);
    }
    let prefix = if record.instance == base { 16 } else { 32 };
    let payload = record.body.get(prefix..).ok_or(Invalid)?;
    let bytes: Arc<[u8]> = match format {
        ImageFormat::Emf | ImageFormat::Wmf => metafile(payload, work)?,
        ImageFormat::Bmp => {
            let Some(dib) = bitmap(payload.get(1..).ok_or(Invalid)?, work)? else {
                return Ok(None);
            };
            dib
        }
        _ => {
            let data = payload.get(1..).ok_or(Invalid)?;
            work.charge(data.len())?;
            Arc::from(data)
        }
    };
    if ImageFormat::detect(&bytes) != Ok(format) {
        return Err(Invalid);
    }
    match picture_data(bytes) {
        Ok(image) => Ok(Some(image)),
        Err(ImageError::Unsupported) => Ok(None),
        Err(ImageError::ResourceLimit) => Err(Error::Limit),
        Err(err) => Err(Error::Image(err)),
    }
}

fn metafile(bytes: &[u8], work: &mut Work) -> Result<Arc<[u8]>> {
    let data = bytes.get(34..).ok_or(Invalid)?;
    let size = u32_at(bytes, 0)? as usize;
    if size == 0 || u32_at(bytes, 28)? as usize != data.len() || bytes[33] != 0xfe {
        return Err(Invalid);
    }
    work.charge(size)?;
    match bytes[32] {
        0xfe if size == data.len() => Ok(Arc::from(data)),
        0 => {
            let mut result = Vec::new();
            result
                .try_reserve_exact(size + 1)
                .map_err(|_| Error::Limit)?;
            result.resize(size + 1, 0);
            let mut decoder = Decompress::new(true);
            let status = decoder
                .decompress(data, &mut result, FlushDecompress::Finish)
                .map_err(|_| Invalid)?;
            if status != Status::StreamEnd
                || decoder.total_in() != data.len() as u64
                || decoder.total_out() != size as u64
            {
                return Err(Invalid);
            }
            result.truncate(size);
            Ok(result.into())
        }
        _ => Err(Invalid),
    }
}

// A packed DIB has no BITMAPFILEHEADER. Keep the original header, palette, masks and pixels.
fn bitmap(data: &[u8], work: &mut Work) -> Result<Option<Arc<[u8]>>> {
    let header = u32_at(data, 0)?;
    let (depth, colors, color_bytes, masks) = match header {
        12 => (u16_at(data, 10)?, 0, 3, 0),
        40 | 52 | 56 | 108 | 124 => {
            let compression = u32_at(data, 16)?;
            let masks = match (header, compression) {
                (40, 3) => 12,
                (40, 6) => 16,
                _ => 0,
            };
            (u16_at(data, 14)?, u32_at(data, 32)?, 4, masks)
        }
        _ => return Ok(None),
    };
    let colors = if colors == 0 && depth <= 8 {
        1 << depth
    } else {
        colors
    };
    let offset = (14 + header + masks)
        .checked_add(colors.checked_mul(color_bytes).ok_or(Invalid)?)
        .ok_or(Invalid)?;
    let size = u32::try_from(14 + data.len()).map_err(|_| Error::Limit)?;
    if offset >= size {
        return Err(Invalid);
    }
    work.charge(size as usize)?;
    let mut bmp = Vec::with_capacity(size as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&size.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&offset.to_le_bytes());
    bmp.extend_from_slice(data);
    Ok(Some(bmp.into()))
}
