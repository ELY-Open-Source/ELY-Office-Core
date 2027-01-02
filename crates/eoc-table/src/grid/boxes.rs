//! Check boxes in cells. They are lines of the cell scene, so screen, print and PDF draw them alike.
use std::collections::BTreeMap;

use eoc_model::{
    BorderLine, CellAddress, CellAlignment, CellHorizontal, CellVertical, ConditionalStyle,
    LineStyle, Snapshot,
};
use eoc_render::{CellLine, LineRun, Rect, text_style};
use eoc_text::TextStyle;

use super::Result;
use super::paint::cell_styles;
use crate::controls;

/// Distance to the cell edge, measured in Excel 16.0.20625 like the shape below.
const GAP: f64 = 14_288.;
/// Line width and the corners of the mark, as parts of the font size.
const STROKE: f64 = 0.06;
const MARK: [[f64; 2]; 3] = [[0.14, 0.47], [0.40, 0.73], [0.86, 0.27]];

/// A box is as large as the font of its cell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckBox {
    pub checked: bool,
    pub size_emu: i64,
    /// None leaves the default ink to the surface.
    pub color: Option<[u8; 3]>,
}

/// By row and column of one worksheet.
pub type CheckBoxes = BTreeMap<(u32, u32), CheckBox>;

/// The boxes that the given cells of one worksheet show.
pub fn check_boxes<'a>(
    snapshot: &Snapshot,
    cells: impl IntoIterator<Item = (CellAddress, Option<&'a ConditionalStyle>)>,
    style: &TextStyle,
) -> Result<CheckBoxes> {
    let mut found = CheckBoxes::new();
    for (at, conditional) in cells {
        let Some(checked) = controls::check_box(snapshot, at)? else {
            continue;
        };
        let (format, _) = cell_styles(snapshot.model(), at, conditional)?;
        found.insert(
            (at.row, at.column),
            CheckBox {
                checked,
                size_emu: text_style(style, &format).size_emu,
                color: format.color_rgb,
            },
        );
    }
    Ok(found)
}

impl CheckBox {
    /// The outer edge inside a cell. `scale` is the surface units of one sheet EMU.
    pub(crate) fn outline(&self, cell: &Rect, alignment: &CellAlignment, scale: f64) -> Rect {
        let size = self.size_emu as f64 * scale;
        let gap = GAP * scale;
        let indent = gap + f64::from(alignment.indent_emu) * scale;
        let left = match alignment.horizontal {
            CellHorizontal::Left => cell.left + indent,
            CellHorizontal::Right => cell.right - indent - size,
            _ => (cell.left + cell.right - size) / 2.,
        };
        let top = match alignment.vertical {
            CellVertical::Top => cell.top + gap,
            CellVertical::Bottom => cell.bottom - gap - size,
            _ => (cell.top + cell.bottom - size) / 2.,
        };
        Rect {
            left,
            top,
            right: left + size,
            bottom: top + size,
        }
    }

    /// Lines within `clip`. A mirrored surface swaps the diagonals, which the mark has to undo.
    pub(crate) fn lines(
        &self,
        outline: &Rect,
        clip: &Rect,
        ink: [u8; 3],
        mirrored: bool,
    ) -> Vec<CellLine> {
        let width = (self.size_emu as f64 * STROKE).round().max(1.) as u32;
        let line = BorderLine {
            width_emu: width,
            style: LineStyle::Solid,
            rgb: self.color.unwrap_or(ink),
        };
        let size = outline.right - outline.left;
        let half = size * STROKE / 2.;
        let [left, top] = [outline.left + half, outline.top + half];
        let [right, bottom] = [outline.right - half, outline.bottom - half];
        let mut lines = Vec::new();
        let mut add = |run, [x0, y0, x1, y1]: [f64; 4], joins| {
            let whole = Rect {
                left: x0,
                top: y0,
                right: x1,
                bottom: y1,
            };
            let level = matches!(run, LineRun::Horizontal | LineRun::Vertical);
            let cut = Rect {
                left: x0.max(clip.left),
                top: y0.max(clip.top),
                right: x1.min(clip.right),
                bottom: y1.min(clip.bottom),
            };
            if cut.left <= cut.right && cut.top <= cut.bottom {
                // A diagonal covers its whole clip, so the clip ends the mark.
                let around = Rect {
                    left: (x0 - half).max(clip.left),
                    top: (y0 - half).max(clip.top),
                    right: (x1 + half).min(clip.right),
                    bottom: (y1 + half).min(clip.bottom),
                };
                lines.push(CellLine {
                    run,
                    frame: if level { cut } else { whole },
                    clip: if level { cut } else { around },
                    line,
                    joins,
                    inside: false,
                });
            }
        };
        for y in [top, bottom] {
            add(LineRun::Horizontal, [left, y, right, y], [width; 2]);
        }
        for x in [left, right] {
            add(LineRun::Vertical, [x, top, x, bottom], [width; 2]);
        }
        if self.checked {
            let [a, b, c] = MARK.map(|[x, y]| [outline.left + x * size, outline.top + y * size]);
            let [down, up] = if mirrored {
                [LineRun::Up, LineRun::Down]
            } else {
                [LineRun::Down, LineRun::Up]
            };
            add(down, [a[0], a[1], b[0], b[1]], [0; 2]);
            add(up, [b[0], c[1], c[0], b[1]], [0; 2]);
        }
        lines
    }
}
