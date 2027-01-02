//! Resolved fills and borders of the shown cells. The grid and the printed page both use this.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    BorderLine, CellBorders, CellFill, RuleBorders, RuleFill, RuleLine, Table, TableLooks,
    WorksheetGrid,
};
use eoc_render::{CellArea, CellLine, CellScene, LineRun, MergeIndex, Rect, RenderError};

use crate::grid::{Axis, CheckBoxes};
use crate::rules::CellMark;
use crate::sparks::Spark;

mod marks;
mod slants;

use slants::{Slant, Slants};

type Result<T> = std::result::Result<T, RenderError>;

const MAX_CELLS: usize = 1 << 20;

/// A shown row or column. `lead` lies before `trail` in sheet order, also when columns mirror.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Track {
    pub index: u32,
    pub lead: f64,
    pub trail: f64,
}

pub(crate) struct Tracks<'a> {
    pub axis: &'a Axis,
    /// Surface units per EMU of the sheet, negative when mirrored.
    pub scale: f64,
    pub shown: Vec<Track>,
    /// The nearest tracks outside the surface, whose borders share its outer edges.
    pub around: [Option<u32>; 2],
    /// The first edge has no room before it.
    pub inside: bool,
    /// Everything drawn is moved to where Excel prints fills, which sparklines do not follow.
    pub settled: bool,
}

impl Tracks<'_> {
    // Extends past the surface, so a clipped merge keeps its own frame.
    fn frame(&self, track: &Track, start: u32, end: u32) -> [f64; 2] {
        let origin = self.axis.edge(track.index) as f64;
        let at = |index| track.lead + (self.axis.edge(index) as f64 - origin) * self.scale;
        let (a, b) = (at(start), at(end));
        [a.min(b), a.max(b)]
    }

    fn bounds(&self) -> [f64; 2] {
        self.shown
            .iter()
            .flat_map(|t| [t.lead, t.trail])
            .fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], v| {
                [low.min(v), high.max(v)]
            })
    }

    pub(crate) fn origin(&self) -> f64 {
        let first = self.shown[0];
        first.lead - self.axis.edge(first.index) as f64 * self.scale
    }

    fn neighbor(&self, edge: usize) -> [Option<u32>; 2] {
        let at = |i: usize| self.shown.get(i).map(|t| t.index);
        [
            edge.checked_sub(1).map_or(self.around[0], at),
            at(edge).or(self.around[1]),
        ]
    }

    fn at(&self, edge: usize) -> f64 {
        self.shown
            .get(edge)
            .map_or_else(|| self.shown[edge - 1].trail, |t| t.lead)
    }
}

/// What conditional formats and sparklines add to one cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellOverlay {
    /// Goes over the cell's own fill.
    pub fill: Option<RuleFill<[u8; 3]>>,
    /// The lines of conditional formats go before all others.
    pub borders: RuleBorders<[u8; 3]>,
    pub mark: CellMark,
    /// Type size of the cell in EMU, which icons follow.
    pub size: i64,
    pub spark: Option<Arc<Spark>>,
}

struct Lines<'a> {
    grid: &'a WorksheetGrid,
    tables: &'a TableLooks<'a>,
    merges: &'a MergeIndex,
    /// By the first cell of a merge.
    ruled: BTreeMap<(u32, u32), RuleBorders<[u8; 3]>>,
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

impl Lines<'_> {
    fn borders(&self, row: u32, column: u32) -> CellBorders {
        self.grid
            .look(row, column)
            .map(|look| look.borders)
            .unwrap_or_default()
    }

    fn side(&self, row: u32, column: u32, side: Side) -> Option<BorderLine> {
        let (mut r, mut c) = (row, column);
        if let Some((rows, columns)) = self.merges.region(row, column) {
            if self.grid.anchor_borders {
                (r, c) = (rows.start, columns.start);
            } else {
                match side {
                    Side::Left => c = columns.start,
                    Side::Top => r = rows.start,
                    Side::Right => c = columns.end - 1,
                    Side::Bottom => r = rows.end - 1,
                }
            }
        }
        let borders = self.borders(r, c);
        match side {
            Side::Left => borders.left,
            Side::Top => borders.top,
            Side::Right => borders.right,
            Side::Bottom => borders.bottom,
        }
    }

    fn ruled(&self, at: (u32, u32), side: Side) -> RuleLine<[u8; 3]> {
        let borders = self.ruled.get(&self.merges.anchor(at.0, at.1))?;
        match side {
            Side::Left => borders.left,
            Side::Top => borders.top,
            Side::Right => borders.right,
            Side::Bottom => borders.bottom,
        }
    }

    // `first` precedes `second` along the crossed axis. An edge inside one merge has no line.
    fn between(
        &self,
        first: Option<(u32, u32)>,
        second: Option<(u32, u32)>,
        sides: [Side; 2],
    ) -> Option<BorderLine> {
        if let (Some(a), Some(b)) = (first, second)
            && self.merges.region(a.0, a.1).is_some()
            && self.merges.anchor(a.0, a.1) == self.merges.anchor(b.0, b.1)
        {
            return None;
        }
        let ends = [(first, sides[0]), (second, sides[1])];
        let ruled = ends.map(|(at, side)| self.ruled(at?, side));
        // A rule's side without a line also hides the cell's own one.
        let [first, second] = [0, 1].map(|end| ends[end].0.filter(|_| ruled[end].is_none()));
        BorderLine::resolve(ruled[0].flatten(), ruled[1].flatten())
            .or_else(|| {
                BorderLine::resolve(
                    first.and_then(|(r, c)| self.side(r, c, sides[0])),
                    second.and_then(|(r, c)| self.side(r, c, sides[1])),
                )
            })
            .or_else(|| {
                self.tables
                    .line(first, second, matches!(sides[0], Side::Bottom))
            })
    }
}

fn wider(lines: [Option<BorderLine>; 2]) -> u32 {
    lines
        .into_iter()
        .flatten()
        .map(|line| line.width_emu)
        .max()
        .unwrap_or(0)
}

fn filling(
    grid: &WorksheetGrid,
    tables: &TableLooks<'_>,
    (row, column): (u32, u32),
    overlay: Option<&RuleFill<[u8; 3]>>,
) -> Option<CellFill> {
    let own = grid.look(row, column).and_then(|look| look.fill.clone());
    let own = own.or_else(|| tables.fill(row, column).map(CellFill::Solid));
    match overlay {
        Some(ruled) => ruled.over(own.as_ref()),
        None => own,
    }
}

/// `gridline` separates the cells without a fill where no border does.
/// The color beside the check boxes is the ink of cells without one.
pub(crate) fn scene(
    table: &Table,
    tables: &TableLooks<'_>,
    merges: &MergeIndex,
    [rows, columns]: [&Tracks<'_>; 2],
    gridline: Option<BorderLine>,
    (boxes, ink): (&CheckBoxes, [u8; 3]),
    mut conditional: impl FnMut(u32, u32) -> Option<CellOverlay>,
) -> Result<CellScene> {
    let (height, width) = (rows.shown.len(), columns.shown.len());
    if height == 0 || width == 0 {
        return Ok(CellScene::default());
    }
    let mut scene = CellScene {
        origin: [columns.origin(), rows.origin()],
        ..CellScene::default()
    };
    if height
        .checked_mul(width)
        .is_none_or(|count| count > MAX_CELLS)
    {
        return Err(RenderError::ResourceLimit);
    }
    let default = WorksheetGrid::default();
    let grid = table.grid().unwrap_or(&default);
    let [left, right] = columns.bounds();
    let [top, bottom] = rows.bounds();
    let mut diagonals = Vec::new();
    let mut marks = Vec::new();
    let mut filled = BTreeSet::new();
    let leaning = grid
        .looks()
        .any(|(_, _, look)| slants::lean(look).is_some());
    let mut slants = Slants::new(grid, merges, [rows, columns]);
    let mut ruled = BTreeMap::new();
    for (i, row) in rows.shown.iter().enumerate() {
        for (j, column) in columns.shown.iter().enumerate() {
            let (r, c) = (row.index, column.index);
            let region = merges.region(r, c);
            if let Some((merged_rows, merged_columns)) = &region {
                let again = |shown: &[Track], at: usize, span: &std::ops::Range<u32>| {
                    at > 0 && span.contains(&shown[at - 1].index)
                };
                if again(&rows.shown, i, merged_rows) || again(&columns.shown, j, merged_columns) {
                    continue;
                }
            }
            let (merged_rows, merged_columns) = region.unwrap_or((r..r + 1, c..c + 1));
            let (r, c) = (merged_rows.start, merged_columns.start);
            let look = grid.look(r, c);
            let overlay = conditional(r, c).unwrap_or_default();
            let marked = overlay.mark != CellMark::default() || overlay.spark.is_some();
            if overlay.borders != RuleBorders::default() {
                ruled.insert((r, c), overlay.borders);
            }
            let fill = filling(grid, tables, (r, c), overlay.fill.as_ref());
            let lean = look.filter(|_| leaning).and_then(slants::lean);
            let borders = look.map(|look| look.borders).unwrap_or_default();
            let crossed = borders.down.is_some() || borders.up.is_some();
            let check_box = boxes.get(&(r, c));
            if fill.is_none() && !marked && !crossed && check_box.is_none() && lean.is_none() {
                continue;
            }
            let [x0, x1] = columns.frame(column, merged_columns.start, merged_columns.end);
            let [y0, y1] = rows.frame(row, merged_rows.start, merged_rows.end);
            let frame = Rect {
                left: x0,
                top: y0,
                right: x1,
                bottom: y1,
            };
            let clip = Rect {
                left: x0.max(left),
                top: y0.max(top),
                right: x1.min(right),
                bottom: y1.min(bottom),
            };
            if let Some(check_box) = check_box {
                let alignment = look.map(|look| look.alignment).unwrap_or_default();
                let outline = check_box.outline(&frame, &alignment, rows.scale.abs());
                marks.extend(check_box.lines(&outline, &clip, ink, columns.scale < 0.));
            }
            if let Some(lean) = lean {
                let shown = |tracks: &Tracks<'_>, from: usize, span: &std::ops::Range<u32>| {
                    let rest = tracks.shown[from..].iter();
                    from..from + rest.take_while(|track| span.contains(&track.index)).count()
                };
                let mirrored = columns.scale < 0.;
                let beside = slants.beside(lean, merged_columns.clone(), r, mirrored);
                let slant = Slant {
                    cell: (r, c),
                    frame,
                    beside,
                    shift: (y1 - y0) * lean,
                    rows: shown(rows, i, &merged_rows),
                    columns: shown(columns, j, &merged_columns),
                };
                if let Some(at) = beside {
                    let other = conditional(at.0, at.1).and_then(|overlay| overlay.fill);
                    let other = filling(grid, tables, at, other.as_ref());
                    scene
                        .areas
                        .extend(other.map(|fill| slants::under(&frame, clip, fill)));
                }
                filled.insert((r, c));
                if let Some(fill) = &fill {
                    slants.fill(&slant, fill, &mut scene);
                }
                slants.found.push(slant);
            } else if let Some(fill) = fill {
                filled.insert((r, c));
                scene.areas.push(CellArea {
                    rect: clip,
                    frame,
                    fill,
                });
            }
            if marked {
                let alignment = look.map(|look| look.alignment).unwrap_or_default();
                let scale = rows.scale.abs();
                marks::draw(&overlay, &alignment, [frame, clip], scale, &mut scene);
                if let Some(spark) = &overlay.spark {
                    spark.draw(
                        &frame,
                        &clip,
                        [scale, f64::from(u8::from(rows.settled))],
                        &mut scene,
                    );
                }
            }
            for (run, line) in [(LineRun::Down, borders.down), (LineRun::Up, borders.up)] {
                if let Some(line) = line {
                    diagonals.push(CellLine {
                        run,
                        frame,
                        clip,
                        line,
                        joins: [0; 2],
                        inside: false,
                    });
                }
            }
        }
    }
    if leaning {
        slants.look_around([rows, columns]);
        for slant in &slants.outside {
            let (row, column) = slant.cell;
            let overlay = conditional(row, column).and_then(|overlay| overlay.fill);
            if let Some(fill) = filling(grid, tables, slant.cell, overlay.as_ref()) {
                slants.fill(slant, &fill, &mut scene);
            }
        }
    }
    if gridline.is_none()
        && ruled.is_empty()
        && tables.is_empty()
        && !grid
            .looks()
            .any(|(_, _, look)| look.borders != CellBorders::default())
    {
        scene.lines = marks;
        return Ok(scene);
    }
    let lines = Lines {
        grid,
        tables,
        merges,
        ruled,
    };
    // The cell before an edge owns its grid line, as on screen.
    let plain = |first: Option<(u32, u32)>, second: Option<(u32, u32)>| {
        let anchors = [first, second].map(|at| at.map(|(r, c)| merges.anchor(r, c)));
        let inside = anchors[0] == anchors[1];
        let owner = anchors[0].or(anchors[1]);
        gridline.filter(|_| !inside && owner.is_some_and(|at| !filled.contains(&at)))
    };
    let mut vertical = vec![None; height * (width + 1)];
    let mut horizontal = vec![None; (height + 1) * width];
    for (i, row) in rows.shown.iter().enumerate() {
        for j in 0..=width {
            let [a, b] = columns.neighbor(j).map(|c| c.map(|c| (row.index, c)));
            vertical[i * (width + 1) + j] = lines
                .between(a, b, [Side::Right, Side::Left])
                .or_else(|| plain(a, b));
        }
    }
    for i in 0..=height {
        let [above, below] = rows.neighbor(i);
        for (j, column) in columns.shown.iter().enumerate() {
            let [a, b] = [above, below].map(|r| r.map(|r| (r, column.index)));
            horizontal[i * width + j] = lines
                .between(a, b, [Side::Bottom, Side::Top])
                .or_else(|| plain(a, b));
        }
    }
    let moved = slants.lines(&lines, [rows, columns], [&mut vertical, &mut horizontal]);
    let upright = |i: Option<usize>, j: usize| {
        i.filter(|&i| i < height)
            .and_then(|i| vertical[i * (width + 1) + j])
    };
    let level = |i: usize, j: Option<usize>| {
        j.filter(|&j| j < width)
            .and_then(|j| horizontal[i * width + j])
    };
    let mut edges = Vec::new();
    for (i, row) in rows.shown.iter().enumerate() {
        for j in 0..=width {
            let Some(line) = vertical[i * (width + 1) + j] else {
                continue;
            };
            let x = columns.at(j);
            let frame = Rect {
                left: x,
                top: row.lead,
                right: x,
                bottom: row.trail,
            };
            let join = |i| wider([level(i, j.checked_sub(1)), level(i, Some(j))]);
            edges.push(CellLine {
                run: LineRun::Vertical,
                frame,
                clip: frame,
                line,
                joins: [join(i), join(i + 1)],
                inside: j == 0 && columns.inside,
            });
        }
    }
    for i in 0..=height {
        for (j, column) in columns.shown.iter().enumerate() {
            let Some(line) = horizontal[i * width + j] else {
                continue;
            };
            let y = rows.at(i);
            let frame = Rect {
                left: column.lead.min(column.trail),
                top: y,
                right: column.lead.max(column.trail),
                bottom: y,
            };
            let join = |j| wider([upright(i.checked_sub(1), j), upright(Some(i), j)]);
            let mut joins = [join(j), join(j + 1)];
            if column.trail < column.lead {
                joins.reverse();
            }
            edges.push(CellLine {
                run: LineRun::Horizontal,
                frame,
                clip: frame,
                line,
                joins,
                inside: i == 0 && rows.inside,
            });
        }
    }
    // The stronger line of a crossing is drawn last.
    edges.sort_by_key(|edge| (edge.line.width_emu, edge.line.style));
    scene.lines = diagonals;
    scene.lines.extend(edges);
    scene.lines.extend(moved);
    scene.lines.extend(marks);
    Ok(scene)
}
