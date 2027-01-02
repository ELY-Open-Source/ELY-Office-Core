//! Data bars and icons in the units of a cell scene. The distances are those of Microsoft Excel
//! 16.0.20625, measured with bench/office/excel_icon_place.ps1.
use eoc_model::{
    CellAddress, CellAlignment, CellFill, CellHorizontal, CellVertical, EMU_PER_PT, GradientStop,
    Model, ModelError, RuleBorders,
};
use eoc_render::{CellArea, CellScene, CellShape, Rect};

use super::CellOverlay;
use crate::grid::CELL_INSET;
use crate::rules::{BarMark, CellMark, icon};

const POINT: f64 = EMU_PER_PT as f64;
/// The thinnest line, which the distances around a bar are multiples of.
const LINE: f64 = 0.96 * POINT;
/// How far the light end of a bar is from its color to white.
const LIGHT: f64 = 0.84;
/// An icon stands a quarter of a digit from the edge, here as a share of the type size.
const MARGIN: f64 = 0.127;
/// Fills and icons lie this far to the right of and below the edges that text keeps to.
const OFFSET: f64 = 0.48 * POINT;
/// The type size of a cell in a workbook that states none, in hundredths of a point.
const USUAL_SIZE: i64 = 1100;

impl CellOverlay {
    /// Nothing when no bar or icon is drawn.
    pub fn new(model: &Model, at: CellAddress, mark: CellMark) -> Result<Option<Self>, ModelError> {
        if mark == CellMark::default() {
            return Ok(None);
        }
        let stated = model.cell_format(at)?.font_size_hundredths_pt;
        let size = stated.map_or(USUAL_SIZE, |size| i64::from(size.get()));
        Ok(Some(Self {
            fill: None,
            borders: RuleBorders::default(),
            mark,
            size: size * EMU_PER_PT / 100,
            spark: None,
        }))
    }

    /// An icon is one point larger than the letters.
    fn icon_size(&self) -> f64 {
        self.size as f64 + POINT
    }

    /// Room that the icon takes from the text.
    pub fn lead(&self) -> i64 {
        if self.mark.icon.is_none() {
            return 0;
        }
        (self.size as f64 * MARGIN + self.icon_size() + POINT) as i64 - CELL_INSET
    }
}

fn meet(a: &Rect, b: &Rect) -> Option<Rect> {
    let rect = Rect {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
}

fn fill(scene: &mut CellScene, clip: &Rect, frame: Rect, fill: CellFill) {
    if let Some(rect) = meet(&frame, clip) {
        scene.areas.push(CellArea { rect, frame, fill });
    }
}

fn gradient(rgb: [u8; 3], backwards: bool) -> CellFill {
    let light = rgb.map(|v| (f64::from(v) + (255. - f64::from(v)) * LIGHT).round() as u8);
    let stop = |offset, rgb| GradientStop { offset, rgb };
    CellFill::Linear {
        angle: if backwards { 180 * 60_000 } else { 0 },
        stops: vec![stop(0, rgb), stop(100_000, light)],
    }
}

fn outline(frame: &Rect, line: f64) -> [Rect; 4] {
    let Rect {
        left,
        top,
        right,
        bottom,
    } = *frame;
    [
        [left, top, right, top + line],
        [left, bottom - line, right, bottom],
        [left, top, left + line, bottom],
        [right - line, top, right, bottom],
    ]
    .map(|[left, top, right, bottom]| Rect {
        left,
        top,
        right,
        bottom,
    })
}

fn bar(mark: &BarMark, cell: &Rect, clip: &Rect, line: f64, scene: &mut CellScene) {
    let (left, right) = (cell.left + 1.5 * line, cell.right - 1.5 * line);
    let (top, bottom) = (cell.top + 1.5 * line, cell.bottom - 2.5 * line);
    if left >= right || top >= bottom {
        return;
    }
    let at = |share: f64| left + share * (right - left);
    let [from, to] = mark.ends.map(at);
    // Beside an axis the bar leaves out the half of its line.
    let gap = if mark.axis.is_some() { line / 2. } else { 0. };
    let backwards = from > to;
    let [left, right] = if backwards {
        [to, from - gap]
    } else {
        [from + gap, to]
    };
    if left < right {
        let frame = Rect {
            left,
            top,
            right,
            bottom,
        };
        let paint = if mark.gradient {
            gradient(mark.rgb, backwards)
        } else {
            CellFill::Solid(mark.rgb)
        };
        fill(scene, clip, frame, paint);
        if let Some(rgb) = mark.border {
            for side in outline(&frame, line) {
                if let Some(side) = meet(&side, &frame) {
                    fill(scene, clip, side, CellFill::Solid(rgb));
                }
            }
        }
    }
    let Some((share, rgb)) = mark.axis else {
        return;
    };
    // Dashes of three lines with a gap of one.
    let middle = at(share);
    let mut start = cell.top;
    while start < cell.bottom {
        let dash = Rect {
            left: middle - line / 2.,
            top: start,
            right: middle + line / 2.,
            bottom: (start + 3. * line).min(cell.bottom),
        };
        fill(scene, clip, dash, CellFill::Solid(rgb));
        start += 4. * line;
    }
}

/// `scale` is the number of surface units per EMU of the sheet.
pub(super) fn draw(
    overlay: &CellOverlay,
    alignment: &CellAlignment,
    [cell, clip]: [Rect; 2],
    scale: f64,
    scene: &mut CellScene,
) {
    if let Some(mark) = &overlay.mark.bar {
        bar(mark, &cell, &clip, LINE * scale, scene);
    }
    let Some((set, index)) = overlay.mark.icon else {
        return;
    };
    let Some(clip) = meet(&cell, &clip) else {
        return;
    };
    let size = overlay.icon_size() * scale;
    let margin = (overlay.size as f64 * MARGIN - OFFSET) * scale;
    let left = match alignment.horizontal {
        // Beside its value the icon keeps to the left.
        CellHorizontal::Center | CellHorizontal::CenterAcross if overlay.mark.hides_value => {
            (cell.left + cell.right - size) / 2.
        }
        CellHorizontal::Right if overlay.mark.hides_value => {
            cell.right - margin - 2. * OFFSET * scale - size
        }
        _ => cell.left + margin,
    };
    let top = match alignment.vertical {
        CellVertical::Top => cell.top + 2. * POINT * scale,
        CellVertical::Center => (cell.top + cell.bottom - size) / 2.,
        _ => cell.bottom - 0.84 * POINT * scale - size,
    };
    let unit = size / 24.;
    for (corners, rgb) in icon(set, index) {
        let corners = corners
            .into_iter()
            .map(|[x, y]| [left + x * unit, top + y * unit])
            .collect();
        scene.shapes.push(CellShape { corners, rgb, clip });
    }
}
