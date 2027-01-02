//! Texts that Microsoft Excel 16.0.20625 turns, and letters that it sets below each other. The distances were
//! measured with bench/office/excel_turned_place.ps1, excel_turned_scale.ps1 and excel_slanted.ps1.
use eoc_model::{CellHorizontal, CellReading, CellVertical};
use eoc_text::LineBox;

use super::place::{DEGREE, Placement, TextFrame};

/// Distances from the edges of the cell, which follow the digits of its font.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turns {
    /// Above and below.
    pub along: [i64; 2],
    /// On both sides.
    pub beside: i64,
    /// How far a text that runs up, down or falls at an angle lies to the right of the middle.
    pub aside: [i64; 3],
    /// On both sides of letters below each other.
    pub upright: [i64; 2],
    /// From the leaning side of a cell to the baseline, beyond the height of a line.
    pub leaning: i64,
}

/// Heights around the baseline of a line.
#[derive(Clone, Copy)]
struct Line {
    rise: i64,
    fall: i64,
    /// Without the space that the font asks for.
    tall: i64,
    pitch: i64,
}

impl Line {
    fn of(frame: &TextFrame, lines: &[LineBox]) -> Self {
        if let Some(line) = frame.line {
            return Self {
                rise: line.rise,
                fall: line.fall,
                tall: line.tall,
                pitch: line.pitch,
            };
        }
        let tallest = lines.iter().max_by_key(|line| line.thickness);
        let [rise, pitch] = tallest.map_or([0; 2], |line| [line.ascent, line.thickness]);
        Self {
            rise,
            fall: pitch - rise,
            tall: pitch,
            pitch,
        }
    }
}

fn middle(low: i64, high: i64) -> i64 {
    (low + high).div_euclid(2)
}

fn spreads(alignment: CellHorizontal) -> bool {
    matches!(
        alignment,
        CellHorizontal::Justify | CellHorizontal::Distributed
    )
}

/// Where the first of several lines begins between the outer places of the block, and the way to the next one.
fn steps(
    alignment: CellHorizontal,
    single: CellHorizontal,
    [low, high]: [i64; 2],
    (count, pitch): (i64, i64),
) -> [i64; 2] {
    let span = (count - 1) * pitch;
    if spreads(alignment) && count > 1 {
        return [low, (high - low) / (count - 1)];
    }
    let alignment = if alignment == CellHorizontal::Justify {
        single
    } else {
        alignment
    };
    let start = match alignment {
        CellHorizontal::Left => low,
        CellHorizontal::Right => high - span,
        _ => middle(low, high - span),
    };
    [start, pitch]
}

/// Lines that run up or down the cell.
pub(super) fn quarter(frame: &TextFrame, lines: &[LineBox], percent: u16, up: bool) -> Placement {
    let scaled = |v: i64| (v * i64::from(percent) + 50).div_euclid(100);
    let [width, height] = frame.size;
    let turns = &frame.margins.turns;
    let line = Line::of(frame, lines);
    let [rise, fall, pitch] = [line.rise, line.fall, line.pitch].map(scaled);
    let aside = turns.aside[usize::from(!up)];
    let indent = frame.indent();
    let low = turns.beside + aside + if up { rise } else { fall };
    let high = width - turns.beside + aside - if up { fall } else { rise };
    let count = lines.len() as i64;
    let (side, usual) = if up {
        (CellHorizontal::Left, CellHorizontal::Right)
    } else {
        (CellHorizontal::Right, CellHorizontal::Left)
    };
    let alignment = match frame.alignment.horizontal {
        CellHorizontal::General => usual,
        alignment => alignment,
    };
    let limits = [low + frame.lead + indent, high - indent];
    let [start, step] = steps(alignment, side, limits, (count, pitch));
    let [above, below] = turns.along;
    let placed = (0..lines.len()).map(|index| {
        let advance = scaled(lines[index].advance);
        let [top, bottom] = if up {
            [above + advance, height - below]
        } else {
            [above, height - below - advance]
        };
        let y = match (frame.alignment.vertical, up) {
            (CellVertical::Top, _) | (CellVertical::Justify, false) => top,
            (CellVertical::Bottom, _) | (CellVertical::Justify, true) => bottom,
            (CellVertical::Center | CellVertical::Distributed, _) => middle(top, bottom),
        };
        let place = if up {
            index as i64
        } else {
            count - 1 - index as i64
        };
        (index, [start + place * step, y])
    });
    Placement {
        lines: placed.collect(),
        angle: if up { -90 * DEGREE } else { 90 * DEGREE },
        percent,
    }
}

/// Lines at another angle. They stand beside each other on a level, and without an alignment they follow the
/// leaning side of the cell.
pub(super) fn angled(frame: &TextFrame, lines: &[LineBox], percent: u16) -> Placement {
    let scaled = |v: i64| (v * i64::from(percent) + 50).div_euclid(100);
    let [width, height] = frame.size.map(|v| v as f64);
    let turns = &frame.margins.turns;
    let line = Line::of(frame, lines);
    let [tall, pitch] = [line.tall, line.pitch].map(|v| scaled(v) as f64);
    let rotation = frame.alignment.rotation;
    let rising = rotation > 0;
    let (sin, cos) = f64::from(rotation.abs()).to_radians().sin_cos();
    let advances: Vec<_> = lines
        .iter()
        .map(|line| scaled(line.advance) as f64)
        .collect();
    let longest = advances.iter().copied().fold(0., f64::max);
    let last = advances.last().copied().unwrap_or(0.);
    let [above, below] = turns.along.map(|v| v as f64);
    let [top, bottom] = [above + longest * sin + tall * cos, height - below];
    // The lowest point of the baseline.
    let low = match (frame.alignment.vertical, rising) {
        (CellVertical::Top, _) => top,
        (CellVertical::Bottom, _) => bottom,
        (CellVertical::Center, _) => (top + bottom) / 2.,
        (CellVertical::Justify | CellVertical::Distributed, true) => bottom,
        (CellVertical::Justify | CellVertical::Distributed, false) => top,
    };
    let step = pitch / sin;
    let span = step * lines.len().saturating_sub(1) as f64;
    let beside = turns.beside as f64;
    let indent = frame.indent() as f64;
    // Where the first line begins, and the share of the free length that lies before a shorter one.
    let ends = if rising {
        let left = beside + tall * sin;
        [left, width - beside - longest * cos - span]
    } else {
        let aside = turns.aside[2] as f64;
        let right = width - beside + aside - tall * sin - longest * cos;
        [beside + aside + span, right]
    };
    let alignment = match frame.alignment.horizontal {
        CellHorizontal::Justify | CellHorizontal::Distributed if rising => CellHorizontal::Left,
        CellHorizontal::Justify | CellHorizontal::Distributed => CellHorizontal::Right,
        alignment => alignment,
    };
    let (start, share) = match alignment {
        CellHorizontal::General => {
            let room = (height - low) * cos / sin;
            if rising {
                ((pitch + turns.leaning as f64) / sin + room, 0.)
            } else {
                (width - room - step - longest * cos, 1.)
            }
        }
        CellHorizontal::Left => (ends[0] + indent, 0.),
        CellHorizontal::Right => (ends[1] - indent, 1.),
        _ => {
            // Excel takes the length of the last rising line for that of all.
            let spare = if rising {
                (longest - last) * cos / 2.
            } else {
                0.
            };
            ((ends[0] + ends[1]) / 2. + spare, 0.5)
        }
    };
    let placed = advances.iter().enumerate().map(|(index, advance)| {
        let way = step * index as f64;
        let before = (longest - advance) * share;
        let (x, y) = if rising {
            (start + way + before * cos, low - before * sin)
        } else {
            let first = low - longest * sin;
            (start - way + before * cos, first + before * sin)
        };
        (index, [x.round() as i64, y.round() as i64])
    });
    Placement {
        lines: placed.collect(),
        angle: -i32::from(rotation) * DEGREE,
        percent,
    }
}

/// Lines upside down, which only an ODS has. The box around them follows the alignment.
pub(super) fn reversed(frame: &TextFrame, lines: &[LineBox], percent: u16) -> Placement {
    let scaled = |v: i64| (v * i64::from(percent) + 50).div_euclid(100) as f64;
    let [width, height] = frame.size.map(|v| v as f64);
    let rotation = frame.alignment.rotation;
    let (sin, cos) = (-f64::from(rotation)).to_radians().sin_cos();
    let longest = lines.iter().map(|line| line.advance).max().unwrap_or(0);
    let tall = lines.iter().map(|line| line.thickness).sum();
    let [w, h] = [longest, tall].map(scaled);
    let reach = [
        (w * cos).abs() + (h * sin).abs(),
        (w * sin).abs() + (h * cos).abs(),
    ];
    let indent = frame.indent();
    let share = |ends: bool| if ends { 1. } else { 0. };
    let level = frame.leftward().map_or(0.5, share);
    let [before, after] = [
        frame.margins.left + indent + frame.lead,
        frame.margins.right + indent,
    ]
    .map(|v| v as f64);
    let left = match frame.leftward() {
        Some(false) => before,
        Some(true) => width - after - reach[0],
        None => (width - reach[0]) / 2. + frame.margins.center as f64,
    };
    let free = (height - reach[1]).max(0.);
    let top = match frame.alignment.vertical {
        CellVertical::Top | CellVertical::Justify => 0.,
        CellVertical::Center | CellVertical::Distributed => free / 2.,
        CellVertical::Bottom => free,
    };
    let center = [left + reach[0] / 2., top + reach[1] / 2.];
    let placed = lines.iter().enumerate().map(|(index, line)| {
        let u = (w - scaled(line.advance)) * level - w / 2.;
        let v = scaled(line.offset + line.ascent) - h / 2.;
        let x = center[0] + u * cos - v * sin;
        let y = center[1] + u * sin + v * cos;
        (index, [x.round() as i64, y.round() as i64])
    });
    Placement {
        lines: placed.collect(),
        angle: -i32::from(rotation) * DEGREE,
        percent,
    }
}

/// Every line is a letter, and an empty one ends a column.
pub(super) fn upright(frame: &TextFrame, lines: &[LineBox], text: &str) -> Placement {
    let [width, height] = frame.size;
    let line = Line::of(frame, lines);
    let all: Vec<_> = (0..lines.len()).collect();
    let columns: Vec<_> = all
        .split(|&index| {
            let letter = text.get(lines[index].bytes.clone()).unwrap_or_default();
            letter.trim_end_matches('\n').is_empty()
        })
        .filter(|column| !column.is_empty())
        .collect();
    let [left, right] = frame.margins.turns.upright;
    let indent = frame.indent();
    let limits = [
        left + line.pitch / 2 + indent,
        width - right - line.pitch / 2 - indent,
    ];
    let alignment = frame.alignment.horizontal;
    let count = columns.len() as i64;
    let [start, step] = steps(alignment, CellHorizontal::Left, limits, (count, line.pitch));
    let vertical = match frame.alignment.vertical {
        CellVertical::Justify => CellVertical::Top,
        CellVertical::Distributed => CellVertical::Center,
        vertical => vertical,
    };
    let mut placed = Vec::with_capacity(lines.len());
    for (place, column) in (0..).zip(&columns) {
        let center = start + place * step;
        for (row, &index) in column.iter().enumerate() {
            let stated = frame
                .line
                .map(|line| line.baseline(vertical, height, row, column.len()));
            let y = stated.unwrap_or_else(|| {
                let free = height - column.len() as i64 * line.pitch;
                let top = match vertical {
                    CellVertical::Bottom => free,
                    CellVertical::Center => free / 2,
                    _ => 0,
                };
                top + row as i64 * line.pitch + line.rise
            });
            placed.push((index, [center - lines[index].advance / 2, y]));
        }
    }
    Placement {
        lines: placed,
        angle: 0,
        percent: 100,
    }
}

/// Whether a text runs up. None for one that runs along the row.
pub(super) fn runs_up(reading: Option<CellReading>) -> Option<bool> {
    let direction = reading?.direction();
    let up = direction == eoc_model::CellDirection::BottomToTop;
    direction.is_turned().then_some(up)
}
