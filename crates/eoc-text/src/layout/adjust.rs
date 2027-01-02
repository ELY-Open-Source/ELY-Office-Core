use super::{
    Cluster, Fonts, Glyph, Justification, LayoutError, LineMetrics, Paragraph, TextStyle, special,
};
use crate::{
    Feature,
    breaks::{EastAsian, Hints, western},
    face::UNEVEN_BOLD,
    shape::scale_metric,
};
use std::borrow::Cow;
use ttf_parser::{Face, GlyphId, Tag};
use unicode_script::{Script, UnicodeScript};

/// Excel 16.0.20625 prints letters one by one, without kerning and ligatures. Only the scripts whose letters
/// join keep both.
const PRINTED: [&[u8; 4]; 3] = [b"kern", b"liga", b"clig"];

fn joins(script: &[u8; 4]) -> bool {
    matches!(script, b"Arab" | b"Syrc" | b"Nkoo" | b"Mand")
}

pub(super) fn style<'a>(
    style: &'a TextStyle,
    script: &[u8; 4],
    p: &Paragraph,
    split: bool,
) -> Cow<'a, TextStyle> {
    let spread = split || style.spacing_emu != 0 || p.justify == Justification::Distribute;
    // Word and PowerPoint 16.0.20625 form optional ligatures in Arabic only.
    let office = p.word_metrics || p.slide || style.drawing;
    let optional = |feature: &Feature| matches!(&feature.tag, b"liga" | b"clig" | b"calt");
    let joined = office && joins(script) && style.features.iter().any(optional);
    if !spread && p.print_percent.is_none() && !joined {
        return Cow::Borrowed(style);
    }
    let mut result = style.clone();
    if joined {
        result
            .features
            .retain(|feature| !optional(feature) || feature.value != 0);
    }
    if p.print_percent.is_some() && !joins(script) {
        let off = PRINTED.map(|tag| Feature {
            tag: *tag,
            value: 0,
        });
        result.features.extend(off);
    }
    if !spread {
        return Cow::Owned(result);
    }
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
    fonts: &Fonts,
    c: &mut Cluster,
    metrics: &mut LineMetrics,
    style: &TextStyle,
    size_emu: i64,
    p: &Paragraph,
) -> Result<(), LayoutError> {
    if p.vertical && !c.sideways {
        // Stacked letters keep their step.
    } else if let Some(percent) = p.print_percent {
        fonts.print_widths(c, percent.get())?;
    } else {
        let wider = fonts.stroke_advance(c, style.drawing)?;
        for glyph in c.glyphs.iter_mut().filter(|glyph| glyph.x_advance > 0) {
            glyph.x_advance += wider;
            c.advance += wider;
        }
    }
    // Stacked text has not been measured in Word.
    if p.word_metrics && !p.vertical {
        fonts.info(c.font)?.word_metrics(metrics, size_emu)?;
    }
    if let Some(printer) = &p.printer {
        printer.apply(c, metrics)?;
    }
    if c.advance < 0 || metrics.ascent < 0 || metrics.descent < 0 || metrics.line_gap < 0 {
        return Err(LayoutError::InvalidMetric);
    }
    Ok(())
}

/// Ascent and descent that Windows gives a face, in font units.
pub(super) fn windows(face: &Face<'_>) -> [i32; 2] {
    let (above, below) = match face.tables().os2 {
        Some(os2) => (os2.windows_ascender(), os2.windows_descender()),
        None => (face.ascender(), face.descender()),
    };
    [i32::from(above), -i32::from(below)]
}

/// Rounds the plain advance to 1/576 inch and leaves kerning as it is. Stacked text instead gives
/// every character 7/6 of its font's height, with the added sixth above it.
pub(super) fn snap(fonts: &Fonts, c: &mut Cluster, p: &Paragraph) -> Result<(), LayoutError> {
    if !p.slide || c.glyphs.is_empty() {
        return Ok(());
    }
    let face = face(fonts, c)?;
    let units = i32::from(face.units_per_em());
    let wide = |id: u16| i32::from(face.glyph_hor_advance(GlyphId(id)).unwrap_or(0));
    if p.upright && !c.sideways {
        let [above, below] = windows(&face);
        let sixth = (i64::from(above + below) * c.size_emu) / (6 * i64::from(units));
        let baseline = scale_metric(above, c.size_emu, units)? + sixth;
        let first = &c.glyphs[0];
        let x = -scale_metric(wide(first.id), c.x_size_emu, units)? / 2 - first.x_offset;
        let y = -baseline - first.y_offset;
        for glyph in &mut c.glyphs {
            glyph.x_offset += x;
            glyph.y_offset += y;
        }
        c.advance = scale_metric(above + below, c.size_emu, units)? + sixth;
        return Ok(());
    }
    // The plain advance in EMU, and the same as a fraction: many widths lie halfway between steps.
    let (plain, exact, parts) = if p.vertical && !c.sideways {
        (c.advance, i128::from(c.advance), 1)
    } else {
        // A box over the letter before it takes no room.
        let placed = |glyph: &&Glyph| glyph.id != 0 || glyph.x_advance != 0;
        let sum: i32 = (c.glyphs.iter().filter(placed))
            .map(|glyph| wide(glyph.id))
            .sum();
        let bold = c.synthesis.bold;
        let strokes = (c.glyphs.iter())
            .filter(|glyph| bold && glyph.x_advance > 0)
            .count() as i64;
        let stroke = fonts.info(c.font)?.unit(c.x_size_emu)?;
        let [part, whole] = if bold && fonts.info(c.font)?.uneven {
            UNEVEN_BOLD
        } else {
            [1, 1]
        };
        (
            scale_metric(sum, c.x_size_emu, units)? + strokes * stroke,
            (i128::from(sum) + i128::from(strokes)) * i128::from(c.x_size_emu) * i128::from(part),
            i128::from(units) * i128::from(whole),
        )
    };
    const INCH: i128 = 914_400;
    const GRID: i128 = 576;
    let steps = (2 * exact * GRID + INCH * parts).div_euclid(2 * INCH * parts);
    let snapped = i64::try_from((steps * INCH + GRID / 2) / GRID);
    c.advance = (c.advance - plain + snapped.map_err(|_| LayoutError::InvalidMetric)?).max(0);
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
        // Word leaves the marks of a Korean font as they are.
        kerned: style.pair_kerning && !c.rtl && !fonts.info(c.font)?.is_korean_only(),
        full: c.advance * 10 >= em * 9,
        asian: fonts.info(c.font)?.is_east_asian(),
        after: if p.word_metrics {
            fonts.info(c.font)?.gap_after(em)
        } else {
            None
        },
        ..Hints::default()
    };
    if hint.full && hint.asian && text[c.bytes.clone()].chars().count() == 1 {
        hint.mark = pair_mark(ch);
    }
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

/// The marks that Word closes up, and whether they open a group.
fn pair_mark(ch: char) -> Option<bool> {
    match ch {
        '（' | '《' | '「' | '『' | '【' | '〔' | '“' | '‘' => Some(true),
        '）' | '》' | '」' | '』' | '】' | '〕' | '”' | '’' | '、' | '，' | '。' | '．' | '：'
        | '；' | '！' | '·' => Some(false),
        _ => None,
    }
}

/// Measured in Word for 784 pairs in seven fonts: the first of two marks gives up half of its width,
/// except an opening mark before one that closes. Dashes, ellipses and question marks take no part.
pub(super) fn close_pairs(
    text: &str,
    clusters: &mut [Cluster],
    hints: &mut [Hints],
    p: &Paragraph,
) {
    if !p.close_pairs || p.vertical {
        return;
    }
    let mark = |c: &Cluster, hint: &Hints| {
        let mut chars = text[c.bytes.clone()].chars();
        let ch = chars.next().filter(|_| chars.next().is_none())?;
        // Marks that a font draws narrow have no empty half. Only the middle dot still takes part.
        (hint.kerned && hint.grid.is_none() && (hint.full || ch == '·'))
            .then(|| pair_mark(ch))
            .flatten()
    };
    for at in 1..clusters.len().min(hints.len()) {
        let (Some(opens), Some(next)) = (
            mark(&clusters[at - 1], &hints[at - 1]),
            mark(&clusters[at], &hints[at]),
        ) else {
            continue;
        };
        let narrow = !hints[at - 1].full;
        if clusters[at - 1].bytes.end != clusters[at].bytes.start
            || opens && !next
            || narrow && !hints[at].full
        {
            continue;
        }
        let first = &mut clusters[at - 1];
        first.advance -= if narrow {
            first.advance
        } else {
            first.advance / 2
        };
        hints[at - 1].closed = true;
    }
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
