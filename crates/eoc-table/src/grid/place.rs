//! Text positions inside a cell. The grid and the printed page both use them.
use eoc_model::{
    CalculatedValue, CellAddress, CellAlignment, CellDirection, CellHorizontal, CellKind,
    CellVertical, Snapshot, Table,
};
use eoc_render::LineRules;
use eoc_text::{LineBox, is_leftward_letter};

use super::{CELL_INSET, LinePlace};
use crate::format::ValueKind;
use crate::workbook::last_value;

const DEGREE: i32 = 60_000;

/// What lies beside the text of a cell. Margins follow the font, so shaping the text states them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Margins {
    pub left: i64,
    pub right: i64,
    /// How far centered text lies to the right of the middle.
    pub center: i64,
    /// Width of the indent, for the alignments that have one.
    pub indent: i64,
}

impl Margins {
    /// Those of a cell whose text has not been shaped yet.
    pub fn plain(alignment: &CellAlignment) -> Self {
        Self {
            left: CELL_INSET,
            right: CELL_INSET,
            center: 0,
            indent: i64::from(alignment.indent_emu),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TextFrame {
    /// Unscaled width and height of the cell or merged range.
    pub size: [i64; 2],
    /// `None` leaves the order to the text.
    pub direction: Option<CellDirection>,
    pub kind: ValueKind,
    /// What `stands_right` says of the text. It matters only without an alignment.
    pub right: bool,
    pub alignment: CellAlignment,
    /// Taken by an icon before the text.
    pub lead: i64,
    pub margins: Margins,
    /// Set where the fonts of the row decide the baseline.
    pub line: Option<LinePlace>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    /// Line index and baseline origin from the top left of the cell, in unscaled EMUs.
    pub lines: Vec<(usize, [i64; 2])>,
    /// Clockwise turn in 1/60000 degree.
    pub angle: i32,
    /// Size of the text itself, reduced only to fit the cell.
    pub percent: u16,
}

/// Whether Excel puts a text without an alignment at the right edge. The reading order of the cell and
/// the direction of the sheet do not matter.
pub fn stands_right(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c == ' ' || c.is_ascii_digit());
    rest.starts_with(is_leftward_letter)
}

/// Whether the lines of a cell run from right to left. Without an order of its own the first character
/// decides for all of them.
pub(crate) fn reads_leftward(direction: Option<CellDirection>, text: &str) -> bool {
    match direction {
        Some(CellDirection::RightToLeft) => true,
        Some(CellDirection::LeftToRight) => false,
        _ => text.trim_start_matches(' ').starts_with(is_leftward_letter),
    }
}

impl TextFrame {
    fn quarter(&self) -> bool {
        matches!(
            self.direction,
            Some(CellDirection::TopToBottom | CellDirection::BottomToTop)
        )
    }

    /// Room along the text line, without the insets and the indent.
    pub fn room(&self) -> i64 {
        let along = self.size[usize::from(self.quarter())];
        let insets = if self.quarter() {
            2 * CELL_INSET
        } else {
            self.margins.left + self.margins.right
        };
        (along - insets - self.indent() - self.lead).max(0)
    }

    fn indent(&self) -> i64 {
        match self.alignment.horizontal {
            CellHorizontal::Left | CellHorizontal::Right | CellHorizontal::Distributed => {
                self.margins.indent
            }
            _ => 0,
        }
    }

    /// Where an accounting underline of text runs, from the start of its last line. None leaves it
    /// under the characters, as for numbers.
    pub fn underline_space(&self, placement: &Placement) -> Option<[i64; 2]> {
        let (_, [x, _]) = placement.lines.last()?;
        if self.kind != ValueKind::Text || placement.angle != 0 {
            return None;
        }
        let edges = [self.margins.left - x, self.size[0] - self.margins.right - x];
        Some(edges.map(|edge| edge * 100 / i64::from(placement.percent.max(1))))
    }

    /// Text that runs in the row can continue over empty neighbors.
    pub fn overflows(&self) -> bool {
        !self.quarter()
            && self.kind == ValueKind::Text
            && !self.alignment.stacked
            && !self.alignment.shrink
            && self.alignment.rotation == 0
            && matches!(
                self.alignment.horizontal,
                CellHorizontal::General
                    | CellHorizontal::Left
                    | CellHorizontal::Center
                    | CellHorizontal::Right
            )
    }

    /// Whether the text ends at the right edge. `None` centers it.
    pub fn leftward(&self) -> Option<bool> {
        match self.alignment.horizontal {
            CellHorizontal::Left | CellHorizontal::Fill | CellHorizontal::Justify => Some(false),
            CellHorizontal::Right => Some(true),
            CellHorizontal::Center | CellHorizontal::CenterAcross | CellHorizontal::Distributed => {
                None
            }
            CellHorizontal::General => match self.kind {
                ValueKind::Boolean | ValueKind::Error => None,
                ValueKind::Number => Some(true),
                _ => Some(self.right),
            },
        }
    }
}

/// Whether text of a neighbor may cover this cell.
pub fn is_empty(snapshot: &Snapshot, table: &Table, at: CellAddress) -> bool {
    table.cell_kind(at.row, at.column) == CellKind::Blank
        && table
            .cell(at.row, at.column)
            .is_none_or(|c| c.row_span == 1 && c.column_span == 1)
        && table.is_anchor(at.row, at.column)
        && last_value(snapshot, at).is_none_or(|value| value == CalculatedValue::Blank)
}

/// Columns that a text centered across the selection spans, starting at its own cell.
pub fn centered_columns(snapshot: &Snapshot, table: &Table, at: CellAddress, end: u32) -> u32 {
    let centered = |column| {
        table
            .grid()
            .and_then(|grid| grid.look(at.row, column))
            .is_some_and(|look| look.alignment.horizontal == CellHorizontal::CenterAcross)
    };
    if !centered(at.column) {
        return 1;
    }
    let next = (at.column + 1..end).find(|&column| {
        !centered(column) || !is_empty(snapshot, table, CellAddress { column, ..at })
    });
    next.unwrap_or(end.max(at.column + 1)) - at.column
}

/// Only the last of several lines carries an accounting underline.
pub fn line_rules(space: Option<[i64; 2]>, last: bool) -> LineRules {
    LineRules::Sheet {
        cell: space.map(|space| if last { space } else { [0; 2] }),
    }
}

fn justify(line: &mut LineBox, extra: i64, text: &str) {
    let space = |bytes: &std::ops::Range<usize>| {
        text.get(bytes.clone())
            .is_some_and(|s| !s.is_empty() && s.chars().all(char::is_whitespace))
    };
    let last = line.clusters.iter().rposition(|c| !space(&c.bytes));
    let Some(last) = last.filter(|_| line.clusters.iter().all(|c| !c.rtl)) else {
        return;
    };
    let gaps = line.clusters[..last]
        .iter()
        .filter(|c| space(&c.bytes))
        .count() as i64;
    if gaps == 0 {
        return;
    }
    let mut passed = 0;
    for (index, cluster) in line.clusters.iter_mut().enumerate() {
        cluster.start += extra * passed / gaps;
        if index < last && space(&cluster.bytes) {
            passed += 1;
        }
    }
    line.advance += extra;
}

/// Lines of justified text are widened in place, so painting and hit testing see the same glyphs.
pub fn place(frame: &TextFrame, lines: &mut [LineBox], text: &str) -> Placement {
    let alignment = &frame.alignment;
    let [width, height] = frame.size;
    let room = frame.room();
    let widest = |lines: &[LineBox]| lines.iter().map(|line| line.advance).max().unwrap_or(0);
    let mut natural = widest(lines);
    let mut percent = 100;
    if alignment.shrink && lines.len() == 1 && natural > room {
        percent = (room * 100 / natural.max(1)).clamp(1, 100) as u16;
    }
    let scaled = |v: i64| (v * i64::from(percent) + 50).div_euclid(100);
    let spread = match alignment.horizontal {
        CellHorizontal::Justify => lines.len().saturating_sub(1),
        CellHorizontal::Distributed => lines.len(),
        _ => 0,
    };
    for line in &mut lines[..spread] {
        if line.advance < room {
            justify(line, room - line.advance, text);
        }
    }
    natural = natural.max(widest(lines));
    let total: i64 = lines.iter().map(|line| line.thickness).sum();
    let (block_width, block_height) = (scaled(natural), scaled(total));
    let count = lines.len() as i64;
    let gap = |across: i64| match alignment.vertical {
        CellVertical::Justify | CellVertical::Distributed if count > 1 => {
            (across - block_height).max(0) / (count - 1)
        }
        _ => 0,
    };
    let vertical = |free: i64| match alignment.vertical {
        CellVertical::Top | CellVertical::Justify => 0,
        CellVertical::Distributed if count > 1 => 0,
        CellVertical::Center | CellVertical::Distributed => (free / 2).max(0),
        CellVertical::Bottom => free.max(0),
    };
    let horizontal = |span: i64, advance: i64| match frame.leftward() {
        Some(false) => frame.margins.left + frame.indent() + frame.lead,
        Some(true) => span - frame.margins.right - frame.indent() - advance,
        None => (span - advance) / 2 + frame.margins.center,
    };
    let baseline = |index: usize, gap: i64, lines: &[LineBox]| {
        scaled(lines[index].offset + lines[index].ascent) + gap * index as i64
    };
    if frame.quarter() {
        // The line runs along the height, so the vertical alignment moves its start.
        let explicit = alignment.horizontal != CellHorizontal::General;
        let across = if explicit {
            let start = horizontal(width, block_height);
            start.clamp(0, (width - block_height).max(0))
        } else {
            0
        };
        let up = frame.direction == Some(CellDirection::BottomToTop);
        let placed = (0..lines.len()).map(|index| {
            let advance = scaled(lines[index].advance);
            let free = height - 2 * CELL_INSET - advance;
            let before = match alignment.vertical {
                CellVertical::Top => 0,
                CellVertical::Bottom => free,
                _ => free / 2,
            };
            let line = baseline(index, 0, lines);
            let origin = if up {
                [across + line, CELL_INSET + before + advance]
            } else if explicit {
                [across + block_height - line, CELL_INSET + before]
            } else {
                [width - line, CELL_INSET + before]
            };
            (index, origin)
        });
        return Placement {
            lines: placed.collect(),
            angle: if up { -90 * DEGREE } else { 90 * DEGREE },
            percent,
        };
    }
    if alignment.rotation != 0 {
        let angle = -i32::from(alignment.rotation) * DEGREE;
        let (sin, cos) = (-f64::from(alignment.rotation)).to_radians().sin_cos();
        let (w, h) = (block_width as f64, block_height as f64);
        let reach_x = (w * cos).abs() + (h * sin).abs();
        let reach_y = (w * sin).abs() + (h * cos).abs();
        let left = horizontal(width, reach_x.round() as i64) as f64;
        let top = vertical(height - reach_y.round() as i64) as f64;
        let center = [left + reach_x / 2., top + reach_y / 2.];
        let placed = (0..lines.len()).map(|index| {
            let advance = scaled(lines[index].advance);
            let start = match frame.leftward() {
                Some(false) => 0,
                Some(true) => block_width - advance,
                None => (block_width - advance) / 2,
            };
            let u = start as f64 - w / 2.;
            let v = baseline(index, 0, lines) as f64 - h / 2.;
            let origin = [
                (center[0] + u * cos - v * sin).round() as i64,
                (center[1] + u * sin + v * cos).round() as i64,
            ];
            (index, origin)
        });
        return Placement {
            lines: placed.collect(),
            angle,
            percent,
        };
    }
    let gap = gap(height);
    let top = vertical(height - block_height);
    let mut placed = Vec::with_capacity(lines.len());
    for index in 0..lines.len() {
        let advance = scaled(lines[index].advance);
        let stated = frame
            .line
            .and_then(|line| line.baseline(alignment.vertical, height, index, lines.len()));
        let y = stated.unwrap_or_else(|| top + baseline(index, gap, lines));
        let x = horizontal(width, advance);
        let copies = if alignment.horizontal == CellHorizontal::Fill && advance > 0 {
            (room / advance).clamp(1, 4096)
        } else {
            1
        };
        placed.extend((0..copies).map(|copy| (index, [x + copy * advance, y])));
    }
    Placement {
        lines: placed,
        angle: 0,
        percent,
    }
}
