//! Font metrics in whole pixels as Windows gives them, which row heights of worksheets follow. The rule
//! was taken from the answers in tests/excel/look/rows.tsv.
use ttf_parser::{Face, Tag};

use crate::{FontStyle, Fonts, LayoutError};

/// All values are pixels at the resolution that was asked for.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PixelMetrics {
    pub em: u32,
    pub ascent: u32,
    pub descent: u32,
    /// Space that the font asks for between lines beyond its ascent and descent.
    pub leading: u32,
    /// Whether the font states smaller heights for its lines than those that Windows takes.
    pub reduced: bool,
    /// Thickness of an underline.
    pub rule: u32,
}

/// `numerator / 1` scaled from font units, rounded half up.
fn scaled(units: i64, em: u32, per_em: u32) -> u32 {
    let per_em = i64::from(per_em);
    ((2 * units.max(0) * i64::from(em) + per_em) / (2 * per_em)) as u32
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at + 2)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

/// OpenType VDMX: measured heights that replace the scaled ones at some sizes.
fn measured(data: &[u8], em: u32) -> Option<[u32; 2]> {
    let ratios = usize::from(word(data, 4)?);
    // Windows takes the group for its own character set whose ratio fits square pixels.
    let group = (0..ratios).find(|i| {
        let Some(&[charset, x, low, high]) = data.get(6 + 4 * i..10 + 4 * i) else {
            return false;
        };
        charset == 1 && (x == 0 && low == 0 && high == 0 || x != 0 && (low..=high).contains(&x))
    })?;
    let at = usize::from(word(data, 6 + 4 * ratios + 2 * group)?);
    let count = usize::from(word(data, at)?);
    (0..count).find_map(|i| {
        let record = at + 4 + 6 * i;
        if u32::from(word(data, record)?) != em {
            return None;
        }
        let [high, low] = [2, 4].map(|offset| word(data, record + offset).map(|v| v as i16));
        let above = u32::try_from(high?).ok()?;
        let below = u32::try_from(-i32::from(low?)).ok()?;
        Some([above, below])
    })
}

impl PixelMetrics {
    fn read(data: &[u8], index: u32, size: u32, resolution: u32) -> Result<Self, LayoutError> {
        let face = Face::parse(data, index).map_err(|_| LayoutError::InvalidFont)?;
        let per_em = u32::from(face.units_per_em());
        let em = (size * resolution + 3600) / 7200;
        let hhea = face.tables().hhea;
        let [rise, fall, gap] = [hhea.ascender, -hhea.descender, hhea.line_gap].map(i64::from);
        let [above, below] = match face.tables().os2 {
            Some(os2) => [
                i64::from(os2.windows_ascender()),
                i64::from(os2.windows_descender()).abs(),
            ],
            None => [rise, fall],
        };
        let table = face.raw_face().table(Tag::from_bytes(b"VDMX"));
        let [ascent, descent] = table
            .and_then(|data| measured(data, em))
            .unwrap_or([above, below].map(|units| scaled(units, em, per_em)));
        let line = face.underline_metrics();
        let rule = line.map_or(0, |line| scaled(i64::from(line.thickness), em, per_em));
        Ok(Self {
            rule,
            em,
            ascent,
            descent,
            leading: scaled(gap - (above + below - rise - fall), em, per_em),
            reduced: rise + fall < above + below,
        })
    }
}

impl Fonts {
    /// For the font that shows these families. `size` is in hundredths of a point.
    pub fn pixel_metrics(
        &self,
        families: &[String],
        style: FontStyle,
        size: u32,
        resolution: u32,
    ) -> Result<PixelMetrics, LayoutError> {
        let (font, _) = *self
            .candidates(families, style)
            .first()
            .ok_or(LayoutError::MissingFont)?;
        PixelMetrics::read(self.bytes(font)?, font.index, size, resolution)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_heights_come_from_the_group_of_windows() {
        // Two groups: character set 0, then set 1 for square pixels with heights of 12 and 13 pixels.
        let mut data = vec![0, 0, 0, 2, 0, 2, 0, 1, 1, 1, 1, 1, 1, 1];
        let group = |values: &[[i16; 3]]| {
            let mut bytes = (values.len() as u16).to_be_bytes().to_vec();
            bytes.extend([0, 0]);
            bytes.extend(values.iter().flatten().flat_map(|v| v.to_be_bytes()));
            bytes
        };
        let first = group(&[[12, 99, -99]]);
        let start = data.len() + 4;
        data.extend((start as u16).to_be_bytes());
        data.extend(((start + first.len()) as u16).to_be_bytes());
        data.extend(first);
        data.extend(group(&[[12, 11, -3], [13, 12, -3]]));
        assert_eq!(measured(&data, 12), Some([11, 3]));
        assert_eq!(measured(&data, 13), Some([12, 3]));
        assert_eq!(measured(&data, 14), None);
        assert_eq!(measured(&data[..20], 12), None);
        assert_eq!(scaled(1, 3, 2), 2);
    }
}
