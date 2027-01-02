use std::borrow::Cow;
use std::ops::Range;

use eoc_model::{
    Alignment, BoxLayout, BoxWriting, EMU_PER_TWIP, Format, LineSpacing, ListSuffix, Marker,
    MeasuredLine, ResolvedBox, ResolvedParagraph, SLIDE_TEXT_SIZE,
};
use eoc_text::{Baseline, Feature, FontId, Justification, LayoutError};
use ttf_parser::{Face, GlyphId};

use super::{
    DevicePoint, EMU_PER_PT, Fonts, LineBox, LinePaint, LineRules, Pixmap, RenderError, Result,
    Rotation, Scale, TextStyle, draw_line, highlights, styled_ranges, text_style,
};

mod ink;
mod part;
mod position;
pub use ink::SlideTextInk;
pub use position::PositionedSlideLine;

#[derive(Clone, Debug, PartialEq)]
pub struct SlideTextLine {
    pub line: LineBox,
    pub label: Option<LineBox>,
}

fn scale_style(style: &mut TextStyle, scale: u32) {
    let emu = |v: i64| (i128::from(v) * i128::from(scale) / 100_000) as i64;
    if scale < 100_000 {
        // PowerPoint draws fitted text in whole points.
        let points = (emu(style.size_emu) + EMU_PER_PT / 2) / EMU_PER_PT;
        style.size_emu = points.max(1) * EMU_PER_PT;
    }
    style.spacing_emu = emu(style.spacing_emu);
    style.rise_emu = emu(style.rise_emu);
}

fn orient(settings: &mut super::Paragraph, writing: BoxWriting) {
    settings.slide = true;
    settings.upright = matches!(
        writing,
        BoxWriting::WordArtVertical | BoxWriting::WordArtVerticalRtl
    );
    settings.vertical = settings.upright
        || matches!(
            writing,
            BoxWriting::EastAsianVertical | BoxWriting::MongolianVertical
        );
}

fn line_height(spacing: Option<LineSpacing>, natural: i64) -> Result<i64> {
    let twips = |v: u32| i64::from(v) * EMU_PER_TWIP;
    Ok(match spacing {
        None => natural,
        Some(LineSpacing::Exact(v)) => twips(v),
        Some(LineSpacing::AtLeast(v)) => twips(v).max(natural),
        Some(LineSpacing::Auto(v)) => natural
            .checked_mul(i64::from(v))
            .ok_or(RenderError::ResourceLimit)?
            .div_euclid(240)
            .max(1),
    })
}

/// The largest type size in part of a paragraph, where `base` covers what no run covers.
fn largest(runs: &[(Range<usize>, i64)], bytes: &Range<usize>, base: i64) -> i64 {
    let mut covered = 0;
    let mut size = 0;
    for (run, value) in runs {
        let shared = run
            .end
            .min(bytes.end)
            .saturating_sub(run.start.max(bytes.start));
        if shared > 0 {
            covered += shared;
            size = size.max(*value);
        }
    }
    if covered < bytes.len() || size == 0 {
        size.max(base)
    } else {
        size
    }
}

/// Places the letters of a line that runs downwards, as PowerPoint 16.0.20625 does for 12 fonts. Each
/// letter has a cell of the Windows ascent and descent of its own face and size, and all cells share
/// their middle. Seen from the left that is half of the natural line; a wider line has its room to the
/// right, and a tighter one loses a quarter on the left. An upright letter touches the left edge of its
/// cell.
fn settle_downwards(fonts: &Fonts, line: &mut LineBox, natural: i64, thickness: i64) -> Result<()> {
    let middle = natural as f64 / 2. + (thickness - natural).min(0) as f64 / 4.;
    let baseline = |[above, below]: [f64; 2]| {
        (thickness as f64 - middle + (above - below) / 2.).round() as i64
    };
    let mut base = None;
    for cluster in &mut line.clusters {
        let Some(first) = cluster.glyphs.first().map(|glyph| GlyphId(glyph.id)) else {
            continue;
        };
        let face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
            .map_err(|_| LayoutError::InvalidFont)?;
        let units = f64::from(face.units_per_em());
        let cell = windows_cell(&face).map(|v| v / units * cluster.size_emu as f64);
        if cluster.sideways {
            let own = baseline(cell);
            let shift = *base.get_or_insert(own) - own;
            for glyph in &mut cluster.glyphs {
                glyph.y_offset += shift;
            }
        } else {
            let advance = f64::from(face.glyph_hor_advance(first).unwrap_or(0)) / units
                * cluster.x_size_emu as f64;
            let left = middle - (cell[0] + cell[1]) / 2.;
            let shift = left - (thickness as f64 - advance) / 2.;
            for glyph in &mut cluster.glyphs {
                glyph.x_offset += shift.round() as i64;
            }
        }
    }
    line.ascent = base.unwrap_or_else(|| baseline([0.; 2]));
    line.thickness = thickness;
    Ok(())
}

/// The Windows ascent and descent of a face in units of its em.
fn windows_cell(face: &Face<'_>) -> [f64; 2] {
    let (above, below) = match face.tables().os2 {
        Some(os2) => (os2.windows_ascender(), os2.windows_descender()),
        None => (face.ascender(), face.descender()),
    };
    [f64::from(above).max(0.), -f64::from(below).min(0.)]
}

/// The Windows ascent and descent of a face as shares of their sum.
fn windows_shares(fonts: &Fonts, font: FontId) -> Result<[f64; 2]> {
    let face = Face::parse(fonts.bytes(font)?, font.index).map_err(|_| LayoutError::InvalidFont)?;
    let [above, below] = windows_cell(&face);
    let sum = above + below;
    Ok(if sum > 0. {
        [above / sum, below / sum]
    } else {
        [0., 0.]
    })
}

/// The largest ascent and descent among the faces of a line, each face scaled to its type size.
/// The mark that ends a line counts with its face and size as well.
fn windows_metrics(
    fonts: &Fonts,
    line: &LineBox,
    mark: Option<(FontId, i64)>,
) -> Result<Option<(i64, i64)>> {
    let mut known: Vec<(FontId, [f64; 2])> = Vec::new();
    let mut found = None;
    let shown = line.clusters.iter().filter(|c| !c.glyphs.is_empty());
    let mut shown = shown.map(|c| (c.font, c.size_emu)).peekable();
    let mark = mark.filter(|_| shown.peek().is_some());
    for (font, size) in shown.chain(mark) {
        let [above, below] = match known.iter().find(|(id, _)| *id == font) {
            Some((_, values)) => *values,
            None => {
                let values = windows_shares(fonts, font)?;
                known.push((font, values));
                values
            }
        };
        let (ascent, descent) = found.unwrap_or_default();
        let size = size as f64;
        found = Some((
            ((above * size).round() as i64).max(ascent),
            ((below * size).round() as i64).max(descent),
        ));
    }
    Ok(found)
}

/// PowerPoint gives a single line 1.2 times its type size whatever the font file asks for,
/// and divides that between ascent and descent. Measured in 16.0.20625.20254 for 13 fonts.
fn single_line(
    fonts: &Fonts,
    line: &mut LineBox,
    size: i64,
    mark: Option<(FontId, i64)>,
    [vertical, stacked]: [bool; 2],
) -> Result<i64> {
    if stacked {
        // The column is as wide as its largest step, and its characters stand in the middle.
        let steps = line.clusters.iter().map(|cluster| cluster.advance);
        let width = steps.max().unwrap_or(0).max(1);
        line.metrics.ascent = width / 2;
        line.metrics.descent = width - width / 2;
        line.metrics.line_gap = 0;
        return Ok(width);
    }
    let natural = size.checked_mul(6).ok_or(RenderError::ResourceLimit)? / 5;
    if !vertical && let Some((ascent, descent)) = windows_metrics(fonts, line, mark)? {
        (line.metrics.ascent, line.metrics.descent) = (ascent, descent);
    }
    let metrics = &mut line.metrics;
    let own = i128::from(metrics.ascent) + i128::from(metrics.descent);
    metrics.ascent = if own == 0 {
        natural
    } else {
        (i128::from(natural) * i128::from(metrics.ascent) / own) as i64
    };
    metrics.descent = natural - metrics.ascent;
    metrics.line_gap = 0;
    Ok(natural.max(1))
}

/// The size that decides the height of a line, which is smaller for raised and lowered text.
fn shown_size(style: &TextStyle) -> i64 {
    match style.baseline {
        Baseline::Shifted(shift) => {
            (i128::from(style.size_emu) * i128::from(shift.size) / 100_000) as i64
        }
        _ => style.size_emu,
    }
}

fn east_asian(language: &str) -> bool {
    let primary = language.split('-').next().unwrap_or_default();
    ["zh", "ja", "ko"]
        .iter()
        .any(|tag| primary.eq_ignore_ascii_case(tag))
}

/// In PowerPoint the font of a run replaces the inherited one. That one is no second choice for
/// letters that the font of the run lacks.
fn alone(fonts: &Fonts, style: &mut TextStyle) {
    if fonts.follows_office() {
        style.families.truncate(1);
    }
}

/// What a number or bullet takes from the first run, as Microsoft PowerPoint 16.0.20625 draws it. A
/// bullet is never bold or italic.
fn mark_format(paragraph: &ResolvedParagraph, marker: Marker) -> Format {
    let first = paragraph.lead.as_ref().unwrap_or(&paragraph.format);
    let number = marker != Marker::Bullet;
    Format {
        font_family: first.font_family.clone(),
        font_size_hundredths_pt: first.font_size_hundredths_pt,
        color_rgb: first.color_rgb,
        language: first.language.clone(),
        kern: first.kern,
        bold: first.bold.filter(|_| number),
        italic: first.italic.filter(|_| number),
        spacing: first.spacing.filter(|_| number),
        ..Format::default()
    }
}

fn marker(
    fonts: &mut Fonts,
    plain: &TextStyle,
    paragraph: &ResolvedParagraph,
    label: &str,
    scale: u32,
    writing: BoxWriting,
) -> Result<Option<LineBox>> {
    let Some(list) = &paragraph.flow.numbering else {
        return Ok(None);
    };
    let level = &list.levels[usize::from(list.level)];
    let look = mark_format(paragraph, level.marker);
    let mut style = text_style(plain, &kerned(&look, None));
    alone(fonts, &mut style);
    let own = Format {
        // PowerPoint draws numbers in the font of the text, whatever font the list asks for.
        font_family: level
            .format
            .font_family
            .clone()
            .filter(|_| level.marker == Marker::Bullet),
        ..level.format.clone()
    };
    let mut marker = text_style(&style, &own);
    alone(fonts, &mut marker);
    scale_style(&mut marker, scale);
    let mut settings = super::Paragraph::new(i64::from(i32::MAX), marker.size_emu);
    orient(&mut settings, writing);
    settings.rtl = Some(paragraph.flow.bidi.unwrap_or(false));
    let mut lines = fonts.layout(label, &marker, &[], &settings)?.lines;
    if lines.len() != 1 {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(lines.pop())
}

/// Text without a kerning threshold is kerned from 12 pt on, in half points.
const KERNING: u32 = 24;

fn kerned(format: &Format, inherited: Option<u32>) -> Format {
    let kern = format.kern.or(inherited).or(Some(KERNING));
    Format {
        kern,
        ..format.clone()
    }
}

fn measure(
    fonts: &mut Fonts,
    source: (&str, &str),
    paragraph: &ResolvedParagraph,
    width: u64,
    scale: u32,
    content: &ResolvedBox,
) -> Result<Vec<MeasuredLine<SlideTextLine>>> {
    let wrap = content.wrap;
    let (text, label) = source;
    let flow = &paragraph.flow;
    let plain = TextStyle {
        size_emu: i64::from(SLIDE_TEXT_SIZE) * EMU_PER_PT / 100,
        drawing: true,
        // PowerPoint forms no optional ligatures.
        features: [*b"liga", *b"clig"]
            .map(|tag| Feature { tag, value: 0 })
            .into(),
        ..TextStyle::default()
    };
    let mut style = text_style(&plain, &kerned(&paragraph.format, None));
    alone(fonts, &mut style);
    let mut number = marker(fonts, &plain, paragraph, label, scale, content.writing)?;
    let mut formats = paragraph.formats.clone();
    for run in &mut formats {
        run.format = kerned(&run.format, paragraph.format.kern);
    }
    let mut ranges = styled_ranges(&style, formats);
    for span in &mut ranges {
        alone(fonts, &mut span.style);
    }
    scale_style(&mut style, scale);
    for span in &mut ranges {
        scale_style(&mut span.style, scale);
    }
    let sizes: Vec<_> = ranges
        .iter()
        .map(|span| (span.bytes.clone(), shown_size(&span.style)))
        .collect();
    let last = ranges.last().filter(|span| span.bytes.end == text.len());
    let mut mark = last.map_or(&style, |span| &span.style).clone();
    let mark_size = shown_size(&mark);
    if let Some(family) = &paragraph.mark_family {
        mark.families.insert(0, family.clone());
    }
    let mark = fonts.candidates(&mark.families, mark.style);
    let mark = mark.first().map(|&(font, _)| (font, mark_size));
    let rule = flow
        .numbering
        .as_ref()
        .map(|n| &n.levels[usize::from(n.level)]);
    let emu = |value: i32| i64::from(value) * EMU_PER_TWIP;
    let indent = emu(flow
        .start
        .or(rule.and_then(|r| r.indent))
        .unwrap_or_default());
    let mut first = indent
        + emu(flow
            .first_line
            .or(rule.and_then(|r| r.first_line))
            .unwrap_or_default());
    let mut label_origin = first;
    if let (Some(marker), Some(rule)) = (&number, rule) {
        label_origin -= match rule.alignment {
            Some(Alignment::End) => marker.advance,
            Some(Alignment::Center) => marker.advance / 2,
            _ => 0,
        };
        let end = label_origin
            .checked_add(marker.advance)
            .ok_or(RenderError::ResourceLimit)?;
        first = match rule.suffix {
            ListSuffix::Nothing => end,
            ListSuffix::Space => {
                let mut settings = super::Paragraph::new(i64::from(i32::MAX), style.size_emu);
                orient(&mut settings, content.writing);
                let gap = fonts.layout(" ", &style, &[], &settings)?.lines[0].advance;
                end.checked_add(gap).ok_or(RenderError::ResourceLimit)?
            }
            ListSuffix::Tab => end.max(rule.tab.map(emu).unwrap_or(indent)),
        };
    }
    let edge = i64::try_from(width)
        .map_err(|_| RenderError::ResourceLimit)?
        .checked_sub(emu(flow.end.unwrap_or(0)))
        .ok_or(RenderError::ResourceLimit)?;
    let available = |x: i64| {
        edge.checked_sub(x)
            .map(|w| w.max(1))
            .ok_or(RenderError::ResourceLimit)
    };
    let mut options = super::Paragraph::new(
        if wrap {
            available(first)?
        } else {
            i64::from(i32::MAX) * 64
        },
        style.size_emu,
    );
    orient(&mut options, content.writing);
    // PowerPoint never takes the direction of a paragraph from its letters.
    let rtl = flow.bidi.unwrap_or(false);
    options.rtl = Some(rtl);
    options.justify = match paragraph.alignment {
        Alignment::Distribute if wrap => Justification::Distribute,
        Alignment::Justify if wrap => Justification::Justify,
        _ => Justification::None,
    };
    options.top_line_punct = flow.top_line_punct.unwrap_or(false);
    options.auto_space_latin = flow.auto_space_de.unwrap_or(false);
    options.auto_space_digits = flow.auto_space_dn.unwrap_or(false);
    // PowerPoint keeps marks off the line edges, and lets one hang, only in East Asian text.
    let covered: usize = paragraph.formats.iter().map(|run| run.bytes.len()).sum();
    let plain = (covered < text.len()).then_some(&paragraph.format);
    let asian = paragraph
        .formats
        .iter()
        .map(|run| &run.format)
        .chain(plain)
        .flat_map(|format| [&format.language, &format.alt_language])
        .flatten()
        .any(|tag| east_asian(tag));
    options.kinsoku = asian && flow.kinsoku.unwrap_or(true);
    options.hanging = asian && flow.overflow_punct.unwrap_or(true);
    // PowerPoint moves a mark to the next line rather than narrowing it.
    options.compress = false;
    options.word_wrap = flow.word_wrap != Some(true);
    options.tab_origin = first;
    options.tab_stops = crate::paragraph_tabs(flow, rule.and_then(|r| r.tab));
    let mut lines = fonts.layout(text, &style, &ranges, &options)?.lines;
    if first != indent && lines.len() > 1 {
        lines.truncate(1);
        let cut = lines[0].bytes.end;
        if wrap {
            options.limit = available(indent)?;
        }
        options.tab_origin = indent;
        ranges.retain_mut(|range| {
            if range.bytes.end <= cut {
                return false;
            }
            range.bytes = range.bytes.start.saturating_sub(cut)..range.bytes.end - cut;
            true
        });
        let mut rest = fonts.layout(&text[cut..], &style, &ranges, &options)?;
        let graphemes = lines[0].graphemes.end;
        for row in &mut rest.lines {
            row.bytes = row.bytes.start + cut..row.bytes.end + cut;
            row.graphemes = row.graphemes.start + graphemes..row.graphemes.end + graphemes;
            for cluster in &mut row.clusters {
                cluster.bytes = cluster.bytes.start + cut..cluster.bytes.end + cut;
                cluster.graphemes =
                    cluster.graphemes.start + graphemes..cluster.graphemes.end + graphemes;
            }
        }
        lines.extend(rest.lines);
    }
    let mut result = Vec::with_capacity(lines.len());
    for (i, mut line) in lines.into_iter().enumerate() {
        let offset = if i == 0 { first } else { indent };
        let extent = line
            .clusters
            .iter()
            .filter(|c| c.advance > 0 && &text[c.bytes.clone()] != " ")
            .map(|c| c.start + c.advance)
            .max()
            .unwrap_or(0)
            .saturating_sub(line.hanging)
            .max(0);
        let spare = (available(offset)? - extent).max(0);
        let alignment = match paragraph.alignment {
            Alignment::Center => spare / 2,
            Alignment::End if !rtl => spare,
            Alignment::Start | Alignment::Justify | Alignment::Distribute if rtl => spare,
            _ => 0,
        };
        let x = if rtl {
            emu(flow.end.unwrap_or_default())
        } else {
            offset
        };
        let x = x.checked_add(alignment).ok_or(RenderError::ResourceLimit)?;
        line.offset = 0;
        let mut label = number.take();
        if let Some(num) = &mut label {
            line.metrics.include(num.metrics);
            let at = if rtl {
                width as i64 - label_origin - num.advance
            } else {
                label_origin
            };
            for c in &mut num.clusters {
                c.start += at - x;
            }
        }
        let mut size = largest(&sizes, &line.bytes, shown_size(&style));
        for cluster in label.iter().flat_map(|label| &label.clusters) {
            size = size.max(cluster.size_emu);
        }
        // A line that only wraps has no mark.
        let mark = mark.filter(|_| line.bytes.end == text.len());
        let natural = single_line(
            fonts,
            &mut line,
            size,
            mark,
            [options.vertical, options.upright],
        )?;
        let height = line_height(flow.line, natural)?;
        result.push(MeasuredLine {
            bytes: line.bytes.clone(),
            x,
            width: extent as u64,
            hanging: line.hanging.max(0) as u64,
            height: height
                .try_into()
                .map_err(|_| RenderError::InvalidGeometry)?,
            payload: SlideTextLine { line, label },
        });
    }
    Ok(result)
}

pub fn layout_slide_text(
    fonts: &mut Fonts,
    content: &ResolvedBox,
) -> Result<BoxLayout<SlideTextLine>> {
    let mut budget = super::super::MAX_PIXEL_BYTES;
    let labels = content.list_labels(&mut budget)?;
    let mut layout = content.layout(|index, paragraph, width, scale| {
        let value = content
            .text()
            .get(paragraph.bytes.clone())
            .ok_or(RenderError::InvalidGeometry)?;
        measure(
            fonts,
            (value, &labels[index]),
            paragraph,
            width,
            scale,
            content,
        )
    })?;
    let mut settings = super::Paragraph::new(1, 1);
    orient(&mut settings, content.writing);
    let vertical = settings.vertical;
    for row in &mut layout.lines {
        let thickness = if content.writing == BoxWriting::Horizontal {
            row.height
        } else {
            row.width
        };
        let thickness = i64::try_from(thickness).map_err(|_| RenderError::ResourceLimit)?;
        let line = &mut row.payload.line;
        let metrics = line.metrics;
        if vertical && !settings.upright {
            let natural = metrics.ascent + metrics.descent;
            settle_downwards(fonts, line, natural, thickness)?;
            if let Some(label) = &mut row.payload.label {
                settle_downwards(fonts, label, natural, thickness)?;
            }
            continue;
        }
        let baseline = if vertical {
            metrics.ascent + (thickness - metrics.ascent - metrics.descent) / 2
        } else {
            // Three quarters of the line, unless a tight one would cut into the descent.
            let tight = (thickness - metrics.descent).min(metrics.ascent);
            tight.max(thickness * 3 / 4)
        };
        line.ascent = baseline;
        line.thickness = thickness;
        if let Some(label) = &mut row.payload.label {
            label.ascent = baseline;
            label.thickness = thickness;
        }
    }
    Ok(layout)
}

impl super::GlyphCanvas {
    /// Draw one resolved text box at the canvas size, using its fitted dimensions.
    pub fn slide_text(
        &mut self,
        fonts: &Fonts,
        content: &ResolvedBox,
        layout: BoxLayout<SlideTextLine>,
        base: [u8; 4],
    ) -> Result<()> {
        let bounds = crate::Rect::from_emu(0, 0, layout.width, layout.height)?;
        let scale = Scale::new(self.0.width(), self.0.height(), bounds);
        let rows = SlideTextLine::positioned(layout, content)?;
        paint(&mut self.0, scale, fonts, content, &rows, base, None)
    }
}

pub(in crate::graphic) fn paint(
    canvas: &mut Pixmap,
    scale: Scale,
    fonts: &Fonts,
    content: &ResolvedBox,
    rows: &[PositionedSlideLine],
    base: [u8; 4],
    range: Option<std::ops::Range<usize>>,
) -> Result<()> {
    let center = scale.center();
    for row in rows {
        let rotation = Rotation::new(row.rotation);
        let p = content
            .paragraphs
            .get(row.paragraph)
            .ok_or(RenderError::InvalidGeometry)?;
        let text = content
            .text()
            .get(p.bytes.clone())
            .ok_or(RenderError::InvalidGeometry)?;
        if row
            .line
            .clusters
            .iter()
            .any(|c| !row.label && text.get(c.bytes.clone()).is_none())
        {
            return Err(RenderError::InvalidGeometry);
        }
        let mut row = Cow::Borrowed(row);
        let shared = match &range {
            Some(range) => part::select(row.to_mut(), p, text, range),
            None => Vec::new(),
        };
        if row.line.clusters.is_empty() && shared.is_empty() {
            continue;
        }
        let line = &row.line;
        let left = scale.origin[0] + row.x as f64 * scale.x;
        let top = scale.origin[1] + row.y as f64 * scale.y;
        let (x, y) = rotation.apply(left, top + line.ascent as f64 * scale.y, center.0, center.1);
        let mut brush = LinePaint {
            origin: DevicePoint { x, y },
            scale: (scale.x, scale.y),
            rotation,
            formats: &p.formats,
            base,
            window: None,
            rules: LineRules::SLIDE,
        };
        if row.label {
            brush.formats = &[];
            if let Some([r, g, b]) = p.mark_color() {
                brush.base = [r, g, b, 255];
            }
        }
        let (ux, uy) = rotation.apply(1., 0., 0., 0.);
        let (vx, vy) = rotation.apply(0., 1., 0., 0.);
        let (dx, dy) = rotation.apply(left, top, center.0, center.1);
        let transform = tiny_skia::Transform::from_row(
            ux as f32, uy as f32, vx as f32, vy as f32, dx as f32, dy as f32,
        );
        let draw = |canvas: &mut Pixmap, line: &LineBox| {
            if !brush.formats.is_empty() {
                highlights(canvas, scale, line, text, brush.formats, transform)?;
            }
            draw_line(canvas, fonts, line, &brush)
        };
        draw(canvas, line)?;
        for shared in shared {
            let mut whole =
                Pixmap::new(canvas.width(), canvas.height()).ok_or(RenderError::ResourceLimit)?;
            let fragment = LineBox {
                clusters: vec![shared.cluster.clone()].into(),
                ..line.clone()
            };
            draw(&mut whole, &fragment)?;
            shared.copy(&whole, canvas, scale, transform)?;
        }
    }
    Ok(())
}
