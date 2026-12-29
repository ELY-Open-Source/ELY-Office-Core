use std::collections::HashSet;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use tiff::decoder::Decoder;
use tiff::tags::{PhotometricInterpretation, Tag, Type};

use super::{ImageError, pixel_bytes};
use ImageError::{InvalidData, ResourceLimit, Unsupported};

pub(super) struct Source<'a> {
    input: Cursor<&'a [u8]>,
    replacements: Vec<(usize, u8)>,
    reverse: bool,
}

impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = self.input.position() as usize;
        let len = self.input.read(buf)?;
        for &(at, byte) in &self.replacements {
            if (start..start + len).contains(&at) {
                buf[at - start] = byte;
            }
        }
        if self.reverse {
            for byte in &mut buf[..len] {
                *byte = byte.reverse_bits();
            }
        }
        Ok(len)
    }
}

impl Seek for Source<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.input.seek(pos)
    }
}

impl<'a> Source<'a> {
    // Some codecs read past the strip if the underlying reader is not bounded.
    pub(super) fn restrict(&mut self, data: &'a [u8], end: usize, reverse: bool) {
        self.input = Cursor::new(&data[..end]);
        self.reverse = reverse;
    }
}

struct Layout {
    little: bool,
    offset_size: usize,
}

impl Layout {
    fn header(data: &[u8]) -> Result<Self, ImageError> {
        let (little, offset_size) = match data.get(..4) {
            Some(b"II*\0") => (true, 4),
            Some(b"MM\0*") => (false, 4),
            Some(b"II+\0") if data.get(4..8) == Some(&[8, 0, 0, 0]) => (true, 8),
            Some(b"MM\0+") if data.get(4..8) == Some(&[0, 8, 0, 0]) => (false, 8),
            _ => return Err(InvalidData),
        };
        Ok(Self {
            little,
            offset_size,
        })
    }

    fn number(&self, field: &[u8]) -> u64 {
        let mut n = [0; 8];
        if self.little {
            n[..field.len()].copy_from_slice(field);
            u64::from_le_bytes(n)
        } else {
            n[8 - field.len()..].copy_from_slice(field);
            u64::from_be_bytes(n)
        }
    }

    fn scalar(&self, entry: &[u8]) -> Result<u32, ImageError> {
        let value = self.offset_size + 4;
        if self.number(&entry[4..value]) != 1 {
            return Err(InvalidData);
        }
        let size = match Type::from_u16(self.number(&entry[2..4]) as u16) {
            Some(Type::SHORT) => 2,
            Some(Type::LONG) => 4,
            Some(Type::LONG8) if self.offset_size == 8 => 8,
            _ => return Err(InvalidData),
        };
        u32::try_from(self.number(&entry[value..value + size])).map_err(|_| ResourceLimit)
    }

    fn inspect(&self, entries: &[u8], start: usize) -> Result<(u32, usize), ImageError> {
        let mut width = None;
        let mut height = None;
        let mut photo = None;
        let mut samples = 1;
        let size = 4 + 2 * self.offset_size;
        for (i, entry) in entries.chunks_exact(size).enumerate() {
            match Tag::from_u16_exhaustive(self.number(&entry[..2]) as u16) {
                Tag::ImageWidth => width = Some(self.scalar(entry)?),
                Tag::ImageLength => height = Some(self.scalar(entry)?),
                Tag::SamplesPerPixel => samples = self.scalar(entry)?,
                Tag::PhotometricInterpretation => {
                    if self.number(&entry[2..4]) != u64::from(Type::SHORT.to_u16()) {
                        return Err(InvalidData);
                    }
                    let at = start + i * size + 4 + self.offset_size + usize::from(!self.little);
                    photo = Some((self.scalar(entry)?, at));
                }
                _ => {}
            }
        }
        pixel_bytes(width.ok_or(InvalidData)?, height.ok_or(InvalidData)?)?;
        if samples > 5 {
            return Err(Unsupported);
        }
        photo.ok_or(InvalidData)
    }
}

pub(super) fn open(
    data: &[u8],
    page: u32,
) -> Result<(Decoder<Source<'_>>, PhotometricInterpretation, u32), ImageError> {
    let layout = Layout::header(data)?;
    let size = layout.offset_size;
    let mut link = data.get(size..2 * size).ok_or(InvalidData)?;
    let mut visited = HashSet::new();
    let mut selected = None;
    let mut remaining = data.len();
    let mut total = 0;
    while layout.number(link) != 0 {
        let offset = usize::try_from(layout.number(link)).map_err(|_| InvalidData)?;
        if offset < 2 * size || !visited.insert(offset) {
            return Err(InvalidData);
        }
        if total == u32::from(u16::MAX) {
            return Err(ResourceLimit);
        }
        let dir = data.get(offset..).ok_or(InvalidData)?;
        let prefix = if size == 4 { 2 } else { 8 };
        let count = layout.number(dir.get(..prefix).ok_or(InvalidData)?);
        if count > u64::from(u16::MAX) {
            return Err(ResourceLimit);
        }
        let end = prefix + count as usize * (4 + 2 * size);
        let entries = dir.get(prefix..end).ok_or(InvalidData)?;
        remaining = remaining.checked_sub(end + size).ok_or(InvalidData)?;
        let (photo, at) = layout.inspect(entries, offset + prefix)?;
        if page == total {
            selected = Some((link, photo, at));
        }
        total += 1;
        link = dir.get(end..end + size).ok_or(InvalidData)?;
    }
    if total == 0 {
        return Err(InvalidData);
    }
    let (link, photo, at) = selected.ok_or(ImageError::InvalidPage)?;
    let photo = PhotometricInterpretation::from_u16(photo as u16).ok_or(Unsupported)?;
    let mut replacements: Vec<_> = (size..2 * size).zip(link.iter().copied()).collect();
    // Decode raw indices and gray samples without inverting alpha or changing the original IFD.
    if matches!(
        photo,
        PhotometricInterpretation::RGBPalette | PhotometricInterpretation::WhiteIsZero
    ) {
        replacements.push((at, 1));
    }
    let mut decoder = Decoder::new(Source {
        input: Cursor::new(data),
        replacements,
        reverse: false,
    })?;
    decoder.inner().replacements.clear();
    Ok((decoder, photo, total))
}
