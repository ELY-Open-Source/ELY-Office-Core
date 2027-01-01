use super::buttons::Name;
use super::{Builder, ChartHit, ChartKind, Point, Rect, RenderError, Result, Shape, ink, paint};
use crate::{
    MAX_EMU, image,
    math::{GlyphLine, glyph_line},
};
use eoc_model::{ChartShape, DataLabels, LegendPosition, MarkerSymbol, SeriesData};
use eoc_text::{ChartWord, FontIssue, LineBox, Paragraph};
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

pub(super) fn percent(fraction: f64) -> String {
    let text = format!("{:.2}", fraction * 100.);
    format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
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

struct Entry {
    hit: ChartHit,
    name: String,
    trend: bool,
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
            let step = (line_height + size * 0.12).max(size);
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
        let height = font.em * 1.65 / 1.28 * text.lines().count().max(1) as f64;
        let center = Point {
            x: self.plot.center().x,
            y: self.plot.top + 0.5 * height,
        };
        let slot = (self.plot.right - self.plot.left, height);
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
            self.plot.top += height + self.em * 0.35;
        }
        Ok(())
    }

    fn entries(&self, round: bool) -> Vec<Entry> {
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
        let entries = self.entries(round);
        let count = entries.len();
        if count == 0 {
            return Ok(());
        }
        let mut font = self.font(&look.text, em * 0.85);
        font.angle = None;
        let unit = font.em / 0.85;
        let vertical = matches!(
            position,
            LegendPosition::Left | LegendPosition::Right | LegendPosition::TopRight
        );
        let mut band = self.plot;
        let width = band.right - band.left;
        let height = band.bottom - band.top;
        let side = (width * 0.24).min(unit * 10.);
        let rows = if vertical {
            count
        } else {
            count.div_ceil((width / (unit * 5.)).floor().max(1.) as usize)
        };
        let lead = self.legend_buttons_height(fields);
        let horizontal = (unit * (rows as f64 * 1.25 + 0.4)).min(height * 0.22) + lead;
        let mut rest = self.plot;
        match position {
            LegendPosition::Left => {
                band.right = band.left + side;
                rest.left = band.right + em * 0.5;
            }
            LegendPosition::Right | LegendPosition::TopRight => {
                band.left = band.right - side;
                rest.right = band.left - em * 0.5;
            }
            LegendPosition::Top => {
                band.bottom = band.top + horizontal;
                rest.top = band.bottom + em * 0.5;
            }
            LegendPosition::Bottom => {
                band.top = band.bottom - horizontal;
                rest.bottom = band.top - em * 0.5;
            }
        }
        if !look.overlay {
            self.plot = rest;
        }
        let columns = count.div_ceil(rows);
        let slot = (band.right - band.left) / columns as f64;
        let free = (band.bottom - band.top - lead).max(0.);
        let step = (free / rows as f64).min(1.45 * unit);
        let size = lead + rows as f64 * step;
        let top = if position == LegendPosition::TopRight {
            band.top
        } else {
            band.center().y - size * 0.5
        };
        let frame = Rect {
            top,
            bottom: top + size,
            ..band
        };
        self.panel(frame, &look.shape, 0.)?;
        self.legend_buttons(fields, frame, !vertical)?;
        let top = top + lead;
        for (index, entry) in entries.into_iter().enumerate() {
            let left = band.left + (index % columns) as f64 * slot;
            let y = top + ((index / columns) as f64 + 0.5) * step;
            let size = (0.68 * unit).min(0.65 * step).min(slot * 0.35);
            let key = Rect {
                left,
                right: left + size,
                top: y - size * 0.5,
                bottom: y + size * 0.5,
            };
            self.key(&entry, key)?;
            let available = slot - size * 1.8;
            let center = Point {
                x: left + size * 1.4 + available * 0.5,
                y,
            };
            self.label(
                LabelKind::Legend(entry.hit),
                entry.name,
                center,
                (available, step * 0.9),
                &font,
                0.,
            )?;
        }
        Ok(())
    }

    /// The sample of a series next to its name.
    fn key(&mut self, entry: &Entry, area: Rect) -> Result<()> {
        let source = &self.chart.series[entry.hit.series];
        let look = &source.look;
        let hit = Some(entry.hit);
        let ink = self.point_ink(entry.hit.series, entry.hit.point);
        let ends = [area.left, area.right].map(|x| Point {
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
        let line = matches!(source.kind, ChartKind::Line | ChartKind::Scatter);
        let plain = look.marker == Default::default() && look.shape == ChartShape::default();
        if !line || plain {
            let rgba = ink.plain().unwrap_or([0; 4]);
            return self.filled(Shape::Box(area), rgba, ink.gradient(area), hit, None);
        }
        if (source.kind == ChartKind::Line || look.connected)
            && let Some(pen) = self.pen(look.shape.line.as_ref(), 2., ink.plain())
        {
            self.stroke(ends.to_vec(), false, &pen, hit, None)?;
        }
        let symbol = look.marker.symbol.unwrap_or(MarkerSymbol::Circle);
        let (fill, pen) = self.marker_colors(entry.hit.series, usize::MAX);
        let radius = (area.right - area.left) * 0.35;
        let fill = fill.unwrap_or([0; 4]);
        self.symbol(symbol, area.center(), radius, fill, pen, entry.hit)
    }
}
