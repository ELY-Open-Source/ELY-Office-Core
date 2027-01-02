use super::buttons::Name;
use super::{
    Builder, ChartHit, ChartKind, EDGE, Point, Rect, RenderError, Result, Shape, ink, paint,
};
use crate::{
    MAX_EMU, image,
    math::{GlyphLine, glyph_line},
};
use eoc_model::{ChartShape, DataLabels, LegendPosition, MarkerSymbol, SeriesData};
use eoc_text::{ChartWord, FontIssue, LineBox, Paragraph};
use std::borrow::Cow;
use std::mem::{size_of, size_of_val};
use tiny_skia::{Pixmap, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelKind {
    Title,
    AxisTitle {
        secondary: bool,
        x: bool,
    },
    Tick {
        secondary: bool,
        x: bool,
    },
    Legend(ChartHit),
    Data(ChartHit),
    /// A field button of a pivot chart.
    Field,
}

#[derive(Debug)]
pub struct ChartLabel {
    pub kind: LabelKind,
    pub text: String,
    pub bounds: Rect,
    /// The text runs from the bottom to the top.
    pub vertical: bool,
    /// Clockwise turn of the text in degrees.
    pub angle: f64,
    pub rgba: [u8; 4],
    pub(super) issues: Vec<FontIssue>,
    lines: Vec<(GlyphLine, Transform, LineBox)>,
}

impl ChartLabel {
    /// Original shaped lines, baseline origin in chart pixels and pixels per EMU.
    pub fn lines(&self) -> impl Iterator<Item = (&LineBox, Point, f64)> {
        self.lines.iter().map(|(_, origin, line)| {
            let scale = origin.sx.hypot(origin.ky);
            (
                line,
                Point {
                    x: origin.tx.into(),
                    y: origin.ty.into(),
                },
                f64::from(scale),
            )
        })
    }

    pub(super) fn draw(&self, canvas: &mut Pixmap, scale: Transform) {
        let paint = paint::color(self.rgba);
        for (line, origin, _) in &self.lines {
            line.draw(canvas, &paint, scale.pre_concat(*origin));
        }
    }
}

pub(super) fn category(data: &SeriesData, index: usize) -> String {
    match &data.categories {
        Some(names) => names.get(index).and_then(Clone::clone).unwrap_or_default(),
        None => (index + 1).to_string(),
    }
}

/// What a data label can show.
pub(super) struct Parts<'a> {
    pub series: &'a str,
    pub category: &'a str,
    pub value: String,
    pub percent: Option<String>,
}

/// Excel 16.0.20625 shows whole percent when no format is stated.
pub(super) fn percent(fraction: f64) -> String {
    format!("{}%", (fraction * 100.).round())
}

/// Excel calls a point without a name by its number.
pub(super) fn name_or_number(name: &str, index: usize) -> Cow<'_, str> {
    if name.is_empty() {
        (index + 1).to_string().into()
    } else {
        name.into()
    }
}

pub(super) fn data_text(options: DataLabels, from: Parts<'_>, separator: &str) -> String {
    let mut parts = Vec::new();
    if options.series && !from.series.is_empty() {
        parts.push(from.series.to_owned());
    }
    if options.category && !from.category.is_empty() {
        parts.push(from.category.to_owned());
    }
    if options.value {
        parts.push(from.value);
    }
    if options.percent {
        parts.extend(from.percent);
    }
    parts.join(separator)
}

pub(super) struct Entry {
    pub hit: ChartHit,
    pub name: String,
    pub trend: bool,
}

impl Builder<'_> {
    pub(super) fn label(
        &mut self,
        kind: LabelKind,
        text: String,
        center: Point,
        slot: (f64, f64),
        font: &ink::Font,
        angle: f64,
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        if text.len() > image::MAX_PIXEL_BYTES / 1024 {
            return Err(RenderError::ResourceLimit);
        }
        if slot.0 <= 0. || slot.1 <= 0. {
            return Err(RenderError::InvalidGeometry);
        }
        self.reserve(size_of::<ChartLabel>() + text.len())?;
        let mut paragraph = Paragraph::new(MAX_EMU as i64, font.style.size_emu);
        paragraph.compress = false;
        paragraph.word_metrics = true;
        let shaped = self.fonts.layout(&text, &font.style, &[], &paragraph)?;
        self.reserve(size_of_val(shaped.issues.as_slice()))?;
        let mut lines = Vec::new();
        let mut width = 0.;
        let mut height = 0.;
        let size = font.style.size_emu as f64;
        for shaped_line in shaped.lines {
            self.reserve(size_of::<(GlyphLine, Transform, LineBox)>())?;
            self.reserve(size_of_val(shaped_line.clusters.as_slice()))?;
            for cluster in &shaped_line.clusters {
                self.reserve(size_of_val(cluster.glyphs.as_slice()))?;
            }
            let line = glyph_line(
                self.fonts,
                &text,
                shaped_line.clone(),
                true,
                &mut self.remaining,
            )?;
            let line_height = (line.ascent + line.descent) as f64;
            let step = if matches!(kind, LabelKind::Data(_)) {
                // As in a paragraph, and as the lines are measured.
                let metrics = &shaped_line.metrics;
                (metrics.ascent + metrics.descent + metrics.line_gap) as f64
            } else {
                (line_height + size * 0.12).max(size)
            };
            let baseline = height + line.ascent as f64 + (step - line_height) * 0.5;
            width = (line.width as f64).max(width);
            height += step;
            lines.push((line, baseline, shaped_line));
        }
        if width <= 0. || height <= 0. {
            return Ok(());
        }
        let (sin, cos) = match angle {
            // Exact values keep upright text on the pixel grid.
            0. => (0., 1.),
            -90. => (-1., 0.),
            90. => (1., 0.),
            _ => angle.to_radians().sin_cos(),
        };
        let w = width * f64::abs(cos) + height * f64::abs(sin);
        let h = width * f64::abs(sin) + height * f64::abs(cos);
        let scale = (font.em / size).min(slot.0 / w).min(slot.1 / h);
        let bounds = Rect {
            left: center.x - w * scale * 0.5,
            right: center.x + w * scale * 0.5,
            top: center.y - h * scale * 0.5,
            bottom: center.y + h * scale * 0.5,
        };
        let [s, c] = [sin, cos].map(|v| (v * scale) as f32);
        let lines = lines
            .into_iter()
            .map(|(line, baseline, shaped_line)| {
                // From the middle of the label to the start of the line.
                let dx = -line.width as f64 * 0.5;
                let dy = baseline - height * 0.5;
                let origin = Transform::from_row(
                    c,
                    s,
                    -s,
                    c,
                    (center.x + (dx * cos - dy * sin) * scale) as f32,
                    (center.y + (dx * sin + dy * cos) * scale) as f32,
                );
                (line, origin, shaped_line)
            })
            .collect();
        self.labels.push(ChartLabel {
            kind,
            text,
            bounds,
            vertical: angle == -90.,
            angle,
            rgba: font.rgba,
            issues: shaped.issues,
            lines,
        });
        Ok(())
    }

    /// A label with a fill or a frame behind it.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn boxed(
        &mut self,
        kind: LabelKind,
        text: String,
        center: Point,
        slot: (f64, f64),
        font: &ink::Font,
        angle: f64,
        shape: &ChartShape,
    ) -> Result<()> {
        let count = self.labels.len();
        self.label(kind, text, center, slot, font, angle)?;
        if *shape != ChartShape::default()
            && let Some(bounds) = self.labels.get(count).map(|label| label.bounds)
        {
            let pad = font.em * 0.2;
            let area = Rect {
                left: bounds.left - pad,
                right: bounds.right + pad,
                top: bounds.top,
                bottom: bounds.bottom,
            };
            let first = self.marks.len();
            self.panel(area, shape, 0.)?;
            // The box appears together with its label.
            if let LabelKind::Data(hit) = kind {
                for mark in &mut self.marks[first..] {
                    mark.hit = Some(hit);
                    mark.step = hit.point;
                }
            }
        }
        Ok(())
    }

    fn heading(&mut self) -> Result<()> {
        let chart = self.chart;
        let look = &chart.look.title;
        let text = match self.data.series.as_slice() {
            _ if !chart.title.is_empty() || !look.automatic => chart.title.clone(),
            // A pie shows only its first series. Excel 16.0.20625 names it after that one.
            [first, rest @ ..] if rest.is_empty() || chart.series[0].kind == ChartKind::Pie => {
                first.name.clone()
            }
            _ => self.fonts.chart_word(ChartWord::Title).to_owned(),
        };
        if text.is_empty() {
            return Ok(());
        }
        // The size of the whole chart text is that of the smaller labels.
        let mut font = self.font(&look.text, 1.28 * self.em);
        if look.text.size_hundredths_pt.is_none() && chart.look.text.size_hundredths_pt.is_some() {
            font.em *= 1.2;
        }
        let turn = font.angle.take().unwrap_or(0.);
        let pt = self.pt();
        let height = self.title_height(&text, &font)?;
        let top = self.free.top + EDGE * pt;
        let center = Point {
            x: self.free.center().x,
            y: top + 0.5 * height,
        };
        let wide = self.free.right - self.free.left - 2. * EDGE * pt;
        // The line of some fonts is higher than the title, and the text keeps its size.
        let slot = (wide, 1.5 * height);
        self.boxed(
            LabelKind::Title,
            text,
            center,
            slot,
            &font,
            turn,
            &look.shape,
        )?;
        if !look.overlay {
            self.free.top = top + height;
        }
        Ok(())
    }

    /// The box of a chart or axis title is three points higher than its lines.
    pub(super) fn title_height(&mut self, text: &str, font: &ink::Font) -> Result<f64> {
        let line = self.measure(text, font)?.1 * font.em;
        Ok(line * text.lines().count().max(1) as f64 + 3. * self.pt())
    }

    fn entries(&self, round: bool, column: bool) -> Vec<Entry> {
        let chart = self.chart;
        let single = chart.series.len() == 1 && chart.look.vary_colors == Some(true);
        let mut entries: Vec<Entry> = if round || single {
            let first = &self.data.series[0];
            (0..first.values.len())
                .filter(|&point| !first.is_hidden(point))
                .map(|point| Entry {
                    hit: ChartHit {
                        series: 0,
                        point: Some(point),
                    },
                    name: self.category_text(0, point),
                    trend: false,
                })
                .collect()
        } else {
            let whole = |series, name: &str, trend| Entry {
                hit: ChartHit {
                    series,
                    point: None,
                },
                name: name.to_owned(),
                trend,
            };
            let plain = self.data.series.iter().enumerate();
            let plain = plain.map(|(i, row)| whole(i, &row.name, false));
            let named = chart.series.iter().enumerate().filter_map(|(i, series)| {
                let name = series.look.trend_name.as_ref()?;
                series.trendline.map(|_| whole(i, name, true))
            });
            plain.chain(named).collect()
        };
        let mut index = 0;
        entries.retain(|_| {
            index += 1;
            !chart.look.legend.hidden.contains(&(index - 1))
        });
        let order = self.listed(column);
        // Points keep their order, and trend lines follow all series.
        entries.sort_by_key(|entry| match (entry.trend, entry.hit.point) {
            (false, None) => order.iter().position(|&i| i == entry.hit.series),
            (false, Some(_)) => None,
            (true, _) => Some(usize::MAX),
        });
        entries
    }

    pub(super) fn heading_and_legend(&mut self, round: bool, fields: &[Name]) -> Result<()> {
        self.heading()?;
        let chart = self.chart;
        let em = self.em;
        let Some(position) = chart.legend else {
            return Ok(());
        };
        let look = &chart.look.legend;
        let vertical = matches!(
            position,
            LegendPosition::Left | LegendPosition::Right | LegendPosition::TopRight
        );
        let entries = self.entries(round, vertical);
        let count = entries.len();
        if count == 0 {
            return Ok(());
        }
        let mut font = self.font(&look.text, em * 0.85);
        font.angle = None;
        let pt = self.pt();
        // Sizes in Excel and PowerPoint 16.0.20625. A line is longer than the mark of a fill.
        let lines = |kind| {
            matches!(
                kind,
                ChartKind::Line | ChartKind::Scatter | ChartKind::Radar
            )
        };
        let long = chart.series.iter().any(|series| lines(series.kind));
        let (key, beside) = if long {
            (12. * pt, 6. * pt)
        } else {
            (0.5494 * font.em, 0.2747 * font.em)
        };
        let usual = 6. * pt + 1.2085 * font.em;
        let mut widths = Vec::with_capacity(count);
        for entry in &entries {
            let text = self.measure(&entry.name, &font)?.0 * font.em;
            widths.push(key + 2. * beside + text);
        }
        let widest = widths.iter().copied().fold(0., f64::max);
        // All gaps of a row together are a fifth of its entries.
        let total: f64 = widths.iter().sum();
        let gap = 0.2 * total / (count + 1) as f64;
        let free = self.free;
        let wide = free.right - free.left - 2. * EDGE * pt;
        let single = 1.2 * total;
        let columns = if vertical {
            1
        } else if single <= wide {
            count
        } else {
            (((wide - gap) / (widest + gap)).floor().max(1.) as usize).min(count)
        };
        let rows = count.div_ceil(columns);
        let lead = self.legend_buttons_height(fields);
        let most = (free.bottom - free.top) * if vertical { 1. } else { 0.4 } - EDGE * pt;
        let step = ((most - lead).max(0.) / rows as f64).min(usual);
        let high = lead + rows as f64 * step;
        let width = if vertical {
            (widest + 6. * pt).min(0.4 * wide)
        } else if rows == 1 {
            single
        } else {
            (gap + columns as f64 * (widest + gap)).min(wide)
        };
        let middle = free.center();
        let (left, top) = match position {
            LegendPosition::Left => (free.left + EDGE * pt, middle.y - 0.5 * high),
            LegendPosition::Right => (free.right - EDGE * pt - width, middle.y - 0.5 * high),
            LegendPosition::TopRight => (free.right - EDGE * pt - width, free.top + EDGE * pt),
            LegendPosition::Top => (middle.x - 0.5 * width, free.top + EDGE * pt),
            LegendPosition::Bottom => (middle.x - 0.5 * width, free.bottom - EDGE * pt - high),
        };
        let frame = Rect {
            left,
            top,
            right: left + width,
            bottom: top + high,
        };
        if !look.overlay {
            match position {
                LegendPosition::Left => self.free.left = frame.right,
                LegendPosition::Right | LegendPosition::TopRight => self.free.right = frame.left,
                LegendPosition::Top => self.free.top = frame.bottom,
                LegendPosition::Bottom => self.free.bottom = frame.top,
            }
        }
        self.panel(frame, &look.shape, 0.)?;
        self.legend_buttons(fields, frame, !vertical)?;
        let first = frame.left + if vertical { 1.5 * pt } else { gap };
        let mut left = first;
        for (index, entry) in entries.into_iter().enumerate() {
            let column = index % columns;
            if column == 0 {
                left = first;
            }
            let y = frame.top + lead + ((index / columns) as f64 + 0.5) * step;
            let size = (0.549 * font.em).min(0.8 * step);
            let area = Rect {
                left: left + beside,
                right: left + beside + key,
                top: y - size * 0.5,
                bottom: y + size * 0.5,
            };
            self.key(&entry, area)?;
            let own = widths[index].min(frame.right - left) - key - 2. * beside;
            let start = area.right + beside;
            let center = Point {
                x: start + 0.5 * own,
                y,
            };
            self.label(
                LabelKind::Legend(entry.hit),
                entry.name,
                center,
                (own.max(pt), 1.3 * step),
                &font,
                0.,
            )?;
            left += gap + if rows == 1 { widths[index] } else { widest };
        }
        Ok(())
    }

    /// The sample of a series next to its name.
    pub(super) fn key(&mut self, entry: &Entry, area: Rect) -> Result<()> {
        let source = &self.chart.series[entry.hit.series];
        let look = &source.look;
        let hit = Some(entry.hit);
        let ink = self.point_ink(entry.hit.series, entry.hit.point);
        // A line runs from the start of the entry to its text.
        let reach = 6. * self.pt();
        let ends = [area.left - reach, area.right + reach].map(|x| Point {
            x,
            y: area.center().y,
        });
        if entry.trend {
            let base = ink.plain().unwrap_or([0; 4]);
            if let Some(pen) = self.pen(look.trend_line.as_ref(), 2., Some(base)) {
                self.stroke(ends.to_vec(), false, &pen, hit, None)?;
            }
            return Ok(());
        }
        let line = matches!(
            source.kind,
            ChartKind::Line | ChartKind::Scatter | ChartKind::Radar
        );
        let plain = look.marker == Default::default() && look.shape == ChartShape::default();
        if !line || plain {
            let rgba = ink.plain().unwrap_or([0; 4]);
            return self.filled(Shape::Box(area), rgba, ink.gradient(area), hit, None);
        }
        if (matches!(source.kind, ChartKind::Line | ChartKind::Radar) || look.connected)
            && let Some(pen) = self.pen(look.shape.line.as_ref(), 2., ink.plain())
        {
            self.stroke(ends.to_vec(), false, &pen, hit, None)?;
        }
        let symbol = look.marker.symbol.unwrap_or(MarkerSymbol::Circle);
        let (fill, pen) = self.marker_colors(entry.hit.series, usize::MAX);
        let radius = (area.bottom - area.top) * 0.5;
        let fill = fill.unwrap_or([0; 4]);
        self.symbol(symbol, area.center(), radius, fill, pen, entry.hit)
    }
}
