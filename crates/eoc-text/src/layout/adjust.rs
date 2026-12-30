use super::{
    Cluster, Fonts, Justification, LayoutError, LineMetrics, Paragraph, TextStyle, special,
};
use crate::{
    Feature,
    breaks::{EastAsian, Hints, western},
    shape::scale_metric,
};
use std::borrow::Cow;
use ttf_parser::{Face, GlyphId, Tag};
use unicode_script::{Script, UnicodeScript};

pub(super) fn style<'a>(style: &'a TextStyle, p: &Paragraph, split: bool) -> Cow<'a, TextStyle> {
    if !split && style.spacing_emu == 0 && p.justify != Justification::Distribute {
        return Cow::Borrowed(style);
    }
    let mut result = style.clone();
    // Keep required shaping intact when independent letter positions are requested.
    for tag in [*b"liga", *b"clig", *b"dlig"] {
        if !result.features.iter().any(|feature| feature.tag == tag) {
            result.features.push(Feature { tag, value: 0 });
        }
    }
    Cow::Owned(result)
}

pub(super) fn shift(c: &mut Cluster, by: i64, vertical: bool) -> Result<(), LayoutError> {
    if by == 0 {
        return Ok(());
    }
    for glyph in &mut c.glyphs {
        if vertical && !c.sideways {
            glyph.y_offset = glyph
                .y_offset
                .checked_sub(by)
                .ok_or(LayoutError::InvalidMetric)?;
        } else {
            glyph.x_offset = glyph
                .x_offset
                .checked_add(by)
                .ok_or(LayoutError::InvalidMetric)?;
        }
    }
    Ok(())
}

pub(super) fn face<'f>(fonts: &'f Fonts, c: &Cluster) -> Result<Face<'f>, LayoutError> {
    let mut face =
        Face::parse(fonts.bytes(c.font)?, c.font.index).map_err(|_| LayoutError::InvalidFont)?;
    for axis in c.axes.iter() {
        face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
            .ok_or(LayoutError::InvalidFont)?;
    }
    Ok(face)
}

fn kana(fonts: &Fonts, c: &Cluster, vertical: bool) -> Result<[i64; 2], LayoutError> {
    let [glyph] = c.glyphs.as_slice() else {
        return Ok([0; 2]);
    };
    let face = face(fonts, c)?;
    let Some(bounds) = face.glyph_bounding_box(GlyphId(glyph.id)) else {
        return Ok([0; 2]);
    };
    let units = i32::from(face.units_per_em());
    let scale = |n: i16, em: i64| scale_metric(i32::from(n), em, units);
    let (start, end) = if vertical && !c.sideways {
        (
            -glyph.y_offset - scale(bounds.y_max, c.size_emu)?,
            -glyph.y_offset - scale(bounds.y_min, c.size_emu)?,
        )
    } else {
        (
            glyph.x_offset + scale(bounds.x_min, c.x_size_emu)?,
            glyph.x_offset + scale(bounds.x_max, c.x_size_emu)?,
        )
    };
    let before = start.clamp(0, c.advance);
    let after = (c.advance - end).clamp(0, c.advance - before);
    Ok([before, after])
}

pub(super) fn printer(
    c: &mut Cluster,
    metrics: &mut LineMetrics,
    p: &Paragraph,
) -> Result<(), LayoutError> {
    if let Some(printer) = &p.printer {
        printer.apply(c, metrics)?;
    }
    if c.advance < 0 || metrics.ascent < 0 || metrics.descent < 0 || metrics.line_gap < 0 {
        return Err(LayoutError::InvalidMetric);
    }
    Ok(())
}

pub(super) fn apply(
    fonts: &Fonts,
    text: &str,
    c: &mut Cluster,
    style: &TextStyle,
    p: &Paragraph,
) -> Result<Hints, LayoutError> {
    let ch = text[c.bytes.clone()]
        .chars()
        .next()
        .ok_or(LayoutError::InvalidRange)?;
    if special(ch) {
        return Ok(Hints::default());
    }
    let vertical = p.vertical && !c.sideways;
    let em = if vertical { c.size_emu } else { c.x_size_emu };
    let mut hint = Hints {
        em,
        grid: style.grid_emu,
        language: EastAsian::language(&style.language),
        ..Hints::default()
    };
    if p.compress_kana
        && style.grid_emu.is_none()
        && matches!(ch.script(), Script::Hiragana | Script::Katakana)
    {
        hint.kana = kana(fonts, c, p.vertical)?;
    }
    if style.spacing_emu != 0 && c.advance != 0 {
        let extra = style
            .spacing_emu
            .checked_mul(c.graphemes.len() as i64)
            .ok_or(LayoutError::InvalidMetric)?;
        c.advance = c
            .advance
            .checked_add(extra)
            .filter(|&v| v >= 0)
            .ok_or(LayoutError::InvalidMetric)?;
        if c.rtl && !p.vertical {
            shift(c, extra, false)?;
        }
        hint.kana[1] = hint.kana[1].saturating_add(extra.min(0)).max(0);
        hint.kana[0] = hint.kana[0].min(c.advance - hint.kana[1]);
    }
    Ok(hint)
}

// ST_DocGrid snapToChars centers a Latin sequence across whole cells.
pub(super) fn grid(
    text: &str,
    clusters: &[Cluster],
    hints: &[Hints],
    start: usize,
    p: &Paragraph,
) -> Result<(usize, i64), LayoutError> {
    let first = &clusters[start];
    let mut end = start + 1;
    let mut width = first.advance;
    let Some(pitch) = hints[start].grid.filter(|_| width > 0) else {
        return Ok((end, width));
    };
    let latin = |c: &Cluster| text[c.bytes.clone()].starts_with(western);
    let cells = |amount: i64| {
        let count = 1 + (amount - 1) / pitch;
        count.checked_mul(pitch).ok_or(LayoutError::InvalidMetric)
    };
    if latin(first) {
        while end < clusters.len()
            && hints[end].grid == Some(pitch)
            && latin(&clusters[end])
            && clusters[end].rtl == first.rtl
        {
            let next = width
                .checked_add(clusters[end].advance)
                .ok_or(LayoutError::InvalidMetric)?;
            if p.word_wrap && cells(next)? > p.limit {
                break;
            }
            width = next;
            end += 1;
        }
    }
    Ok((end, cells(width)?))
}
