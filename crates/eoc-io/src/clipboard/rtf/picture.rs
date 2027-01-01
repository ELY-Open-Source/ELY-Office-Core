//! Pictures of RTF, which are files in hexadecimal digits or behind `\bin`.

use std::sync::Arc;

use eoc_model::{Crop, EMU_PER_TWIP, Picture};

use super::super::build::PlacedPicture;
use crate::{Error, Result};

const MAX_TEXT: usize = 4096;
/// The widest and highest page of Word.
const MAX_SIDE: f64 = 31_680.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Unknown,
    /// Complete files that state their format themselves.
    File,
    /// A metafile of Windows without the header that gives its size.
    Metafile,
    /// A bitmap without the header of its file.
    Bitmap,
}

#[derive(Debug, Default)]
pub(super) struct Blip {
    kind: Kind,
    data: Vec<u8>,
    digit: Option<u8>,
    /// The size in the units of the picture, and the size on the page in twips.
    own: [i32; 2],
    goal: [i32; 2],
    scale: [i32; 2],
    /// Left, top, right and bottom in twips.
    crop: [i32; 4],
    name: String,
    value: String,
    description: String,
}

impl Blip {
    pub(super) fn word(&mut self, word: &str, value: Option<i32>) {
        let value = value.unwrap_or(0);
        match word {
            "pngblip" | "jpegblip" | "emfblip" => self.kind = Kind::File,
            "wmetafile" => self.kind = Kind::Metafile,
            "dibitmap" => self.kind = Kind::Bitmap,
            "picw" => self.own[0] = value,
            "pich" => self.own[1] = value,
            "picwgoal" => self.goal[0] = value,
            "pichgoal" => self.goal[1] = value,
            "picscalex" => self.scale[0] = value,
            "picscaley" => self.scale[1] = value,
            "piccropl" => self.crop[0] = value,
            "piccropt" => self.crop[1] = value,
            "piccropr" => self.crop[2] = value,
            "piccropb" => self.crop[3] = value,
            _ => {}
        }
    }

    pub(super) fn digits(&mut self, digits: &[u8]) {
        for &byte in digits {
            let Some(low) = char::from(byte).to_digit(16) else {
                continue;
            };
            match self.digit.take() {
                Some(high) => self.data.push(high << 4 | low as u8),
                None => self.digit = Some(low as u8),
            }
        }
    }

    pub(super) fn binary(&mut self, data: &[u8]) {
        self.data.extend_from_slice(data);
    }

    pub(super) fn property(&mut self, text: &str, value: bool) {
        let to = if value {
            &mut self.value
        } else {
            &mut self.name
        };
        if to.len() + text.len() <= MAX_TEXT {
            to.push_str(text);
        }
    }

    pub(super) fn end_property(&mut self) {
        let value = std::mem::take(&mut self.value);
        if std::mem::take(&mut self.name).trim() == "wzDescription" {
            self.description = value;
        }
    }

    /// The picture at a byte of its paragraph, and whether all of it was understood.
    pub(super) fn picture(self, byte: usize) -> Result<Option<(PlacedPicture, bool)>> {
        let bytes: Arc<[u8]> = match self.kind {
            Kind::Unknown => return Ok(None),
            Kind::File => self.data.into(),
            Kind::Metafile => match metafile(&self.data, self.own) {
                Some(data) => data.into(),
                None => return Ok(None),
            },
            Kind::Bitmap => match bitmap(&self.data) {
                Some(data) => data.into(),
                None => return Ok(None),
            },
        };
        let data = match eoc_render::picture_data(bytes) {
            Ok(data) => data,
            Err(eoc_render::ImageError::ResourceLimit) => return Err(Error::Limit),
            Err(_) => return Ok(None),
        };
        let pixels = [data.width_px(), data.height_px()];
        let mut cuts = [0; 4];
        let mut size = [0; 2];
        for side in 0..2 {
            let goal = match self.goal[side] {
                0 => f64::from(pixels[side]) * 15.,
                goal => f64::from(goal.unsigned_abs()),
            };
            let (before, after) = (self.crop[side], self.crop[side + 2]);
            let part = |cut: i32| (f64::from(cut.max(0)) / goal * f64::from(Crop::SCALE)) as u32;
            (cuts[side], cuts[side + 2]) = (part(before), part(after));
            let shown = goal - f64::from(before.max(0)) - f64::from(after.max(0));
            let scale = match self.scale[side] {
                1..=10_000 => f64::from(self.scale[side]) / 100.,
                _ => 1.,
            };
            let length = shown * scale;
            if !(1. ..=MAX_SIDE).contains(&length) {
                return Ok(None);
            }
            size[side] = (length * EMU_PER_TWIP as f64).round() as u64;
        }
        let crop = Crop::new(cuts[0], cuts[1], cuts[2], cuts[3]);
        // A negative cut adds an empty border, which the model does not have.
        let exact = crop.is_ok() && self.crop.iter().all(|&cut| cut >= 0);
        let placed = PlacedPicture {
            byte,
            picture: Picture {
                data,
                crop: crop.unwrap_or_default(),
                alt_text: self.description,
            },
            width_emu: size[0],
            height_emu: size[1],
        };
        Ok(Some((placed, exact)))
    }
}

/// Add the placeable header. RTF gives the size in hundredths of a millimeter.
fn metafile(data: &[u8], size: [i32; 2]) -> Option<Vec<u8>> {
    let [width, height] = size.map(|side| i16::try_from(side).ok().filter(|side| *side > 0));
    let mut words = [0u16; 11];
    (words[0], words[1]) = (0xcdd7, 0x9ac6);
    (words[5], words[6]) = (width? as u16, height? as u16);
    words[7] = 2540;
    words[10] = words[..10].iter().fold(0, |sum, word| sum ^ word);
    let mut out = Vec::with_capacity(22 + data.len());
    out.extend(words.iter().flat_map(|word| word.to_le_bytes()));
    out.extend_from_slice(data);
    Some(out)
}

/// Add the header of a bitmap file, which says where the pixels begin.
fn bitmap(data: &[u8]) -> Option<Vec<u8>> {
    let long = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let header = long(0)?;
    if !(40..=256).contains(&header) {
        return None;
    }
    let bits = u16::from_le_bytes(data.get(14..16)?.try_into().ok()?);
    let (compression, used) = (long(16)?, long(32)?);
    let colors = match (bits, used) {
        (1..=8, 0) => 1 << bits,
        (_, used) => used.min(256),
    };
    let masks = if compression == 3 && header == 40 {
        12
    } else {
        0
    };
    let size = u32::try_from(data.len()).ok()?.checked_add(14)?;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(14 + header + colors * 4 + masks).to_le_bytes());
    out.extend_from_slice(data);
    Some(out)
}
