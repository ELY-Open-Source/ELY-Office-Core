//! Cells whose text runs at an angle and that have a border. Microsoft Excel 16.0.20625 leans their sides
//! and fills with the text: the lower edge stays and the upper one moves. See bench/office/excel_slanted.ps1.
use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{BorderLine, CellFill, CellLook, FillPattern, WorksheetGrid};
use eoc_render::{CellArea, CellLine, CellScene, CellShape, LineRun, MergeIndex, Rect};

use super::{Lines, Side, Track, Tracks};

/// Fills and lines lie this far to the right on paper, but not those that lean.
const SETTLED: f64 = 4. * 914_400. / 600.;

/// The way of the upper edge to the right for each step up.
pub(super) fn lean(look: &CellLook) -> Option<f64> {
    let alignment = &look.alignment;
    let borders = &look.borders;
    let sides = [borders.left, borders.top, borders.right, borders.bottom];
    let angle = alignment.rotation.abs();
    let leans = (1..90).contains(&angle) && !alignment.stacked && sides.iter().any(Option::is_some);
    leans.then(|| 1. / f64::from(alignment.rotation).to_radians().tan())
}

/// One color for a fill that a leaning shape cannot hold.
fn flat(fill: &CellFill) -> [u8; 3] {
    let mixed = |a: [u8; 3], b: [u8; 3], share: f64| {
        let part = |i: usize| f64::from(a[i]) * share + f64::from(b[i]) * (1. - share);
        [0, 1, 2].map(|i| part(i).round() as u8)
    };
    let drawn = |pattern: FillPattern| {
        let bits = eoc_render::printed_bits(pattern);
        f64::from(bits.iter().map(|row| row.count_ones()).sum::<u32>()) / 64.
    };
    match fill {
        CellFill::Solid(rgb) => *rgb,
        CellFill::Pattern {
            pattern,
            ink,
            paper,
        } => mixed(*ink, *paper, drawn(*pattern)),
        CellFill::Linear { stops, .. } | CellFill::Path { stops, .. } => {
            match (stops.first(), stops.last()) {
                (Some(first), Some(last)) => mixed(first.rgb, last.rgb, 0.5),
                _ => [255; 3],
            }
        }
    }
}

pub(super) struct Slant {
    pub cell: (u32, u32),
    pub frame: Rect,
    /// How far the upper edge lies to the right of the lower one.
    pub shift: f64,
    /// The straight cell whose fill and upper border go on up to the leaning side.
    pub beside: Option<(u32, u32)>,
    /// Positions among the shown tracks.
    pub rows: Range<usize>,
    pub columns: Range<usize>,
}

/// The shown cells that lean.
pub(super) struct Slants<'a> {
    pub grid: &'a WorksheetGrid,
    pub merges: &'a MergeIndex,
    /// Surface units that the scene moves to the right later on.
    pub settled: f64,
    pub bounds: Rect,
    pub found: Vec<Slant>,
    /// Those beyond the surface that reach into it.
    pub outside: Vec<Slant>,
}

impl<'a> Slants<'a> {
    pub fn new(
        grid: &'a WorksheetGrid,
        merges: &'a MergeIndex,
        [rows, columns]: [&Tracks<'_>; 2],
    ) -> Self {
        let [left, right] = columns.bounds();
        let [top, bottom] = rows.bounds();
        Self {
            grid,
            merges,
            settled: if rows.settled { SETTLED } else { 0. },
            bounds: Rect {
                left,
                top,
                right,
                bottom,
            },
            found: Vec::new(),
            outside: Vec::new(),
        }
    }

    pub fn leans(&self, row: u32, column: u32) -> bool {
        let (row, column) = self.merges.anchor(row, column);
        self.grid.look(row, column).and_then(lean).is_some()
    }

    /// The straight neighbor on the side that the upper edge leaves.
    pub fn beside(
        &self,
        shift: f64,
        columns: Range<u32>,
        row: u32,
        mirrored: bool,
    ) -> Option<(u32, u32)> {
        let column = if (shift > 0.) != mirrored {
            columns.start.checked_sub(1)?
        } else {
            columns.end
        };
        (!self.leans(row, column)).then(|| self.merges.anchor(row, column))
    }

    pub fn fill(&self, slant: &Slant, fill: &CellFill, scene: &mut CellScene) {
        let frame = &slant.frame;
        let [left, right] = [frame.left, frame.right].map(|x| x - self.settled);
        scene.shapes.push(CellShape {
            corners: vec![
                [left, frame.bottom],
                [right, frame.bottom],
                [right + slant.shift, frame.top],
                [left + slant.shift, frame.top],
            ],
            rgb: flat(fill),
            clip: self.bounds,
        });
    }

    fn side(&self, line: BorderLine, low: f64, slant: &Slant, mirrored: bool) -> CellLine {
        let low = low - self.settled;
        let high = low + slant.shift;
        let (frame, bounds) = (&slant.frame, &self.bounds);
        let room = f64::from(line.width_emu);
        let up = (slant.shift > 0.) != mirrored;
        CellLine {
            run: if up { LineRun::Up } else { LineRun::Down },
            frame: Rect {
                left: low.min(high),
                right: low.max(high),
                ..*frame
            },
            clip: Rect {
                left: (low.min(high) - room).max(bounds.left - room),
                right: (low.max(high) + room).min(bounds.right + room),
                ..*frame
            },
            line,
            joins: [0; 2],
            inside: false,
        }
    }

    /// The upper border from one place to another. None where it lies outside the surface.
    fn top(&self, line: BorderLine, [from, to]: [f64; 2], slant: &Slant) -> Option<CellLine> {
        let shift = slant.shift - self.settled;
        let bounds = &self.bounds;
        let [left, right] =
            [from.min(to), from.max(to)].map(|x| (x + shift).clamp(bounds.left, bounds.right));
        let frame = Rect {
            left,
            right,
            bottom: slant.frame.top,
            ..slant.frame
        };
        (left < right).then_some(CellLine {
            run: LineRun::Horizontal,
            frame,
            clip: frame,
            line,
            joins: [0, line.width_emu],
            inside: false,
        })
    }

    /// Takes the lines of the leaning cells out of the straight ones and gives them their new places.
    pub fn lines(
        &self,
        lines: &Lines<'_>,
        [rows, columns]: [&Tracks<'_>; 2],
        [vertical, horizontal]: [&mut [Option<BorderLine>]; 2],
    ) -> Vec<CellLine> {
        let width = columns.shown.len();
        let mirrored = columns.scale < 0.;
        let mut moved = Vec::new();
        let mut known = BTreeSet::new();
        for slant in &self.found {
            let frame = &slant.frame;
            let reach = if slant.shift > 0. {
                frame.right..frame.right + slant.shift
            } else {
                frame.left + slant.shift..frame.left
            };
            for row in slant.rows.clone() {
                for edge in 0..=width {
                    let x = columns.at(edge);
                    let crossed = reach.start < x && x < reach.end;
                    if crossed || edge == slant.columns.start || edge == slant.columns.end {
                        vertical[row * (width + 1) + edge] = None;
                    }
                }
            }
            for edge in [slant.columns.start, slant.columns.end] {
                let row = slant.cell.0;
                let [a, b] = columns.neighbor(edge).map(|c| c.map(|c| (row, c)));
                let line = lines.between(a, b, [Side::Right, Side::Left]);
                if let Some(line) = line.filter(|_| known.insert((slant.rows.start, edge))) {
                    moved.push(self.side(line, columns.at(edge), slant, mirrored));
                }
            }
            for column in slant.columns.clone() {
                let track = &columns.shown[column];
                let at = slant.rows.start * width + column;
                let [above, _] = rows.neighbor(slant.rows.start);
                let above = above.map(|row| (row, track.index));
                let sides = [Side::Bottom, Side::Top];
                horizontal[at] = lines.between(above, slant.beside, sides);
                let own = lines.between(None, Some((slant.cell.0, track.index)), sides);
                let ends = [track.lead, track.trail];
                moved.extend(own.and_then(|line| self.top(line, ends, slant)));
            }
        }
        for slant in &self.outside {
            let (row, column) = slant.cell;
            let sides = [Side::Right, Side::Left];
            let before = column.checked_sub(1).map(|column| (row, column));
            let own = Some((row, column));
            let edges = [
                lines.between(before, own, sides),
                lines.between(own, Some((row, column + 1)), sides),
            ];
            let mut ends = [slant.frame.left, slant.frame.right];
            if mirrored {
                ends.reverse();
            }
            for (line, x) in edges.into_iter().zip(ends) {
                moved.extend(line.map(|line| self.side(line, x, slant, mirrored)));
            }
            let top = lines.between(None, own, [Side::Bottom, Side::Top]);
            moved.extend(top.and_then(|line| self.top(line, ends, slant)));
        }
        moved
    }

    /// Cells beyond the surface whose upper end leans into it, as from the next page.
    pub fn look_around(&mut self, [rows, columns]: [&Tracks<'_>; 2]) {
        // A lean of one degree is the flattest, and a few hundred columns are never that narrow.
        const MOST: usize = 256;
        let flattest = self.grid.looks().filter_map(|(_, _, look)| lean(look));
        let flattest = flattest.map(f64::abs).fold(0., f64::max);
        let (Some(first), Some(last)) = (columns.shown.first(), columns.shown.last()) else {
            return;
        };
        let bounds = self.bounds;
        for (position, row) in rows.shown.iter().enumerate() {
            let height = (row.trail - row.lead).abs();
            let before = (0..first.index).rev().take(MOST);
            let after = (last.index..).skip(1).take(MOST);
            let sides: [(&Track, Box<dyn Iterator<Item = u32>>); 2] =
                [(first, Box::new(before)), (last, Box::new(after))];
            for (track, others) in sides {
                for column in others {
                    let [left, right] = columns.frame(track, column, column + 1);
                    let away = (left - bounds.right).max(bounds.left - right);
                    if away >= height * flattest {
                        break;
                    }
                    let cell = (row.index, column);
                    let look = self.grid.look(cell.0, cell.1);
                    let Some(lean) = look.and_then(lean) else {
                        continue;
                    };
                    let shift = height * lean;
                    let reaches =
                        left < right && left + shift < bounds.right && right + shift > bounds.left;
                    if reaches && self.merges.region(cell.0, cell.1).is_none() {
                        self.outside.push(Slant {
                            cell,
                            frame: Rect {
                                left,
                                top: row.lead,
                                right,
                                bottom: row.trail,
                            },
                            shift,
                            beside: None,
                            rows: position..position + 1,
                            columns: 0..0,
                        });
                    }
                }
            }
        }
    }
}

/// A fill that goes on below the leaning cell next to it.
pub(super) fn under(frame: &Rect, clip: Rect, fill: CellFill) -> CellArea {
    CellArea {
        rect: clip,
        frame: *frame,
        fill,
    }
}
