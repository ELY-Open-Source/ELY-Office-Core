//! Worksheet drawings at their anchors, shared by the grid and the printed page.
use eoc_model::{
    CellPoint, CellRange, Drawing, DrawingAnchor, DrawingStyle, Fill, Object, ObjectId, Segment,
    Shape, SheetDrawing, SheetGraphic, Snapshot, Table, VectorPath,
};
use eoc_render::{DeviceRect, EMU_PER_LOGICAL_PX, GlyphCanvas, Rect, RenderError, Rotation, chart};
use eoc_text::{Fonts, TextStyle};

use crate::grid::Axis;

type Result<T> = std::result::Result<T, RenderError>;

fn corner(rows: &Axis, columns: &Axis, at: &CellPoint) -> [f64; 2] {
    // An offset never leaves its cell, and a hidden track has no room for one.
    let edge = |axis: &Axis, index: u32, offset: u64| {
        let start = axis.edge(index);
        (start + offset.min(axis.edge(index + 1) - start)) as f64
    };
    [
        edge(columns, at.column, at.offset[0]),
        edge(rows, at.row, at.offset[1]),
    ]
}

/// The frame in sheet EMUs. A drawing between hidden tracks has none.
pub(crate) fn frame(rows: &Axis, columns: &Axis, anchor: &DrawingAnchor) -> Option<Rect> {
    let sized = |[x, y]: [f64; 2], [w, h]: [u64; 2]| [x, y, x + w as f64, y + h as f64];
    let [left, top, right, bottom] = match anchor {
        DrawingAnchor::Cells([from, to]) => {
            let [a, b] = [from, to].map(|at| corner(rows, columns, at));
            [a[0], a[1], b[0], b[1]]
        }
        DrawingAnchor::Cell { from, size } => sized(corner(rows, columns, from), *size),
        DrawingAnchor::Sheet { at, size } => sized(at.map(|v| v as f64), *size),
    };
    (left < right && top < bottom).then_some(Rect {
        left,
        top,
        right,
        bottom,
    })
}

/// The cells below a drawing, for reports.
pub(crate) fn cells(
    table: &Table,
    sheet: ObjectId,
    rows: &Axis,
    columns: &Axis,
    anchor: &DrawingAnchor,
) -> CellRange {
    let (from, to) = match (anchor, frame(rows, columns, anchor)) {
        (DrawingAnchor::Cells([from, to]), _) => ([from.row, from.column], [to.row, to.column]),
        (_, Some(frame)) => {
            let at = |axis: &Axis, v: f64, count: u32| axis.at(v as u64).min(count - 1);
            (
                [
                    at(rows, frame.top, table.rows()),
                    at(columns, frame.left, table.columns()),
                ],
                [
                    at(rows, frame.bottom - 1., table.rows()),
                    at(columns, frame.right - 1., table.columns()),
                ],
            )
        }
        (DrawingAnchor::Cell { from, .. }, None) => {
            ([from.row, from.column], [from.row, from.column])
        }
        (DrawingAnchor::Sheet { .. }, None) => ([0; 2], [0; 2]),
    };
    CellRange {
        table: sheet,
        first_row: from[0],
        first_column: from[1],
        row_count: to[0].max(from[0]) - from[0] + 1,
        column_count: to[1].max(from[1]) - from[1] + 1,
    }
}

enum Ink {
    Shapes([u64; 2], Vec<(Drawing, DrawingStyle)>),
    Chart(Box<chart::ChartLayout>),
}

/// A drawing whose chart data and text are settled, so every surface shows the same one.
pub struct Artwork(Ink);

impl Artwork {
    /// `size` is the anchor's extent in sheet EMUs.
    pub fn new(
        snapshot: &Snapshot,
        drawing: &SheetDrawing,
        size: [f64; 2],
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Self> {
        Ok(Self(match &drawing.graphic {
            SheetGraphic::Shapes { extent, items } => Ink::Shapes(*extent, items.clone()),
            SheetGraphic::Chart(source) => {
                // Charts read their cells from a snapshot, so a private one holds this chart too.
                let mut id = None;
                let state = snapshot.preview_edit(|tx| {
                    id = Some(tx.insert(Object::Chart(source.clone()))?);
                    if let Some(theme) = &drawing.theme {
                        tx.set_theme(theme.as_ref().clone())?;
                    }
                    Ok(())
                })?;
                let id = id.ok_or(RenderError::InvalidGrid)?;
                let [w, h] = size.map(|v| (v / EMU_PER_LOGICAL_PX as f64).round().max(1.) as u32);
                Ink::Chart(Box::new(chart::layout(&state, id, fonts, style, w, h)?))
            }
            SheetGraphic::Unsupported => return Err(RenderError::InvalidGrid),
        }))
    }

    /// `frame` is in canvas pixels, `scale` in pixels per EMU of a line width.
    pub fn paint(
        &self,
        canvas: &mut GlyphCanvas,
        frame: Rect,
        scale: f64,
        fonts: &Fonts,
    ) -> Result<()> {
        match &self.0 {
            Ink::Chart(layout) => {
                let snap = |v: f64| v.round();
                let (left, top) = (snap(frame.left), snap(frame.top));
                let width = (snap(frame.right) - left).max(1.);
                let height = (snap(frame.bottom) - top).max(1.);
                let page =
                    layout.paint_until(width as u32, height as u32, || Ok::<_, RenderError>(()))?;
                canvas.image(&page, [left as i64, top as i64])
            }
            Ink::Shapes(extent, items) => {
                let zoom = [
                    (frame.right - frame.left) / extent[0] as f64,
                    (frame.bottom - frame.top) / extent[1] as f64,
                ];
                for (drawing, style) in items {
                    let left = frame.left + drawing.left_emu as f64 * zoom[0];
                    let top = frame.top + drawing.top_emu as f64 * zoom[1];
                    let place = Rect {
                        left,
                        top,
                        right: left + drawing.width_emu as f64 * zoom[0],
                        bottom: top + drawing.height_emu as f64 * zoom[1],
                    };
                    if let Shape::Picture(picture) = &drawing.shape {
                        let flips = [style.flip_x, style.flip_y];
                        canvas.picture(picture, place, style.angle, flips, fonts)?;
                    }
                    let Some(path) = outline(drawing) else {
                        continue;
                    };
                    let path = turned(&path, drawing, style, zoom, scale);
                    let fill = match &style.fill {
                        Some(Fill::Solid(rgba)) if !matches!(drawing.shape, Shape::Picture(_)) => {
                            Some(*rgba)
                        }
                        _ => None,
                    };
                    canvas.path(&path, fill, style.stroke, [place.left, place.top], scale)?;
                }
                Ok(())
            }
        }
    }
}

fn outline(drawing: &Drawing) -> Option<VectorPath> {
    let (w, h) = (drawing.width_emu as i64, drawing.height_emu as i64);
    let segments = match &drawing.shape {
        Shape::Path(path) => return Some(path.clone()),
        Shape::Rectangle | Shape::Picture(_) => vec![
            Segment::Move([0, 0]),
            Segment::Line([w, 0]),
            Segment::Line([w, h]),
            Segment::Line([0, h]),
            Segment::Close,
        ],
        Shape::Ellipse => {
            let k = 4. * (std::f64::consts::SQRT_2 - 1.) / 3.;
            let at = |x: f64, y: f64| {
                [
                    (x * w as f64 / 2.).round() as i64,
                    (y * h as f64 / 2.).round() as i64,
                ]
            };
            vec![
                Segment::Move(at(2., 1.)),
                Segment::Cubic(at(2., 1. + k), at(1. + k, 2.), at(1., 2.)),
                Segment::Cubic(at(1. - k, 2.), at(0., 1. + k), at(0., 1.)),
                Segment::Cubic(at(0., 1. - k), at(1. - k, 0.), at(1., 0.)),
                Segment::Cubic(at(1. + k, 0.), at(2., 1. - k), at(2., 1.)),
                Segment::Close,
            ]
        }
        _ => return None,
    };
    Some(VectorPath {
        segments,
        even_odd: false,
    })
}

// Stretches to the anchor, then flips and turns about the center.
fn turned(
    path: &VectorPath,
    drawing: &Drawing,
    style: &DrawingStyle,
    zoom: [f64; 2],
    scale: f64,
) -> VectorPath {
    let factor = zoom.map(|v| v / scale);
    let center = [
        drawing.width_emu as f64 * factor[0] / 2.,
        drawing.height_emu as f64 * factor[1] / 2.,
    ];
    let turn = Rotation::new(style.angle);
    let at = |[x, y]: [i64; 2]| {
        let flip = |v: f64, middle: f64, on: bool| if on { 2. * middle - v } else { v };
        let x = flip(x as f64 * factor[0], center[0], style.flip_x);
        let y = flip(y as f64 * factor[1], center[1], style.flip_y);
        let (x, y) = turn.apply(x, y, center[0], center[1]);
        [x.round() as i64, y.round() as i64]
    };
    VectorPath {
        segments: path
            .segments
            .iter()
            .map(|segment| match *segment {
                Segment::Move(a) => Segment::Move(at(a)),
                Segment::Line(a) => Segment::Line(at(a)),
                Segment::Quadratic(a, b) => Segment::Quadratic(at(a), at(b)),
                Segment::Cubic(a, b, c) => Segment::Cubic(at(a), at(b), at(c)),
                Segment::Close => Segment::Close,
            })
            .collect(),
        even_odd: path.even_odd,
    }
}

/// Device pixels that a drawing can reach, including its turn and outline.
pub fn reach(drawing: &SheetDrawing, frame: &Rect, scale: f64) -> Rect {
    let SheetGraphic::Shapes { items, .. } = &drawing.graphic else {
        return *frame;
    };
    let stroke = items
        .iter()
        .filter_map(|(_, style)| style.stroke)
        .map(|stroke| stroke.width_emu as f64 * scale * 2.)
        .fold(0., f64::max);
    let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
    let turn = if items.iter().any(|(_, style)| style.angle != 0) {
        w.hypot(h) / 2.
    } else {
        0.
    };
    Rect {
        left: frame.left - turn - stroke - 1.,
        top: frame.top - turn - stroke - 1.,
        right: frame.right + turn + stroke + 1.,
        bottom: frame.bottom + turn + stroke + 1.,
    }
}

/// Whole pixels of `area` that `rect` touches.
pub(crate) fn covered(rect: &Rect, area: DeviceRect) -> Option<DeviceRect> {
    let axis = |low: f64, high: f64, start: u32, size: u32| {
        let end = f64::from(start) + f64::from(size);
        let first = low.floor().clamp(f64::from(start), end) as u32;
        let last = high.ceil().clamp(f64::from(start), end) as u32;
        (first < last).then_some((first, last - first))
    };
    let (x, width) = axis(rect.left, rect.right, area.x, area.width)?;
    let (y, height) = axis(rect.top, rect.bottom, area.y, area.height)?;
    Some(DeviceRect {
        x,
        y,
        width,
        height,
    })
}
