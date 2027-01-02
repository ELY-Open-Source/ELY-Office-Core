//! ISO 32000-1 §7.4. Pictures stay lossless: a photograph keeps its own JPEG data, samples are deflated.
use std::io::{Cursor, Write};
use std::ops::Range;

use super::super::{PdfError, Result, Writer};
use eoc_model::PictureData;
use flate2::{Compression, write::ZlibEncoder};
use image::codecs::jpeg::JpegDecoder;
use image::{ImageDecoder, metadata::Orientation};

/// The samples of a picture that the file already holds.
pub(in crate::pdf) struct Stored {
    data: PictureData,
    samples: [Range<usize>; 2],
    /// Samples in the file, which can be fewer.
    size: [usize; 2],
    pub(super) id: usize,
    pub(super) turn: Option<&'static str>,
}

impl Stored {
    pub(super) fn new(
        data: &PictureData,
        samples: [Range<usize>; 2],
        size: [usize; 2],
        (id, turn): (usize, Option<&'static str>),
    ) -> Self {
        Self {
            data: data.clone(),
            samples,
            size,
            id,
            turn,
        }
    }

    pub(super) fn holds(
        &self,
        data: &PictureData,
        samples: &[Range<usize>; 2],
        size: [usize; 2],
    ) -> bool {
        &self.samples == samples && self.size == size && &self.data == data
    }
}

/// JPEG data that a PDF reader decodes by itself.
pub(super) struct Photograph {
    pub data: Vec<u8>,
    pub size: [u32; 2],
    pub gray: bool,
    /// The matrix that puts the stored picture upright inside the unit square.
    pub turn: Option<&'static str>,
}

// The camera position in Exif, mapped from the unit square of the stored samples.
fn upright(orientation: Orientation) -> Option<&'static str> {
    Some(match orientation {
        Orientation::NoTransforms => return None,
        Orientation::FlipHorizontal => "-1 0 0 1 1 0",
        Orientation::Rotate180 => "-1 0 0 -1 1 1",
        Orientation::FlipVertical => "1 0 0 -1 0 1",
        Orientation::Rotate90 => "0 -1 1 0 0 1",
        Orientation::Rotate270 => "0 1 -1 0 1 0",
        Orientation::Rotate90FlipH => "0 -1 -1 0 1 1",
        Orientation::Rotate270FlipH => "0 1 1 0 0 0",
    })
}

/// None for anything that a reader could show in other colors or refuse.
pub(super) fn photograph(data: &[u8]) -> Option<Photograph> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let plain = plain(data)?;
    let mut decoder = JpegDecoder::new(Cursor::new(data)).ok()?;
    let turn = upright(decoder.orientation().ok()?);
    Some(Photograph { turn, ..plain })
}

/// The picture without application data and comments, which can hold places, names and thumbnails,
/// and without anything after its end.
fn plain(data: &[u8]) -> Option<Photograph> {
    let mut out = vec![0xff, 0xd8];
    let mut frame = None;
    let mut at = 2;
    loop {
        if *data.get(at)? != 0xff {
            return None;
        }
        while *data.get(at + 1)? == 0xff {
            at += 1;
        }
        let marker = data[at + 1];
        if marker == 0xd9 {
            out.extend([0xff, 0xd9]);
            let (size, gray) = frame?;
            return Some(Photograph {
                data: out,
                size,
                gray,
                turn: None,
            });
        }
        let length = usize::from(u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]));
        let segment = data.get(at + 2..at + 2 + length)?;
        let body = segment.get(2..)?;
        match marker {
            // Baseline and progressive frames.
            0xc0 | 0xc2 => {
                let &[8, h1, h2, w1, w2, count, ref parts @ ..] = body else {
                    return None;
                };
                let names = parts.as_chunks::<3>().0.iter().map(|part| part[0]);
                let gray = match count {
                    1 => true,
                    3 if !names.eq(*b"RGB") => false,
                    _ => return None,
                };
                let side = |high, low| u32::from(u16::from_be_bytes([high, low]));
                if frame.is_some() || side(w1, w2) == 0 || side(h1, h2) == 0 {
                    return None;
                }
                frame = Some(([side(w1, w2), side(h1, h2)], gray));
            }
            // Huffman tables, quantization tables, restart interval and scan.
            0xc4 | 0xdb | 0xdd | 0xda => {}
            // Adobe's last byte names the color transform. Only YCbCr is the default of a reader.
            0xee if body.starts_with(b"Adobe") && body.get(11) != Some(&1) => return None,
            0xe0..=0xef | 0xfe => {
                at += 2 + length;
                continue;
            }
            _ => return None,
        }
        out.extend([0xff, marker]);
        out.extend_from_slice(segment);
        at += 2 + length;
        if marker == 0xda {
            frame?;
            let start = at;
            // Entropy-coded data ends at a marker that is neither a stuffed byte nor a restart.
            while *data.get(at)? != 0xff || matches!(*data.get(at + 1)?, 0x00 | 0xd0..=0xd7) {
                at += if data[at] == 0xff { 2 } else { 1 };
            }
            out.extend_from_slice(&data[start..at]);
        }
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let [x, y, z] = [a, b, c].map(i16::from);
    let p = x + y - z;
    let [x, y, z] = [x, y, z].map(|v| (p - v).abs());
    if x <= y && x <= z {
        a
    } else if y <= z {
        b
    } else {
        c
    }
}

/// The attributes and the data of an image stream, deflated with PNG predictors where that is smaller.
pub(super) fn packed(
    out: &mut Writer<'_>,
    data: &[u8],
    width: usize,
    colors: usize,
) -> Result<Option<(String, Vec<u8>)>> {
    const NONE: u8 = 0;
    const SUB: u8 = 1;
    const UP: u8 = 2;
    const PAETH: u8 = 4;
    let row = width.checked_mul(colors).ok_or(PdfError::ResourceLimit)?;
    let failed = |_| PdfError::ResourceLimit;
    let mut zip = ZlibEncoder::new(Vec::new(), Compression::default());
    let mut before = vec![0; row];
    let mut best = vec![0; row];
    let mut trial = vec![0; row];
    for (index, line) in data.chunks_exact(row.max(1)).enumerate() {
        if index.is_multiple_of(64) {
            out.check()?;
        }
        let mut chosen = (u64::MAX, NONE);
        for filter in [NONE, SUB, UP, PAETH] {
            let mut cost = 0;
            for (i, value) in trial.iter_mut().enumerate() {
                let left = |row: &[u8]| i.checked_sub(colors).map_or(0, |i| row[i]);
                let guess = match filter {
                    SUB => left(line),
                    UP => before[i],
                    PAETH => paeth(left(line), before[i], left(&before)),
                    _ => 0,
                };
                *value = line[i].wrapping_sub(guess);
                cost += u64::from(value.cast_signed().unsigned_abs());
            }
            if cost < chosen.0 {
                chosen = (cost, filter);
                std::mem::swap(&mut best, &mut trial);
            }
        }
        zip.write_all(&[chosen.1]).map_err(failed)?;
        zip.write_all(&best).map_err(failed)?;
        before.copy_from_slice(line);
    }
    let bytes = zip.finish().map_err(failed)?;
    let attrs = format!(
        " /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors {colors} /BitsPerComponent 8 /Columns {width} >>"
    );
    Ok((bytes.len() + attrs.len() < data.len()).then_some((attrs, bytes)))
}
