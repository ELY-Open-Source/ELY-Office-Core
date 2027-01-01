use std::borrow::Cow;
use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BoxLayout, BoxWriting, EMU_PER_TWIP, LineSpacing, ListSuffix, MeasuredLine,
    ResolvedBox, ResolvedParagraph,
};
use eoc_text::Justification;

use super::{
    DevicePoint, Fonts, LineBox, LinePaint, Pixmap, RenderError, Result, Rotation, Scale,
    TextStyle, draw_line, highlights, styled_ranges, text_style,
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
    style.size_emu = emu(style.size_emu).max(1);
    style.spacing_emu = emu(style.spacing_emu);
    style.rise_emu = emu(style.rise_emu);
}

fn orient(settings: &mut super::Paragraph, writing: BoxWriting) {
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

fn marker(
    fonts: &mut Fonts,
    style: &TextStyle,
    paragraph: &ResolvedParagraph,
    label: &str,
    scale: u32,
    writing: BoxWriting,
) -> Result<Option<LineBox>> {
    let Some(list) = &paragraph.flow.numbering else {
        return Ok(None);
    };
    let level = &list.levels[usize::from(list.level)];
    let mut marker = text_style(style, &level.format);
    scale_style(&mut marker, scale);
    let mut settings = super::Paragraph::new(i64::from(i32::MAX), marker.size_emu);
    orient(&mut settings, writing);
    settings.rtl = paragraph.flow.bidi;
    let mut lines = fonts.layout(label, &marker, &[], &settings)?.lines;
    if lines.len() != 1 {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(lines.pop())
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
    let mut style = text_style(&TextStyle::default(), &paragraph.format);
    let mut number = marker(fonts, &style, paragraph, label, scale, content.writing)?;
    let mut ranges = styled_ranges(&style, paragraph.formats.clone());
    scale_style(&mut style, scale);
    for span in &mut ranges {
        scale_style(&mut span.style, scale);
    }
    let rule = flow
        .numbering
        .as_ref()
        .map(|n| &n.levels[usize::from(n.level)]);
    let emu = |value: i32| i64::from(value) * EMU_PER_TWIP;
    let indent = emu(flow.start.or(rule.map(|r| r.indent)).unwrap_or_default());
    let mut first = indent
        + emu(flow
            .first_line
            .or(rule.map(|r| r.first_line))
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
    options.rtl = flow.bidi;
    options.justify = match paragraph.alignment {
        Alignment::Distribute if wrap => Justification::Distribute,
        Alignment::Justify if wrap => Justification::Justify,
        _ => Justification::None,
    };
    options.hanging = flow.overflow_punct.unwrap_or(false);
    options.top_line_punct = flow.top_line_punct.unwrap_or(false);
    options.auto_space_latin = flow.auto_space_de.unwrap_or(false);
    options.auto_space_digits = flow.auto_space_dn.unwrap_or(false);
    options.kinsoku = flow.kinsoku.unwrap_or(true);
    options.word_wrap = flow.word_wrap != Some(true);
    options.tab_origin = first;
    options.tab_stops = crate::paragraph_tabs(flow, rule.and_then(|r| r.tab));
    let mut lines = fonts.layout(text, &style, &ranges, &options)?.lines;
    let rtl = flow.bidi.unwrap_or_else(|| {
        lines
            .iter()
            .flat_map(|l| &l.clusters)
            .filter(|c| text[c.bytes.clone()].chars().any(char::is_alphabetic))
            .min_by_key(|c| c.bytes.start)
            .is_some_and(|c| c.rtl)
    });
    if first != indent && lines.len() > 1 {
        lines.truncate(1);
        let cut = lines[0].bytes.end;
        if wrap {
            options.limit = available(indent)?;
        }
        options.tab_origin = indent;
        options.rtl = Some(rtl);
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
        let metrics = line.metrics;
        let natural = metrics
            .ascent
            .checked_add(metrics.descent)
            .and_then(|height| height.checked_add(metrics.line_gap))
            .ok_or(RenderError::ResourceLimit)?;
        let height = line_height(flow.line, natural.max(1))?;
        result.push(MeasuredLine {
            bytes: line.bytes.clone(),
            x,
            width: extent as u64,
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
    let mut counters = BTreeMap::new();
    let mut budget = super::super::MAX_PIXEL_BYTES;
    let mut labels = Vec::with_capacity(content.paragraphs.len());
    for paragraph in &content.paragraphs {
        let label = if let Some(list) = &paragraph.flow.numbering {
            let counts = counters.entry((&list.instance, &list.levels)).or_default();
            list.next_label(counts, &mut budget)?
        } else {
            String::new()
        };
        labels.push(label);
    }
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
    for row in &mut layout.lines {
        let thickness = if content.writing == BoxWriting::Horizontal {
            row.height
        } else {
            row.width
        };
        let thickness = i64::try_from(thickness).map_err(|_| RenderError::ResourceLimit)?;
        let line = &mut row.payload.line;
        let metrics = line.metrics;
        let baseline = metrics.ascent + (thickness - metrics.ascent - metrics.descent) / 2;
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
        };
        if row.label {
            brush.formats = &[];
            if let Some([r, g, b]) = p
                .flow
                .numbering
                .as_ref()
                .and_then(|n| n.levels[usize::from(n.level)].format.color_rgb)
                .or(p.format.color_rgb)
            {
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
