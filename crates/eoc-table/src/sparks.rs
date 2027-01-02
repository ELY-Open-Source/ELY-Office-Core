//! Sparklines as Microsoft Excel 16.0.20625 prints them. bench/office/excel_sparklines.ps1 holds the
//! cases that these rules were measured on.
use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, EMU_PER_PT, Location, Snapshot, SparkColor,
    SparkGaps, SparkKind, SparkLimit, SparkLook, Sparkline, Table,
};
use eoc_render::{CellScene, CellShape, Rect, RenderError};

use crate::workbook::{last_value, table};

type Result<T> = std::result::Result<T, RenderError>;

/// Excel lays pages out in this part of an inch.
const UNIT: f64 = 914_400. / 600.;
const SIDE: f64 = 8. * UNIT;
const EDGE: f64 = 16. * UNIT;
/// Lines may pass the lowest value by this much.
const BELOW: f64 = 6. * UNIT;
/// A pixel of a line on paper.
const PIXEL: f64 = 8. * UNIT;
/// Fills lie this far to the right of and below the edges that sparklines keep to.
const OFFSET: f64 = 4. * UNIT;
/// A scale that Excel chooses itself leaves this part of its range beyond values of one sign.
const MARGIN: f64 = 0.01;
/// The steps of columns are this much wider than the columns.
const SPREAD: f64 = 1.4;
/// Cells of one source that are read.
const MAX_POINTS: u64 = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Point {
    Value(f64),
    Gap,
    /// A line passes over it.
    Bridge,
}

impl Point {
    fn value(self) -> Option<f64> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }
}

/// One sparkline with its numbers, ready to be drawn in any frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Spark {
    look: Arc<SparkLook>,
    points: Vec<Point>,
    low: f64,
    high: f64,
    /// Colors of the points that stand out.
    marks: Vec<Option<[u8; 3]>>,
    series: [u8; 3],
    axis: [u8; 3],
}

/// The sparklines of some cells, and those whose numbers cannot be read.
#[derive(Clone, Debug, Default)]
pub struct Sparks {
    pub shown: BTreeMap<(u32, u32), Arc<Spark>>,
    pub lost: Vec<Location>,
}

fn points(snapshot: &Snapshot, source: CellRange, look: &SparkLook) -> Option<Vec<Point>> {
    let count = u64::from(source.row_count) * u64::from(source.column_count);
    if count > MAX_POINTS {
        return None;
    }
    let data = table(snapshot.model(), source.table).ok()?;
    let grid = data.grid();
    let hidden = |row, column| {
        !look.hidden_cells
            && grid.is_some_and(|g| g.rows.is_hidden(row) || g.columns.is_hidden(column))
    };
    let rows = source.first_row..source.first_row.checked_add(source.row_count)?;
    let columns = source.first_column..source.first_column.checked_add(source.column_count)?;
    let cells = rows.flat_map(|row| columns.clone().map(move |column| (row, column)));
    let shown = cells.filter(|&(row, column)| !hidden(row, column));
    let points = shown.map(|(row, column)| {
        let at = CellAddress {
            table: source.table,
            row,
            column,
        };
        let held = last_value(snapshot, at);
        match held.unwrap_or_else(|| input(data, row, column)) {
            CalculatedValue::Number(value) => Point::Value(value),
            CalculatedValue::Boolean(value) => Point::Value(f64::from(u8::from(value))),
            CalculatedValue::Text(_) => Point::Value(0.),
            CalculatedValue::Error(_) => Point::Bridge,
            CalculatedValue::Blank => match look.gaps {
                SparkGaps::Gap => Point::Gap,
                SparkGaps::Zero => Point::Value(0.),
                SparkGaps::Connect => Point::Bridge,
            },
        }
    });
    Some(points.collect())
}

fn input(data: &Table, row: u32, column: u32) -> CalculatedValue {
    match data.value(row, column) {
        CellValue::Number(value) => CalculatedValue::Number(value),
        CellValue::Boolean(value) => CalculatedValue::Boolean(value),
        CellValue::Text(text) => CalculatedValue::Text(text),
        CellValue::Error(error) => CalculatedValue::Error(error),
        CellValue::Blank | CellValue::Formula(_) => CalculatedValue::Blank,
    }
}

/// The smallest and the largest value.
fn extent(points: &[Point]) -> Option<[f64; 2]> {
    let values = points.iter().filter_map(|point| point.value());
    values.fold(None, |known, value| {
        let [low, high] = known.unwrap_or([value; 2]);
        Some([low.min(value), high.max(value)])
    })
}

fn look(spark: &Sparkline) -> Arc<SparkLook> {
    spark.look.clone().unwrap_or_default()
}

impl Sparks {
    /// Reads the sparklines of the cells that `wanted` accepts.
    pub fn new(
        snapshot: &Snapshot,
        data: &Table,
        mut wanted: impl FnMut(u32, u32) -> bool,
    ) -> Result<Self> {
        let all = &data.annotations().sparklines;
        let mut result = Self::default();
        let mut groups: BTreeMap<*const SparkLook, Option<[f64; 2]>> = BTreeMap::new();
        for spark in all {
            let at = spark.anchor;
            if !wanted(at.row, at.column) {
                continue;
            }
            eoc_model::tasks::checkpoint()?;
            let look = look(spark);
            let Some(points) = points(snapshot, spark.source, &look) else {
                result.lost.push(Location::Cells(CellRange {
                    table: at.table,
                    first_row: at.row,
                    first_column: at.column,
                    row_count: 1,
                    column_count: 1,
                }));
                continue;
            };
            let Some(own) = extent(&points) else {
                continue;
            };
            let mut shared = own;
            if let (Some(key), true) = (
                &spark.look,
                [look.low, look.high].contains(&SparkLimit::Group),
            ) {
                let group = groups.entry(Arc::as_ptr(key)).or_insert_with(|| {
                    let same = all.iter().filter(|other| {
                        let other = other.look.as_ref();
                        other.is_some_and(|other| Arc::ptr_eq(other, key))
                    });
                    same.filter_map(|other| extent(&self::points(snapshot, other.source, key)?))
                        .reduce(|[a, b], [c, d]| [a.min(c), b.max(d)])
                });
                shared = group.unwrap_or(own);
            }
            let end = |limit, side: usize| match limit {
                SparkLimit::Own => own[side],
                SparkLimit::Group => shared[side],
                SparkLimit::Fixed(value) => value.get(),
            };
            let (mut low, mut high) = (end(look.low, 0), end(look.high, 1));
            // Equal values get a range from zero.
            if low == high {
                match low {
                    v if v > 0. => low = 0.,
                    v if v < 0. => high = 0.,
                    _ => (low, high) = (-1., 1.),
                }
            } else {
                let margin = (high - low) * MARGIN;
                let chosen = |limit| !matches!(limit, SparkLimit::Fixed(_));
                if low > 0. && chosen(look.low) {
                    low -= margin;
                } else if high < 0. && chosen(look.high) {
                    high += margin;
                }
            }
            let model = snapshot.model();
            let rgb = |color: SparkColor| color.rgb(model);
            let held = |point: &Point| point.value().is_some();
            let (first, last) = (points.iter().position(held), points.iter().rposition(held));
            let marks = points.iter().enumerate().map(|(index, point)| {
                let value = point.value()?;
                let color = look
                    .highest
                    .filter(|_| value == own[1])
                    .or(look.lowest.filter(|_| value == own[0]))
                    .or(look.first.filter(|_| first == Some(index)))
                    .or(look.last.filter(|_| last == Some(index)))
                    .or(look.negative.filter(|_| value < 0.))
                    .or(look.markers.filter(|_| look.kind == SparkKind::Line));
                color.map(rgb)
            });
            let spark = Spark {
                marks: marks.collect(),
                series: rgb(look.series),
                axis: rgb(look.axis_color),
                look,
                points,
                low,
                high,
            };
            result.shown.insert((at.row, at.column), Arc::new(spark));
        }
        Ok(result)
    }
}

/// The outline of a line with mitered corners and flat ends.
fn stroke(points: &[[f64; 2]], half: f64) -> Vec<[f64; 2]> {
    let normals: Vec<_> = points
        .windows(2)
        .map(|pair| {
            let ([x0, y0], [x1, y1]) = (pair[0], pair[1]);
            let length = (x1 - x0).hypot(y1 - y0);
            [(y0 - y1) / length, (x1 - x0) / length]
        })
        .collect();
    let mut sides = [Vec::new(), Vec::new()];
    for (side, out) in [1., -1.].into_iter().zip(&mut sides) {
        for (index, &[x, y]) in points.iter().enumerate() {
            let before = index.checked_sub(1).map(|index| normals[index]);
            let after = normals.get(index).copied();
            let [a, b] = [before.or(after), after.or(before)].map(Option::unwrap_or_default);
            let straight = 1. + a[0] * b[0] + a[1] * b[1];
            let mut push = |[u, v]: [f64; 2]| out.push([x + u * half * side, y + v * half * side]);
            // A corner sharper than this would end in a long point.
            if straight < 0.2 {
                push(a);
                push(b);
            } else {
                push([(a[0] + b[0]) / straight, (a[1] + b[1]) / straight]);
            }
        }
    }
    let [mut outline, back] = sides;
    outline.extend(back.into_iter().rev());
    outline
}

/// Width of a marker in pixels.
fn marker(weight: f64) -> f64 {
    match weight {
        w if w < 1.5 => 3.,
        w if w < 2. => 4.,
        w => w.floor() + 4.,
    }
}

fn rectangle([left, top, right, bottom]: [f64; 4]) -> Vec<[f64; 2]> {
    vec![[left, top], [right, top], [right, bottom], [left, bottom]]
}

impl Spark {
    /// `scale` is the number of surface units per EMU of the sheet. `settled` is one where the scene is
    /// moved with its fills afterwards, and zero elsewhere.
    pub(crate) fn draw(
        &self,
        cell: &Rect,
        clip: &Rect,
        [scale, settled]: [f64; 2],
        scene: &mut CellScene,
    ) {
        let shift = settled * OFFSET;
        let [left, right] =
            [cell.left + SIDE * scale, cell.right - SIDE * scale].map(|x| x - shift);
        let [top, bottom] =
            [cell.top + EDGE * scale, cell.bottom - EDGE * scale].map(|y| y - shift);
        if left >= right || top >= bottom || self.low >= self.high {
            return;
        }
        let step = (right - left) / self.points.len() as f64;
        let place = |index: usize| {
            let index = if self.look.backwards {
                self.points.len() - 1 - index
            } else {
                index
            };
            left + step * (index as f64 + 0.5)
        };
        let share = |value: f64| (value - self.low) / (self.high - self.low);
        let height = |value: f64| bottom - share(value) * (bottom - top);
        let mut add = |corners, rgb, clip: Rect| {
            if clip.left < clip.right && clip.top < clip.bottom {
                scene.shapes.push(CellShape { corners, rgb, clip });
            }
        };
        let middle = (top + bottom) / 2.;
        let zero = match self.look.kind {
            SparkKind::WinLoss => Some(middle),
            _ => (self.low <= 0. && self.high >= 0.).then(|| height(0.)),
        };
        let half = PIXEL * scale / 2.;
        let axis = zero
            .filter(|_| self.look.axis)
            .map(|y| rectangle([left, y - half, right, y + half]));
        if self.look.kind != SparkKind::Line {
            let width = step / SPREAD;
            let base = height(0_f64.clamp(self.low, self.high));
            for (index, point) in self.points.iter().enumerate() {
                let Some(value) = point.value().filter(|value| *value != 0.) else {
                    continue;
                };
                let end = match self.look.kind {
                    SparkKind::WinLoss if value > 0. => top,
                    SparkKind::WinLoss => bottom,
                    _ => height(value.clamp(self.low, self.high)),
                };
                let from = if self.look.kind == SparkKind::WinLoss {
                    middle
                } else {
                    base
                };
                let [mut upper, mut lower] = [from.min(end), from.max(end)];
                if upper == lower {
                    continue;
                }
                // Columns are at least one unit long.
                if end < from {
                    upper = upper.min(from - UNIT * scale);
                } else {
                    lower = lower.max(from + UNIT * scale);
                }
                let x = place(index) - width / 2.;
                let rgb = self.marks[index].unwrap_or(self.series);
                add(rectangle([x, upper, x + width, lower]), rgb, *clip);
            }
            if let Some(axis) = axis {
                add(axis, self.axis, *clip);
            }
            return;
        }
        if let Some(axis) = axis {
            add(axis, self.axis, *clip);
        }
        let plot = Rect {
            left: clip.left,
            top: clip.top.max(top),
            right: clip.right,
            bottom: clip.bottom.min(bottom + BELOW * scale),
        };
        let weight = self.look.weight.get();
        let thick = weight * EMU_PER_PT as f64 * scale;
        let mut run = Vec::new();
        let count = self.points.len();
        for index in 0..=count {
            let point = self.points.get(index).copied().unwrap_or(Point::Gap);
            match point {
                Point::Value(value) => run.push([place(index), height(value)]),
                Point::Bridge => {}
                Point::Gap => {
                    if run.len() > 1 && thick > 0. {
                        add(stroke(&run, thick / 2.), self.series, plot);
                    }
                    run.clear();
                }
            }
        }
        let size = marker(weight) * PIXEL * scale / 2.;
        for (index, (point, mark)) in self.points.iter().zip(&self.marks).enumerate() {
            let (Some(value), Some(rgb)) = (point.value(), mark) else {
                continue;
            };
            if (self.low..=self.high).contains(&value) {
                let (x, y) = (place(index), height(value));
                let corners = vec![[x, y - size], [x + size, y], [x, y + size], [x - size, y]];
                add(corners, *rgb, *clip);
            }
        }
    }
}
