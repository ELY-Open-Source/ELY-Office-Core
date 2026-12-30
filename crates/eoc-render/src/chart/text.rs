use super::{Builder, ChartHit, Point, Rect, RenderError, Result, Shape, paint, palette};
use crate::{
    MAX_EMU, image,
    math::{GlyphLine, glyph_line},
};
use eoc_model::{DataLabels, LegendPosition, SeriesData};
use eoc_text::{FontIssue, LineBox, Paragraph};
use std::mem::{size_of, size_of_val};
use tiny_skia::{Pixmap, Transform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelKind {
    Title,
    AxisTitle { secondary: bool, x: bool },
    Tick { secondary: bool, x: bool },
    Legend(ChartHit),
    Data(ChartHit),
}

#[derive(Debug)]
pub struct ChartLabel {
    pub kind: LabelKind,
    pub text: String,
    pub bounds: Rect,
    pub vertical: bool,
    pub rgba: [u8; 4],
    pub(super) issues: Vec<FontIssue>,
    lines: Vec<(GlyphLine, Transform, LineBox)>,
}

impl ChartLabel {
    /// Original shaped lines, baseline origin in chart pixels and pixels per EMU.
    pub fn lines(&self) -> impl Iterator<Item = (&LineBox, Point, f64)> {
        self.lines.iter().map(|(_, origin, line)| {
            let scale = if self.vertical { origin.kx } else { origin.sx };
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

pub(super) fn data_text(
    options: DataLabels,
    data: &SeriesData,
    index: usize,
    value: f64,
    fraction: Option<f64>,
) -> String {
    let mut parts = Vec::new();
    if options.series && !data.name.is_empty() {
        parts.push(data.name.clone());
    }
    if options.category {
        let name = category(data, index);
        if !name.is_empty() {
            parts.push(name);
        }
    }
    if options.value {
        parts.push(value.to_string());
    }
    if options.percent
        && let Some(fraction) = fraction
    {
        let percent = format!("{:.2}", fraction * 100.);
        parts.push(format!(
            "{}%",
            percent.trim_end_matches('0').trim_end_matches('.')
        ));
    }
    parts.join(" ")
}

impl Builder<'_> {
    pub(super) fn label(
        &mut self,
        kind: LabelKind,
        text: String,
        center: Point,
        slot: (f64, f64),
        em: f64,
        vertical: bool,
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
        let mut paragraph = Paragraph::new(MAX_EMU as i64, self.style.size_emu);
        paragraph.compress = false;
        let shaped = self.fonts.layout(&text, &self.style, &[], &paragraph)?;
        self.reserve(size_of_val(shaped.issues.as_slice()))?;
        let mut lines = Vec::new();
        let mut width = 0.;
        let mut height = 0.;
        let size = self.style.size_emu as f64;
        for shaped_line in shaped.lines {
            self.reserve(size_of::<(GlyphLine, Transform, LineBox)>())?;
            self.reserve(size_of_val(shaped_line.clusters.as_slice()))?;
            for cluster in &shaped_line.clusters {
                self.reserve(size_of_val(cluster.glyphs.as_slice()))?;
            }
            let line = glyph_line(self.fonts, &text, shaped_line.clone(), &mut self.remaining)?;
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
        let (w, h) = if vertical {
            (height, width)
        } else {
            (width, height)
        };
        let scale = (em / size).min(slot.0 / w).min(slot.1 / h);
        let bounds = Rect {
            left: center.x - w * scale * 0.5,
            right: center.x + w * scale * 0.5,
            top: center.y - h * scale * 0.5,
            bottom: center.y + h * scale * 0.5,
        };
        let s = scale as f32;
        let lines = lines
            .into_iter()
            .map(|(line, baseline, shaped_line)| {
                let left = (width - line.width as f64) * scale * 0.5;
                let dy = baseline * scale;
                let origin = if vertical {
                    Transform::from_row(
                        0.,
                        -s,
                        s,
                        0.,
                        (bounds.left + dy) as f32,
                        (bounds.bottom - left) as f32,
                    )
                } else {
                    Transform::from_row(
                        s,
                        0.,
                        0.,
                        s,
                        (bounds.left + left) as f32,
                        (bounds.top + dy) as f32,
                    )
                };
                (line, origin, shaped_line)
            })
            .collect();
        self.labels.push(ChartLabel {
            kind,
            text,
            bounds,
            vertical,
            rgba: self.color,
            issues: shaped.issues,
            lines,
        });
        Ok(())
    }

    pub(super) fn heading_and_legend(&mut self, round: bool) -> Result<()> {
        let em = self.em;
        if !self.chart.title.is_empty() {
            let center = Point {
                x: self.plot.center().x,
                y: self.plot.top + 0.8 * em,
            };
            self.label(
                LabelKind::Title,
                self.chart.title.clone(),
                center,
                (self.plot.right - self.plot.left, 1.65 * em),
                1.28 * em,
                false,
            )?;
            self.plot.top += em * 2.;
        }
        let Some(position) = self.chart.legend else {
            return Ok(());
        };
        let first = &self.data.series[0];
        let count = if round {
            first.values.len()
        } else {
            self.data.series.len()
        };
        if count == 0 {
            return Ok(());
        }
        let vertical = matches!(position, LegendPosition::Left | LegendPosition::Right);
        let mut band = self.plot;
        let width = band.right - band.left;
        let height = band.bottom - band.top;
        let side = (width * 0.24).min(em * 10.);
        let rows = if vertical {
            count
        } else {
            count.div_ceil((width / (em * 5.)).floor().max(1.) as usize)
        };
        let horizontal = (em * (rows as f64 * 1.25 + 0.4)).min(height * 0.22);
        match position {
            LegendPosition::Left => {
                band.right = band.left + side;
                self.plot.left = band.right + em * 0.5;
            }
            LegendPosition::Right => {
                band.left = band.right - side;
                self.plot.right = band.left - em * 0.5;
            }
            LegendPosition::Top => {
                band.bottom = band.top + horizontal;
                self.plot.top = band.bottom + em * 0.5;
            }
            LegendPosition::Bottom => {
                band.top = band.bottom - horizontal;
                self.plot.bottom = band.top - em * 0.5;
            }
        }
        let columns = count.div_ceil(rows);
        let slot = (band.right - band.left) / columns as f64;
        let step = ((band.bottom - band.top) / rows as f64).min(1.45 * em);
        let top = band.center().y - rows as f64 * step * 0.5;
        for index in 0..count {
            let (hit, name) = if round {
                (
                    ChartHit {
                        series: 0,
                        point: Some(index),
                    },
                    category(first, index),
                )
            } else {
                (
                    ChartHit {
                        series: index,
                        point: None,
                    },
                    self.data.series[index].name.clone(),
                )
            };
            let left = band.left + (index % columns) as f64 * slot;
            let y = top + ((index / columns) as f64 + 0.5) * step;
            let size = (0.68 * em).min(0.65 * step).min(slot * 0.35);
            let key = Rect {
                left,
                right: left + size,
                top: y - size * 0.5,
                bottom: y + size * 0.5,
            };
            self.mark(Shape::Box(key), palette(index), Some(hit))?;
            let available = slot - size * 1.8;
            let center = Point {
                x: left + size * 1.4 + available * 0.5,
                y,
            };
            self.label(
                LabelKind::Legend(hit),
                name,
                center,
                (available, step * 0.9),
                em * 0.85,
                false,
            )?;
        }
        Ok(())
    }
}
