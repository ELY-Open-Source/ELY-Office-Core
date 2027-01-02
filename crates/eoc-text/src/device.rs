//! Widths of letters on the printed pages of Excel, in whole units of a printer with 600 dpi. The
//! rule was taken from the answers in tests/excel/look/glyphs.tsv and glyph_scales.tsv.
use std::sync::Arc;

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{
    DrawSettings, Engine, HintingInstance, HintingOptions, Target, pen::NullPen,
};
use skrifa::{FontRef, MetadataProvider};
use ttf_parser::{Face, GlyphId, Tag};

use crate::face::UNEVEN_BOLD;
use crate::shape::scale_metric;
use crate::{Cluster, FontId, Fonts, LayoutError};

/// EMU in one unit.
const UNIT: i64 = 914_400 / 600;

fn rounded(value: i64, scale: i64, per: i64) -> i64 {
    (2 * value * scale + per).div_euclid(2 * per)
}

/// The type size of a page that Excel prints at `percent`, in twips. Excel rounds it to whole ones before it
/// takes the units of the printer.
pub fn printed_twips(size_emu: i64, percent: u16) -> i64 {
    rounded(size_emu, percent.into(), 100 * 635)
}

fn printed_em(size_emu: i64, percent: u16) -> i64 {
    rounded(printed_twips(size_emu, percent), 600, 1440)
}

/// OpenType hdmx: widths that the font itself gives for some sizes.
fn stated(table: &[u8], em: u32, glyph: u16) -> Option<u32> {
    let size = u32::from_be_bytes(*table.get(4..8)?.first_chunk()?) as usize;
    let records = table.get(8..)?.chunks_exact(size.max(2));
    let count = u16::from_be_bytes(*table.get(2..4)?.first_chunk()?);
    let mut found = records.take(usize::from(count));
    let record = found.find(|record| u32::from(record[0]) == em)?;
    record.get(2 + usize::from(glyph)).copied().map(u32::from)
}

/// OpenType LTSH: whether hinting no longer changes the width of a glyph at this size.
fn linear(table: &[u8], em: u32, glyph: u16) -> bool {
    let first = table.get(4 + usize::from(glyph));
    first.is_some_and(|&first| u32::from(first) <= em)
}

/// Windows measures for printers as it did before ClearType, so with the hinting of bilevel text.
fn hinter(data: &[u8], index: u32, em: u32) -> Option<HintingInstance> {
    let font = FontRef::from_index(data, index).ok()?;
    let options = HintingOptions {
        engine: Engine::Interpreter,
        target: Target::Mono,
    };
    let size = Size::new(em as f32);
    HintingInstance::new(
        &font.outline_glyphs(),
        size,
        LocationRef::default(),
        options,
    )
    .ok()
}

/// None for a glyph without an outline and for one whose program fails.
fn hinted(data: &[u8], index: u32, glyph: u16, hinter: &HintingInstance) -> Option<u32> {
    let font = FontRef::from_index(data, index).ok()?;
    let outline = font.outline_glyphs().get(u32::from(glyph).into())?;
    let drawn = outline.draw(DrawSettings::hinted(hinter, false), &mut NullPen);
    let width = drawn.ok()?.advance_width?;
    (width >= 0.0).then_some(width.round() as u32)
}

impl Fonts {
    /// The width of a glyph in a type size of `em` units.
    fn printed(&self, id: FontId, em: u32, glyph: u16) -> Result<u32, LayoutError> {
        if let Some(width) = self.known_width(id, em, glyph) {
            return Ok(width);
        }
        let data = self.bytes(id)?;
        let face = Face::parse(data, id.index).map_err(|_| LayoutError::InvalidFont)?;
        let per_em = i64::from(face.units_per_em());
        let advance = i64::from(face.glyph_hor_advance(GlyphId(glyph)).unwrap_or(0));
        let plain = |units, scale| rounded(units, i64::from(em), per_em * scale) as u32;
        let table = |tag| face.raw_face().table(Tag::from_bytes(tag));
        let info = self.info(id)?;
        let width = if let Some(width) = table(b"hdmx").and_then(|t| stated(t, em, glyph)) {
            width
        } else if info.monospaced() && advance == per_em {
            // Windows gives a full width letter two halves, each rounded by itself.
            2 * plain(advance, 2)
        } else if !info.axes.is_empty()
            || face.tables().glyf.is_none()
            || table(b"LTSH").is_some_and(|t| linear(t, em, glyph))
        {
            plain(advance, 1)
        } else {
            let hints = self.known_hinter(id, em).unwrap_or_else(|| {
                let hints = hinter(data, id.index, em).map(Arc::new);
                self.keep_hinter(id, em, hints.clone());
                hints
            });
            let width = (hints.as_deref()).and_then(|hints| hinted(data, id.index, glyph, hints));
            width.unwrap_or(plain(advance, 1))
        };
        self.keep_width(id, em, glyph, width);
        Ok(width)
    }

    /// Gives a cluster the width that it has on a page printed at `percent`. The result is for a
    /// page at full size, so that drawing it at `percent` gives whole units.
    pub(crate) fn print_widths(&self, c: &mut Cluster, percent: u16) -> Result<(), LayoutError> {
        let em = printed_em(c.x_size_emu, percent.max(1)).max(1);
        let percent = i64::from(percent.max(1));
        let em = u32::try_from(em).map_err(|_| LayoutError::InvalidMetric)?;
        let face =
            Face::parse(self.bytes(c.font)?, c.font.index).map_err(|_| LayoutError::InvalidFont)?;
        let units = i32::from(face.units_per_em());
        for glyph in c.glyphs.iter_mut().filter(|glyph| glyph.x_advance > 0) {
            let advance = face.glyph_hor_advance(GlyphId(glyph.id)).unwrap_or(0);
            let plain = scale_metric(i32::from(advance), c.x_size_emu, units)?;
            let width = if !c.synthesis.bold {
                self.printed(c.font, em, glyph.id)?
            } else if self.info(c.font)?.uneven {
                let [part, whole] = UNEVEN_BOLD;
                let scaled = i64::from(advance) * i64::from(em) * part;
                (scaled / (i64::from(units) * whole)) as u32 + 2
            } else {
                self.printed(c.font, em, glyph.id)? + 1
            };
            let change = rounded(i64::from(width) * UNIT, 100, percent) - plain;
            glyph.x_advance += change;
            c.advance += change;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_that_the_font_states_are_read_by_size_and_glyph() {
        // Two records of eight bytes for four glyphs.
        let mut table = vec![0, 0, 0, 2, 0, 0, 0, 8];
        table.extend([67, 40, 10, 11, 12, 13, 0, 0, 75, 44, 20, 21, 22, 23, 0, 0]);
        assert_eq!(stated(&table, 67, 2), Some(12));
        assert_eq!(stated(&table, 75, 3), Some(23));
        assert_eq!(stated(&table, 70, 0), None);
        assert_eq!(stated(&table, 75, 40), None);
        assert_eq!(stated(&table[..20], 75, 0), None);
        assert_eq!(stated(&[0, 0, 0, 1, 0, 0, 0, 0], 1, 0), None);
        let linear_from = [0, 0, 0, 3, 1, 92, 255];
        let at = |em| [0, 1, 2, 3].map(|glyph| linear(&linear_from, em, glyph));
        assert_eq!(at(91), [true, false, false, false]);
        assert_eq!(at(92), [true, true, false, false]);
        assert_eq!(at(255), [true, true, true, false]);
    }

    #[test]
    fn type_sizes_are_those_that_excel_prints() {
        let sizes = include_str!("../../../tests/excel/look/print_sizes.tsv");
        for line in sizes.lines().skip(1) {
            let fields: Vec<_> = line.split('\t').collect();
            let size = (fields[1].parse::<f64>().unwrap() * 12_700.) as i64;
            let em = printed_em(size, fields[0].parse().unwrap());
            assert_eq!(em, fields[2].parse::<i64>().unwrap(), "{line}");
        }
    }

    /// The tables of Excel without the fonts: only widths that need hinting stay open.
    #[test]
    fn rounding_and_stated_widths_give_the_answers_of_excel() {
        let glyphs = include_str!("../../../tests/excel/look/glyphs.tsv");
        let scales = include_str!("../../../tests/excel/look/glyph_scales.tsv");
        let plain = glyphs.lines().skip(1).map(|line| (100, line));
        let scaled = scales.lines().skip(1).map(|line| {
            let (percent, rest) = line.split_once('\t').unwrap();
            (percent.parse::<u16>().unwrap(), rest)
        });
        let (mut settled, mut open, mut apart) = (0, 0, 0);
        for (percent, line) in plain.chain(scaled) {
            let fields: Vec<_> = line.split('\t').collect();
            let number = |i: usize| fields[i].parse::<i64>().unwrap();
            let em = printed_em(number(2) * 12_700, percent);
            let wide = ["SimHei", "KaiTi"].contains(&fields[0]) && number(4) == number(1);
            let width = match fields[6] {
                "-" if wide => 2 * rounded(number(4), em, 2 * number(1)),
                "-" => rounded(number(4), em, number(1)),
                stated => stated.parse().unwrap(),
            };
            let linear = fields[7].parse::<i64>().is_ok_and(|from| from <= em);
            if fields[6] != "-" || wide || linear {
                assert_eq!(width, number(5), "{line}");
                settled += 1;
            } else {
                open += 1;
                apart += i64::from(width != number(5));
            }
        }
        // The hinting of Windows moves 316 of the 6905 widths that it decides.
        assert_eq!((settled, open, apart), (6458, 6905, 316));
    }
}
