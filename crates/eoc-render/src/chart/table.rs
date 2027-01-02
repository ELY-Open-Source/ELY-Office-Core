//! The table of values below a chart. Its distances are those of Excel 16.0.20625.

use super::text::Entry;
use super::{Builder, ChartAxes, ChartHit, ChartKind, LabelKind, Point, Rect, Result, Shape};
use super::{axes::Domain, ink, ink::Ink, invalid};
use eoc_model::{Chart, DataTable};

/// Points that a row and the row of the categories are higher than their lines.
const ROW: f64 = 3.37;
const HEADING: f64 = 2.85;
/// Points on either side of a name.
const BEFORE: f64 = 1.9;
const AFTER: f64 = 2.6;
/// Where names start behind the sample of a line, in points.
const LONG: f64 = 24.4;
/// Categories break into lines at this part of their column.
const BREAK: f64 = 0.75;
/// Points that the table stands closer to the frame on the left and below an upright chart.
pub(super) const LEAD: f64 = 6.;
/// Points between the labels of a level value axis and the table.
pub(super) const BELOW_VALUES: f64 = 7.5;

struct Row {
    series: usize,
    height: f64,
}

/// A table that has its size but no place yet.
pub(super) struct Grid {
    rows: Vec<Row>,
    /// The place of a category on its axis and its lines.
    categories: Vec<(f64, String)>,
    heading: f64,
    /// Where names start in their column, and its width.
    start: f64,
    names: f64,
    right: f64,
    /// From the plot area to the table.
    pub gap: f64,
    font: ink::Font,
}

impl Grid {
    pub fn height(&self) -> f64 {
        self.heading + self.rows.iter().map(|row| row.height).sum::<f64>()
    }
}

/// A plain number with as many digits as its cell has room for.
fn shorter(value: f64) -> impl Iterator<Item = String> {
    let whole = value.to_string();
    let digits = whole.split_once('.').map_or(0, |(_, part)| part.len());
    let fewer = (0..digits).rev().map(move |n| format!("{value:.n$}"));
    std::iter::once(whole).chain(fewer)
}

/// The table of a chart that can show one.
fn data_table(chart: &Chart) -> Option<&DataTable> {
    let bound = |kind| {
        use ChartKind::{Area, Bar, Column, Line};
        matches!(kind, Area | Bar | Column | Line)
    };
    let flat = chart.look.view.is_none() && chart.series.iter().all(|s| bound(s.kind));
    chart.look.table.as_ref().filter(|_| flat)
}

/// Makes room for the table. Its column of names decides where the plot area starts.
pub(super) fn place_table(axes: ChartAxes, outer: Rect, grid: &Grid, lead: f64, area: &mut Rect) {
    let lead = if axes.horizontal { 0. } else { lead };
    area.left = outer.left + lead + grid.names;
    area.bottom += lead - grid.height();
}

impl Builder<'_> {
    /// Text in lines of at most this width. Long words break between any two characters.
    fn broken(&mut self, text: &str, width: f64, font: &ink::Font) -> Result<String> {
        let mut lines = vec![String::new()];
        for word in text.split_inclusive(' ') {
            let line = lines.last().ok_or_else(invalid)?;
            let longer = format!("{line}{word}");
            if self.measure(longer.trim_end(), font)?.0 * font.em <= width {
                lines.pop();
                lines.push(longer);
                continue;
            }
            if self.measure(word.trim_end(), font)?.0 * font.em <= width {
                lines.push(word.to_owned());
                continue;
            }
            if !line.is_empty() {
                lines.push(String::new());
            }
            for letter in word.chars() {
                let line = lines.last_mut().ok_or_else(invalid)?;
                let longer = format!("{line}{letter}");
                if !line.is_empty() && self.measure(longer.trim_end(), font)?.0 * font.em > width {
                    lines.push(letter.to_string());
                } else {
                    *line = longer;
                }
            }
        }
        lines.retain(|line| !line.trim().is_empty());
        let lines: Vec<_> = lines.iter().map(|line| line.trim_end()).collect();
        Ok(lines.join("\n"))
    }

    /// The table below the plot area, whose categories take the place of the axis labels.
    pub(super) fn measure_table(
        &mut self,
        axes: ChartAxes,
        outer: Rect,
        labels: Vec<(f64, String)>,
    ) -> Result<Option<Grid>> {
        let Some(table) = data_table(self.chart) else {
            return Ok(None);
        };
        let keys = table.keys;
        let mut font = self.font(&table.text, self.em * 0.8);
        font.angle = None;
        let pt = self.pt();
        let data = self.data;
        let mut rows = Vec::with_capacity(data.series.len());
        let mut widest = 0_f64;
        for series in self.listed(true) {
            let row = &data.series[series];
            let (wide, line) = self.measure(&row.name, &font)?;
            let digits = self.measure("0", &font)?.1;
            widest = widest.max(wide * font.em);
            rows.push(Row {
                series,
                height: line.max(digits) * font.em + ROW * pt,
            });
        }
        let start = match (keys, self.long_keys()) {
            (false, _) => BEFORE * pt,
            (true, true) => LONG * pt,
            (true, false) => 1.1 * font.em + 0.4 * pt,
        };
        let names = start + widest + AFTER * pt;
        let left = outer.left + if axes.horizontal { 0. } else { LEAD * pt } + names;
        let column = (outer.right - left) / axes.category_span();
        let mut categories = Vec::with_capacity(labels.len());
        let mut high = 0_f64;
        for (place, text) in labels {
            let text = self.broken(&text, BREAK * column, &font)?;
            let count = text.lines().count() as f64;
            high = high.max(count * self.measure(&text.replace('\n', " "), &font)?.1);
            categories.push((place, text));
        }
        Ok(Some(Grid {
            rows,
            categories,
            heading: high * font.em + HEADING * pt,
            start,
            names,
            right: outer.right,
            gap: 0.,
            font,
        }))
    }

    fn long_keys(&self) -> bool {
        let mut series = self.chart.series.iter();
        series.any(|s| matches!(s.kind, ChartKind::Line | ChartKind::Scatter))
    }

    pub(super) fn table(&mut self, axes: ChartAxes, grid: &Grid) -> Result<()> {
        let Some(table) = data_table(self.chart) else {
            return Ok(());
        };
        let plot = self.plot;
        let top = plot.bottom + grid.gap;
        let left = plot.left - grid.names;
        // Below lying bars the table is wider than the plot area.
        let right = if axes.horizontal {
            grid.right
        } else {
            plot.right
        };
        let first = top + grid.heading;
        let bottom = top + grid.height();
        if let Some(rgba) = self.ink(table.shape.fill.as_ref(), Ink::None).plain() {
            let area = Rect {
                left,
                top: first,
                right,
                bottom,
            };
            self.filled(Shape::Box(area), rgba, None, None, None)?;
        }
        let count = axes.category_span();
        let lowest = if axes.horizontal {
            axes.y_min
        } else {
            axes.x_min
        };
        let turned = axes.x_reversed && !axes.horizontal;
        let across = |place: f64| {
            let part = (place - lowest) / count;
            let part = if turned { 1. - part } else { part };
            plot.left + (right - plot.left) * part
        };
        let black = Some([0, 0, 0, 255]);
        let pen = self.pen(table.shape.line.as_ref(), 0.75 * ink::PX_PER_PT, black);
        let mut lines = Vec::new();
        let level = |from: f64, y: f64| [Point { x: from, y }, Point { x: right, y }];
        let upright = |x: f64, from: f64| [Point { x, y: from }, Point { x, y: bottom }];
        if table.outline {
            lines.extend([level(left, first), level(left, bottom)]);
            lines.extend([
                upright(left, first),
                upright(plot.left, top),
                upright(right, top),
            ]);
        }
        if table.vertical {
            let inner = (1..count.round() as usize).map(|n| lowest + n as f64);
            lines.extend(inner.map(|place| upright(across(place), top)));
        }
        let mut middles = Vec::with_capacity(grid.rows.len());
        let mut y = first;
        for row in &grid.rows {
            if table.horizontal && y > first {
                lines.push(level(left, y));
            }
            middles.push(y + 0.5 * row.height);
            y += row.height;
        }
        let wide = (right - plot.left) / count;
        let keys = table.keys;
        let centers: Vec<_> = grid.categories.iter().map(|(at, _)| across(*at)).collect();
        let places = self.table_places()?;
        let cells: Vec<Vec<(f64, usize)>> = places
            .into_iter()
            .map(|row| row.into_iter().map(|(at, i)| (across(at), i)).collect())
            .collect();
        if let Some(pen) = pen {
            for line in lines {
                self.stroke(line.to_vec(), false, &pen, None, None)?;
            }
        }
        let tick = LabelKind::Tick {
            secondary: false,
            x: !axes.horizontal,
        };
        for ((_, text), x) in grid.categories.iter().zip(centers) {
            let center = Point {
                x,
                y: top + 0.5 * grid.heading,
            };
            let slot = (wide, 1.5 * grid.heading);
            self.label(tick, text.clone(), center, slot, &grid.font, 0.)?;
        }
        for (row, middle) in grid.rows.iter().zip(middles) {
            self.table_name(grid, row, left, middle, keys)?;
            for &(x, point) in &cells[row.series] {
                self.table_value(grid, row, point, Point { x, y: middle }, wide)?;
            }
        }
        Ok(())
    }

    /// The places of the shown points of every series on the category axis.
    fn table_places(&self) -> Result<Vec<Vec<(f64, usize)>>> {
        let (domain, _) = self.category_field(false)?;
        let places = |row: &eoc_model::SeriesData| {
            let shown = (0..row.values.len()).filter(|&i| !row.is_hidden(i));
            let place = |(rank, i): (usize, usize)| {
                let number = row.category_numbers.as_ref().and_then(|v| *v.get(i)?);
                let at = match domain {
                    Domain::Numbers => None,
                    _ => domain.place(rank, number),
                };
                Some((at?, i))
            };
            shown.enumerate().filter_map(place).collect()
        };
        Ok(self.data.series.iter().map(places).collect())
    }

    fn table_name(
        &mut self,
        grid: &Grid,
        row: &Row,
        left: f64,
        middle: f64,
        keys: bool,
    ) -> Result<()> {
        let pt = self.pt();
        let font = &grid.font;
        let name = self.data.series[row.series].name.clone();
        let hit = ChartHit {
            series: row.series,
            point: None,
        };
        let size = 0.5494 * font.em;
        if keys {
            let (from, to) = if self.long_keys() {
                (9.1 * pt, 16.3 * pt)
            } else {
                let from = 0.2744 * font.em + 0.75 * pt;
                (from, from + size)
            };
            let area = Rect {
                left: left + from,
                top: middle - 0.5 * size,
                right: left + to,
                bottom: middle + 0.5 * size,
            };
            let entry = Entry {
                hit,
                name: String::new(),
                trend: false,
            };
            self.key(&entry, area)?;
        }
        let wide = self.measure(&name, font)?.0 * font.em;
        let center = Point {
            x: left + grid.start + 0.5 * wide,
            y: middle,
        };
        let slot = (wide * 1.01 + pt, 1.5 * row.height);
        self.label(LabelKind::Legend(hit), name, center, slot, font, 0.)
    }

    fn table_value(
        &mut self,
        grid: &Grid,
        row: &Row,
        point: usize,
        center: Point,
        wide: f64,
    ) -> Result<()> {
        let source = &self.data.series[row.series];
        let Some(value) = source.values[point] else {
            return Ok(());
        };
        let code = source.value_format.as_deref().filter(|&c| c != "General");
        let text = code.and_then(|code| ink::formatted(value, code, self.locale, self.system));
        let text = match text {
            Some(text) => text,
            None => {
                let mut chosen = String::new();
                for text in shorter(value) {
                    let fits = self.measure(&text, &grid.font)?.0 * grid.font.em <= wide;
                    chosen = text;
                    if fits {
                        break;
                    }
                }
                chosen
            }
        };
        let hit = ChartHit {
            series: row.series,
            point: Some(point),
        };
        let slot = (wide, 1.5 * row.height);
        self.label(LabelKind::Data(hit), text, center, slot, &grid.font, 0.)
    }
}
