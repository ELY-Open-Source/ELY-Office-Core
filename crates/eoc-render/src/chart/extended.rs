//! Draws the chart kinds of chartex parts. Distances are in logical pixels and come from
//! pictures of Excel 16.0.20625.
use eoc_model::format::{DateSystem, Locale};
use eoc_model::{
    Chart, ChartColor, ChartData, ChartKind, ChartLine, ChartShape, ChartText, ChartTheme,
    DockAlign, Docking, ExtendedChart, ExtendedData, ExtendedKind, ExtendedLabels, ExtendedTitle,
    LabelPosition, LegendPosition, SeriesData, Snapshot, StyledMark, StyledPart,
};
use eoc_text::{ChartWord, Fonts, Paragraph, TextStyle};

use super::ink::{Font, Ink, Pen, corners, formatted};
use super::{
    Builder, ChartForm, ChartHit, ChartLayout, ChartPoint, LabelKind, Point, Rect, Result, Shape,
};
use super::{invalid, text};
use crate::{EMU_PER_LOGICAL_PX, MAX_EMU, RenderError, image};

mod axes;
mod boxes;
mod funnel;
mod names;
mod order;
mod plan;
mod tree;

use plan::{Key, Plan, plan};

const PX_PER_PT: f64 = 4. / 3.;
// Measured on these kinds. Excel gives the older ones other distances, so they share no constants.
const MARGIN: f64 = 7.;
/// Between an axis and the outer end of its labels, without the labels.
const AXIS_ROOM: f64 = 9.;
const TITLE_GAP: f64 = 5.2;
const KEY: f64 = 9.;
const KEY_ROOM: f64 = 15.;
const ROW: f64 = 19.;
const ROW_GAP: f64 = 5.;
const ROW_INSET: [f64; 2] = [7.3, 12.2];
const CONTRAST: f64 = 10.;

struct Painter<'a, 'b> {
    builder: Builder<'a>,
    snapshot: &'b Snapshot,
    chart: &'b ExtendedChart,
}

fn luminance(rgba: [u8; 4]) -> f64 {
    let linear = |byte: u8| {
        let part = f64::from(byte) / 255.;
        if part <= 0.04045 {
            part / 12.92
        } else {
            ((part + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgba[0]) + 0.7152 * linear(rgba[1]) + 0.0722 * linear(rgba[2])
}

/// Excel gives text on a bar ten times the contrast, lighter if it can, and white if neither.
fn readable(background: [u8; 4]) -> [u8; 4] {
    let base = luminance(background) + 0.05;
    let lighter = base * CONTRAST - 0.05;
    let darker = base / CONTRAST - 0.05;
    let wanted = if lighter <= 1. {
        lighter
    } else if darker >= 0. {
        darker
    } else {
        1.
    };
    let part = if wanted <= 0.003_130_8 {
        wanted * 12.92
    } else {
        1.055 * wanted.powf(1. / 2.4) - 0.055
    };
    let byte = (part * 255.).round() as u8;
    [byte, byte, byte, 255]
}

impl Painter<'_, '_> {
    fn font(&self, own: &ChartText, style: &StyledPart) -> Font {
        let em = 9. * PX_PER_PT;
        self.builder.font(&own.within(&style.font), em)
    }

    fn lines(&mut self, text: &str, font: &Font) -> Result<Vec<[f64; 3]>> {
        let mut paragraph = Paragraph::new(MAX_EMU as i64, font.style.size_emu);
        paragraph.compress = false;
        let shaped = (self.builder.fonts).layout(text, &font.style, &[], &paragraph)?;
        let scale = font.em / font.style.size_emu as f64;
        let lines = shaped.lines.iter().map(|line| {
            let metrics = &line.metrics;
            let height = metrics.ascent + metrics.descent + metrics.line_gap;
            [line.advance, height, metrics.line_gap].map(|n| n as f64 * scale)
        });
        Ok(lines.collect())
    }

    fn measure(&mut self, text: &str, font: &Font) -> Result<f64> {
        let lines = self.lines(text, font)?;
        Ok(lines.iter().map(|line| line[0]).fold(0., f64::max))
    }

    /// Width and height of a text, whose lines have the full distance of the font.
    fn size(&mut self, text: &str, font: &Font) -> Result<[f64; 2]> {
        let lines = self.lines(text, font)?;
        Ok([
            lines.iter().map(|line| line[0]).fold(0., f64::max),
            lines.iter().map(|line| line[1]).sum(),
        ])
    }

    fn line_height(&mut self, font: &Font) -> Result<f64> {
        Ok(self.size("0", font)?[1])
    }

    /// `angle` is in degrees with the clock.
    fn write(
        &mut self,
        kind: LabelKind,
        text: &str,
        center: [f64; 2],
        font: &Font,
        angle: f64,
    ) -> Result<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        // Excel puts a tenth of the gap between two lines above the letters.
        let gap = self.lines(text, font)?.first().map_or(0., |line| line[2]);
        let (sin, cos) = angle.to_radians().sin_cos();
        let center = Point {
            x: center[0] - sin * gap / 10.,
            y: center[1] + cos * gap / 10.,
        };
        let free = (f64::from(u16::MAX), f64::from(u16::MAX));
        let builder = &mut self.builder;
        builder.label(kind, text.to_owned(), center, free, font, angle)
    }

    fn pen(&self, line: Option<&ChartLine>) -> Option<Pen> {
        self.builder.pen(line, 1., None)
    }

    fn stroke(&mut self, pen: &Pen, from: [f64; 2], to: [f64; 2]) -> Result<()> {
        let points = [from, to].map(|[x, y]| Point { x, y }).to_vec();
        self.builder.stroke(points, false, pen, None, None)
    }

    fn series_color(&self, index: usize) -> ChartColor {
        let colors = &self.chart.look.style.colors;
        match colors.len() {
            0 => ChartColor::automatic(index),
            count => colors[index % count].clone(),
        }
    }

    /// Fill and line of a bar or key. The first stated look counts, then the style.
    fn mark_look(
        &self,
        own: &[Option<&ChartShape>],
        style: &StyledMark,
        index: usize,
    ) -> (Ink, Option<Pen>) {
        let base = self.series_color(index);
        let automatic = |changes: usize| {
            let color = base.clone().with(&style.changes[changes]);
            let rgba = color.resolve(self.builder.theme);
            rgba.unwrap_or_else(|| super::palette(index))
        };
        let stated = own.iter().flatten().find_map(|shape| shape.fill.as_ref());
        let fill = stated.or(style.shape.fill.as_ref());
        let ink = self.builder.ink(fill, Ink::Solid(automatic(0)));
        let stated = own.iter().flatten().find_map(|shape| shape.line.as_ref());
        let pen = match (stated, &style.shape.line) {
            (Some(line), base) => {
                let color = base.as_ref().map(|_| automatic(1));
                let line = with_line(line, base.as_ref());
                self.builder.pen(Some(&line), 1., color)
            }
            (None, Some(line)) => self.builder.pen(Some(line), 1., Some(automatic(1))),
            (None, None) => None,
        };
        (ink, pen)
    }

    fn word(&self, word: ChartWord) -> String {
        self.builder.fonts.chart_word(word).to_owned()
    }

    fn title_box(&mut self, title: &ExtendedTitle) -> Result<(String, Font, [f64; 2])> {
        let linked = match title.cell {
            Some(cell) => self.snapshot.linked_text(cell)?,
            None => None,
        };
        let text = linked.or_else(|| title.text.clone());
        let text = text.unwrap_or_else(|| self.word(ChartWord::Title));
        let font = self.font(&title.font, &self.chart.look.style.title);
        // An empty title keeps its line.
        let mut size = self.size(&text, &font)?;
        size[1] = size[1].max(self.line_height(&font)?);
        Ok((text, font, size))
    }

    /// Title and legend. What is left is for the axes and the plot.
    fn frame(&mut self, keys: &[Key]) -> Result<Rect> {
        let whole = self.builder.whole;
        let mut outer = Rect {
            left: MARGIN,
            top: MARGIN,
            right: whole.right - MARGIN,
            bottom: whole.bottom - MARGIN,
        };
        let chart = self.chart;
        let legend = chart.legend.as_ref().filter(|_| !keys.is_empty());
        let mut band = 0.;
        if let Some(title) = &chart.title {
            let (text, font, [width, height]) = self.title_box(title)?;
            let reserved = height + TITLE_GAP;
            let beside = legend.is_some_and(|legend| {
                let docking = legend.docking;
                docking.side == LegendPosition::Top && docking.align != title.docking.align
            });
            let middle = if beside {
                let row = self.font(&legend_font(chart), &chart.look.style.legend);
                let block = self.line_height(&row)?.max(ROW) + ROW_INSET[0] + ROW_INSET[1];
                band = reserved.max(block);
                outer.top + (band - TITLE_GAP) / 2.
            } else {
                outer.top + height / 2.
            };
            let x = match title.docking.align {
                DockAlign::Near => outer.left + width / 2.,
                DockAlign::Center => whole.right / 2.,
                DockAlign::Far => outer.right - width / 2.,
            };
            let area = Rect {
                left: x - width / 2.,
                right: x + width / 2.,
                top: middle - height / 2.,
                bottom: middle + height / 2.,
            };
            let look = merged(&title.shape, &chart.look.style.title.shape);
            self.builder.panel(area, &look, 0.)?;
            self.write(LabelKind::Title, &text, [x, middle], &font, 0.)?;
            if !title.docking.overlay && !beside {
                outer.top += reserved;
            }
        }
        if let Some(legend) = legend {
            let docking = legend.docking;
            let taken = self.legend(keys, docking, &legend.shape, outer)?;
            if !docking.overlay {
                match docking.side {
                    LegendPosition::Top => outer.top += taken.max(band),
                    LegendPosition::Bottom => outer.bottom -= taken,
                    LegendPosition::Left => outer.left += taken,
                    LegendPosition::Right | LegendPosition::TopRight => outer.right -= taken,
                }
            } else {
                outer.top += band;
            }
        }
        Ok(outer)
    }

    /// Draws the keys and returns the room that they take from their side.
    fn legend(
        &mut self,
        all: &[Key],
        docking: Docking,
        shape: &ChartShape,
        outer: Rect,
    ) -> Result<f64> {
        // Excel leaves out every further entry without a word.
        let keys = &all[..all.len().min(20)];
        let chart = self.chart;
        let style = &chart.look.style;
        let font = self.font(&legend_font(chart), &style.legend);
        let mut widths = Vec::with_capacity(keys.len());
        for key in keys {
            let name = key.name(self.builder.fonts).to_owned();
            widths.push(self.measure(&name, &font)?);
        }
        let row = self.line_height(&font)?.max(ROW);
        let widest = widths.iter().copied().fold(0., f64::max);
        let wide = matches!(docking.side, LegendPosition::Top | LegendPosition::Bottom);
        const INSET: [f64; 2] = [13., 8.];
        const ITEM_GAP: f64 = 9.8;
        let line: f64 = widths.iter().map(|width| KEY_ROOM + width).sum::<f64>()
            + ITEM_GAP * (widths.len().max(1) - 1) as f64
            + INSET[0]
            + INSET[1];
        let room = outer.right - outer.left;
        // Keys that do not fit beside each other stand in columns of the same width.
        let pitch = KEY_ROOM + widest + ITEM_GAP;
        let columns = if !wide {
            1
        } else if line <= room {
            keys.len()
        } else {
            let most = (room * 0.8 / pitch).floor().max(1.) as usize;
            keys.len().div_ceil(keys.len().div_ceil(most))
        };
        let single = wide && line <= room;
        let total = if single {
            line
        } else {
            INSET[0] + columns as f64 * pitch - ITEM_GAP + INSET[1]
        };
        let room = outer.bottom - outer.top - ROW_INSET[0];
        let fitting = ((room + ROW_GAP) / (row + ROW_GAP)).floor().max(0.) as usize;
        let rows = keys.len().div_ceil(columns.max(1)).min(fitting);
        let tall = (rows as f64 * (row + ROW_GAP) - ROW_GAP).max(0.);
        let (left, top, taken) = match docking.side {
            LegendPosition::Top | LegendPosition::Bottom => {
                let left = match docking.align {
                    DockAlign::Near => outer.left - 1.5,
                    DockAlign::Center => (self.builder.whole.right - total) / 2.,
                    DockAlign::Far => outer.right + 0.5 - total,
                };
                let top = if docking.side == LegendPosition::Top {
                    outer.top + ROW_INSET[0]
                } else {
                    outer.bottom - ROW_INSET[0] - tall
                };
                (left, top, tall + ROW_INSET[0] + ROW_INSET[1])
            }
            side => {
                let top = match docking.align {
                    DockAlign::Near => outer.top + ROW_INSET[0],
                    DockAlign::Center => (outer.top + outer.bottom - tall) / 2.,
                    DockAlign::Far => outer.bottom - ROW_INSET[0] - tall,
                };
                if side == LegendPosition::Left {
                    (outer.left - 1.5, top, total + 2.5)
                } else {
                    (outer.right + 0.5 - total, top, total + 2.5)
                }
            }
        };
        let area = Rect {
            left,
            right: left + total,
            top: top - 7.8,
            bottom: top + tall + 6.2,
        };
        self.builder
            .panel(area, &merged(shape, &style.legend.shape), 0.)?;
        let mut x = left + INSET[0];
        for (index, (key, width)) in keys.iter().zip(widths).enumerate() {
            let place = index / columns.max(1);
            if place >= rows {
                break;
            }
            let middle = top + place as f64 * (row + ROW_GAP) + row / 2.;
            let hit = ChartHit {
                series: key.series,
                point: None,
            };
            let area = Rect {
                left: x,
                right: x + KEY,
                top: middle - KEY / 2.,
                bottom: middle + KEY / 2.,
            };
            let series = &chart.series[key.series];
            let point = key.point.and_then(|point| series.points.get(&point));
            if !key.plain {
                self.bar(area, &[point, Some(&series.shape)], key.color, hit)?;
            }
            let center = [x + KEY_ROOM + width / 2., middle];
            let name = key.name(self.builder.fonts).to_owned();
            self.write(LabelKind::Legend(hit), &name, center, &font, 0.)?;
            x = if single {
                x + KEY_ROOM + width + ITEM_GAP
            } else {
                left + INSET[0] + ((index + 1) % columns) as f64 * pitch
            };
        }
        Ok(taken)
    }

    /// Returns the plain color of the fill.
    fn bar(
        &mut self,
        area: Rect,
        own: &[Option<&ChartShape>],
        color: usize,
        hit: ChartHit,
    ) -> Result<[u8; 4]> {
        let chart = self.chart;
        let (ink, pen) = self.mark_look(own, &chart.look.style.point, color);
        let rgba = ink.plain().unwrap_or([0; 4]);
        let shape = Shape::Polygon(corners(area).to_vec());
        let gradient = ink.gradient(area);
        self.builder
            .filled(shape, rgba, gradient, Some(hit), hit.point)?;
        if let Some(pen) = pen {
            let outline = corners(area).to_vec();
            self.builder
                .stroke(outline, true, &pen, Some(hit), hit.point)?;
        }
        Ok(rgba)
    }

    fn columns(&mut self, plan: &Plan, outer: Rect, data: &[ExtendedData]) -> Result<()> {
        let chart = self.chart;
        let style = &chart.look.style;
        let (mut low, mut high) = (0f64, 0f64);
        for bar in plan.bars.iter().flatten() {
            low = low.min(bar.from).min(bar.to);
            high = high.max(bar.from).max(bar.to);
        }
        let source = data[plan.series].value_format.as_deref();
        // Counts do not take the format of the values they count.
        let counted = matches!(chart.series[plan.series].kind, ExtendedKind::Histogram(_));
        let code = source.filter(|_| !counted).unwrap_or("General");
        let texts: Vec<&str> = plan
            .bars
            .iter()
            .map(|bar| bar.as_ref().map_or("", |bar| bar.name.as_str()))
            .collect();
        let second = plan.shares.as_ref().map(|(line, _)| *line);
        let found = self.axes(plan.series, second, &texts, [low, high], code, outer)?;
        let Some(axes) = found else {
            return Ok(());
        };
        let main = &axes.main.scale;
        let half = half_bar(axes.slot, axes.gap());
        let series = &chart.series[plan.series];
        let mut fills = Vec::with_capacity(plan.bars.len());
        for (index, bar) in plan.bars.iter().enumerate() {
            let Some(bar) = bar else {
                fills.push([0; 4]);
                continue;
            };
            let (a, b) = (axes.y(main, bar.from), axes.y(main, bar.to));
            let area = Rect {
                left: axes.center(index) - half,
                right: axes.center(index) + half,
                top: a.min(b),
                bottom: a.max(b),
            };
            let hit = ChartHit {
                series: plan.series,
                point: Some(index),
            };
            let own = [series.points.get(&(index as u32)), Some(&series.shape)];
            let rgba = self.bar(area, &own, bar.color, hit)?;
            fills.push(rgba);
            self.builder.points.push(ChartPoint {
                series: plan.series,
                point: index,
                kind: ChartKind::Column,
                position: area.center(),
                anchor: Point {
                    x: axes.center(index),
                    y: b,
                },
                rgba,
            });
        }
        if plan.connected
            && let Some(pen) = self.pen(style.connector.shape.line.as_ref())
        {
            let mut last: Option<(usize, f64)> = None;
            for (index, bar) in plan.bars.iter().enumerate() {
                let Some(bar) = bar else { continue };
                if let Some((from, level)) = last {
                    let start = if bar.total { bar.to } else { bar.from };
                    let ends = [level, start].map(|value| axes.y(main, value));
                    let from = [axes.center(from) + half, ends[0]];
                    self.stroke(&pen, from, [axes.center(index) - half, ends[1]])?;
                }
                last = Some((index, bar.to));
            }
        }
        self.axis_lines(&axes)?;
        if let (Some((line, shares)), Some((found, ..))) = (&plan.shares, &axes.other) {
            let own = [Some(&chart.series[*line].shape)];
            let (_, pen) = self.mark_look(&own, &style.point_line, *line);
            if let Some(pen) = pen {
                let points = shares.iter().enumerate().map(|(index, share)| Point {
                    x: axes.center(index),
                    y: axes.y(&found.scale, *share),
                });
                let points: Vec<_> = points.collect();
                let hit = ChartHit {
                    series: *line,
                    point: None,
                };
                if points.len() > 1 {
                    self.builder.stroke(points, false, &pen, Some(hit), None)?;
                }
            }
        }
        if let Some(labels) = &series.labels {
            let place = |index: usize, value: f64| [axes.center(index), axes.y(main, value)];
            let name = &data[plan.series].name;
            self.data_labels(plan, labels, code, name, &fills, half, place)?;
        }
        self.axis_texts(&axes)
    }

    #[expect(clippy::too_many_arguments)]
    fn data_labels(
        &mut self,
        plan: &Plan,
        labels: &ExtendedLabels,
        code: &str,
        name: &str,
        fills: &[[u8; 4]],
        half: f64,
        place: impl Fn(usize, f64) -> [f64; 2],
    ) -> Result<()> {
        let look = &labels.look;
        let style = &self.chart.look.style.labels;
        let font = self.font(&look.text, style);
        let line = self.line_height(&font)?;
        let stated = look.number_format.as_ref().filter(|format| !format.linked);
        let code = stated.map_or(code, |format| format.code.as_str());
        let plot = self.builder.plot;
        let bins = matches!(
            self.chart.series[plan.series].kind,
            ExtendedKind::Histogram(_)
        );
        for (index, bar) in plan.bars.iter().enumerate() {
            let Some(bar) = bar else { continue };
            let value = formatted(bar.value, code, self.builder.locale, self.builder.system)
                .unwrap_or_else(|| bar.value.to_string());
            let parts = text::Parts {
                series: name,
                category: &text::name_or_number(if bins { "" } else { &bar.name }, index),
                value,
                percent: None,
            };
            let separator = look.separator.as_deref().unwrap_or(", ");
            let text = text::data_text(labels.shown, parts, separator);
            let [width, height] = self.size(&text, &font)?;
            let height = height.max(line);
            let ([x, start], [_, end]) = (place(index, bar.from), place(index, bar.to));
            // Away from the start of the bar.
            let outward = if bar.to < bar.from { 1. } else { -1. };
            let (top, bottom) = (start.min(end), start.max(end));
            let middle = (start + end) / 2.;
            let side = half + width / 2.;
            let mut at = match look.position {
                Some(LabelPosition::Center) => [x, middle],
                Some(LabelPosition::InsideEnd) => [x, end - outward * height / 2.],
                Some(LabelPosition::InsideBase) => [x, start + outward * height / 2.],
                Some(LabelPosition::Above) => [x, top - height / 2.],
                Some(LabelPosition::Below) => [x, bottom + height / 2.],
                Some(LabelPosition::Left) => [x - side, middle],
                Some(LabelPosition::Right) => [x + side, middle],
                Some(LabelPosition::BestFit | LabelPosition::OutsideEnd) | None => {
                    [x, end + outward * height / 2.]
                }
            };
            // A label that would leave the plot stands at its edge.
            at[1] = at[1]
                .min(plot.bottom - height / 2.)
                .max(plot.top + height / 2.);
            let inside = at[0] == x && (top..=bottom).contains(&at[1]);
            let mut font = font.clone();
            if inside && look.text.color.is_none() && fills[index][3] == 255 {
                font.rgba = readable(fills[index]);
            }
            let hit = ChartHit {
                series: plan.series,
                point: Some(index),
            };
            let area = Rect {
                left: at[0] - width / 2.,
                right: at[0] + width / 2.,
                top: at[1] - height / 2.,
                bottom: at[1] + height / 2.,
            };
            self.builder
                .panel(area, &merged(&look.shape, &style.shape), 0.)?;
            self.write(LabelKind::Data(hit), &text, at, &font, 0.)?;
        }
        Ok(())
    }
}

/// Half a bar. One pixel of a picture stays free between neighbours.
fn half_bar(slot: f64, gap: f64) -> f64 {
    (slot / (1. + gap) / 2.).min(slot / 2. - 0.33).max(0.25)
}

fn legend_font(chart: &ExtendedChart) -> ChartText {
    let legend = chart.legend.as_ref();
    legend.map(|legend| legend.font.clone()).unwrap_or_default()
}

fn merged(own: &ChartShape, style: &ChartShape) -> ChartShape {
    ChartShape {
        fill: own.fill.clone().or_else(|| style.fill.clone()),
        line: own.line.clone().or_else(|| style.line.clone()),
    }
}

/// What the line does not state comes from the style.
fn with_line(own: &ChartLine, style: Option<&ChartLine>) -> ChartLine {
    let style = style.cloned().unwrap_or_default();
    ChartLine {
        width_emu: own.width_emu.or(style.width_emu),
        fill: own.fill.clone().or(style.fill),
        dash: own.dash.or(style.dash),
    }
}

/// `width` and `height` are in logical pixels.
pub fn extended_layout(
    snapshot: &Snapshot,
    chart: &ExtendedChart,
    theme: Option<&ChartTheme>,
    fonts: &mut Fonts,
    style: &TextStyle,
    width: u32,
    height: u32,
) -> Result<ChartLayout> {
    let scripts = theme.map(|t| &t.scripts);
    let theme = theme.map(|t| &t.theme);
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidGeometry);
    }
    image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)?;
    let cells = snapshot.extended_chart_data(chart)?;
    let series = cells.iter().map(|cells| SeriesData {
        name: cells.name.clone(),
        values: cells.values.clone(),
        categories: cells.categories.clone(),
        outer: Vec::new(),
        category_numbers: None,
        value_format: cells.value_format.clone(),
        category_format: None,
        hidden: Vec::new(),
        errors: Vec::new(),
    });
    let data = ChartData {
        version: snapshot.version(),
        series: series.collect(),
    };
    // The shared builder reads only default text from a classic chart.
    let classic = Chart::new(String::new(), Vec::new());
    let whole = Rect {
        left: 0.,
        top: 0.,
        right: width.into(),
        bottom: height.into(),
    };
    let builder = Builder {
        chart: &classic,
        data: &data,
        fonts,
        style: style.clone(),
        color: [89, 89, 89, 255],
        theme,
        scripts,
        locale: Locale::EnUs,
        system: DateSystem::Excel1900,
        em: style.size_emu as f64 / EMU_PER_LOGICAL_PX as f64,
        whole,
        free: whole,
        colors: Vec::new(),
        plot: whole,
        fields: [None, None],
        axes: [None; 2],
        depth: None,
        grid: None,
        points: Vec::new(),
        labels: Vec::new(),
        marks: Vec::new(),
        buttons: Vec::new(),
        form: ChartForm::Print,
        remaining: image::MAX_PIXEL_BYTES,
    };
    let mut painter = Painter {
        builder,
        snapshot,
        chart,
    };
    let area = merged(&chart.look.area, &chart.look.style.area.shape);
    painter.builder.panel(whole, &area, 0.)?;
    // Excel shows the first visible series, and every one only as boxes.
    let first = chart.series.iter().position(|series| !series.hidden);
    let first = first.ok_or_else(invalid)?;
    let frame_marks;
    match chart.series[first].kind {
        ExtendedKind::BoxWhisker(_) => {
            let outer = painter.frame(&painter.box_keys(&cells))?;
            frame_marks = painter.builder.marks.len();
            painter.boxes(outer, &cells)?;
        }
        ExtendedKind::Treemap(_) | ExtendedKind::Sunburst => {
            let outer = painter.frame(&painter.tree_keys(first, &cells[first]))?;
            frame_marks = painter.builder.marks.len();
            if let ExtendedKind::Treemap(groups) = chart.series[first].kind {
                painter.treemap(first, groups, outer, &cells[first])?;
            } else {
                painter.sunburst(first, outer, &cells[first])?;
            }
        }
        ExtendedKind::Funnel => {
            let key = Key::series(cells[first].name.clone(), first).painted(0, None);
            let outer = painter.frame(&[key])?;
            frame_marks = painter.builder.marks.len();
            painter.funnel(first, outer, &cells[first])?;
        }
        _ => {
            let plan = plan(chart, &cells)?;
            let outer = painter.frame(&plan.keys)?;
            frame_marks = painter.builder.marks.len();
            painter.columns(&plan, outer, &cells)?;
        }
    }
    let Builder {
        plot,
        points,
        labels,
        marks,
        remaining,
        ..
    } = painter.builder;
    Ok(ChartLayout {
        width,
        height,
        data,
        plot,
        axes: [None; 2],
        points,
        labels,
        marks,
        frame_marks,
        white: area.fill.is_none(),
        complete: true,
        buttons: Vec::new(),
        layout_bytes: image::MAX_PIXEL_BYTES - remaining,
    })
}
