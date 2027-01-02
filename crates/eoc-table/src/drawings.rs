//! Worksheet drawings at their anchors, shared by the grid and the printed page.
use eoc_model::{
    CellPoint, CellRange, Drawing, DrawingAnchor, DrawingFollow, DrawingStyle, EMU_PER_PT, Fill,
    ModelError, Object, ObjectId, Picture, Segment, Shape, SheetDrawing, SheetGraphic, Snapshot,
    Stroke, Table, Transaction, VectorPath, WorksheetGrid,
};
use eoc_render::{
    DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, GlyphCanvas, Medium, Rect, RenderError, Rotation,
    chart,
};
use eoc_text::{FontIssue, Fonts, LineBox, TextStyle};

use crate::controls;
use crate::grid::{Axis, DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT};
use crate::look::Look;
use crate::slicers;
use crate::timelines;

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
    Chart(Box<chart::ChartLayout>, [u32; 2]),
    /// A control, slicer or timeline with its size in sheet EMUs.
    Object([f64; 2], Look),
}

/// One part of a drawing, in the units of the frame it was asked for.
pub enum Piece<'a> {
    /// The layout stretches from its own size to the frame.
    Chart {
        layout: &'a chart::ChartLayout,
        size: [u32; 2],
        frame: Rect,
    },
    Picture {
        picture: &'a Picture,
        frame: Rect,
        angle: i32,
        flips: [bool; 2],
    },
    /// EMUs from `origin`, which still need the scale of the line widths.
    Path {
        path: VectorPath,
        fill: Option<[u8; 4]>,
        stroke: Option<Stroke>,
        origin: [f64; 2],
    },
    /// A line whose baseline starts at `origin`, in frame units per EMU along both axes.
    Text {
        text: &'a str,
        line: &'a LineBox,
        origin: [f64; 2],
        zoom: [f64; 2],
        rgba: [u8; 4],
        clip: Rect,
    },
}

/// Keeps the size of drawings that do not resize with the cells, and the place of fixed ones, after
/// rows or columns got another size or were hidden. A filter does that too.
pub(crate) fn hold(old: &Table, new: &mut Table) -> std::result::Result<(), ModelError> {
    let loose = |drawing: &SheetDrawing| {
        drawing.follow != DrawingFollow::Resize && matches!(drawing.anchor, DrawingAnchor::Cells(_))
    };
    let (before, after) = (
        old.grid().cloned().unwrap_or_default(),
        new.grid().cloned().unwrap_or_default(),
    );
    let same = (&before.rows, &before.columns) == (&after.rows, &after.columns);
    if same || !new.drawings().iter().any(loose) {
        return Ok(());
    }
    let (rows, columns) = (new.rows(), new.columns());
    let tracks = |grid: &WorksheetGrid| -> Result<[Axis; 2]> {
        Ok([
            Axis::new(columns, &grid.columns, DEFAULT_COLUMN_WIDTH)?,
            Axis::new(rows, &grid.rows, DEFAULT_ROW_HEIGHT)?,
        ])
    };
    let failed = |_| ModelError::InvalidLocation;
    let (was, now) = (
        tracks(&before).map_err(failed)?,
        tracks(&after).map_err(failed)?,
    );
    let mut drawings = new.drawings().to_vec();
    for drawing in drawings.iter_mut().filter(|drawing| loose(drawing)) {
        let fixed = drawing.follow == DrawingFollow::Fixed;
        let DrawingAnchor::Cells([from, to]) = &mut drawing.anchor else {
            continue;
        };
        for side in 0..2 {
            let index = |point: &CellPoint| [point.column, point.row][side];
            let place = |axis: &Axis, point: &CellPoint| {
                let start = axis.edge(index(point));
                start + point.offset[side].min(axis.edge(index(point) + 1) - start)
            };
            let [first, last] = [&*from, &*to].map(|point| place(&was[side], point));
            let start = if fixed {
                first
            } else {
                place(&now[side], from)
            };
            for (point, at) in [(&mut *from, start), (&mut *to, start + (last - first))] {
                if point_at(&now[side], point, side) == Some(at) {
                    continue;
                }
                let track = now[side].at(at).min([columns, rows][side] - 1);
                *[&mut point.column, &mut point.row][side] = track;
                point.offset[side] = at.saturating_sub(now[side].edge(track));
            }
        }
    }
    new.set_drawings(drawings).map_err(crate::edit::error)
}

/// Moves a drawing of a worksheet or changes its size. The anchor keeps its kind. A group box takes the
/// option buttons at its new place, and an option button joins the group there.
pub fn place(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    index: usize,
    anchor: DrawingAnchor,
) -> std::result::Result<(), ModelError> {
    tx.model().check_drawings(sheet)?;
    let source = crate::workbook::table(tx.model(), sheet)?;
    let mut drawings = source.drawings().to_vec();
    let drawing = drawings.get_mut(index).ok_or(ModelError::InvalidLocation)?;
    if std::mem::discriminant(&drawing.anchor) != std::mem::discriminant(&anchor) {
        return Err(ModelError::InvalidLocation);
    }
    drawing.anchor = anchor;
    controls::regroup(tx, sheet, drawings, Some(index), |at| at)
}

/// What every kind of drawing can change apart from its place and its content.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    pub alt_text: String,
    /// Only drawings between two cells have a choice.
    pub follow: DrawingFollow,
    pub printed: bool,
}

pub fn change(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    index: usize,
    edit: impl FnOnce(&mut Settings),
) -> std::result::Result<(), ModelError> {
    tx.model().check_drawings(sheet)?;
    let mut next = crate::workbook::table(tx.model(), sheet)?.clone();
    let mut drawings = next.drawings().to_vec();
    let drawing = drawings.get_mut(index).ok_or(ModelError::InvalidLocation)?;
    let old = Settings {
        alt_text: drawing.alt_text.clone(),
        follow: drawing.follow,
        printed: drawing.printed,
    };
    let mut new = old.clone();
    edit(&mut new);
    let held = matches!(drawing.anchor, DrawingAnchor::Cells(_));
    // A hidden drawing is never printed.
    if new.follow != old.follow && !held || new.printed && !drawing.visible {
        return Err(ModelError::InvalidLocation);
    }
    (drawing.alt_text, drawing.follow, drawing.printed) = (new.alt_text, new.follow, new.printed);
    next.set_drawings(drawings).map_err(crate::edit::error)?;
    tx.replace(sheet, Object::Table(next))
}

/// The coordinate of a corner whose offset lies inside its track.
fn point_at(axis: &Axis, point: &CellPoint, side: usize) -> Option<u64> {
    let index = [point.column, point.row][side];
    let (start, end) = (axis.edge(index), axis.edge(index + 1));
    (point.offset[side] <= end - start).then(|| start + point.offset[side])
}

/// A drawing whose chart data and text are settled, so every surface shows the same one.
pub struct Artwork(Ink);

impl Artwork {
    /// `index` counts the drawings of the worksheet. `size` is the anchor's extent in sheet EMUs.
    /// `hovered` is the item of a slicer under the pointer.
    pub fn new(
        form: chart::ChartForm,
        snapshot: &Snapshot,
        (sheet, index): (ObjectId, usize),
        (size, hovered): ([f64; 2], Option<usize>),
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Self> {
        let drawing = crate::workbook::table(snapshot.model(), sheet)?
            .drawings()
            .get(index)
            .ok_or(RenderError::InvalidGrid)?;
        let plain = drawing.theme.as_deref().map(|own| &own.theme);
        let screen = form == chart::ChartForm::Screen;
        Ok(Self(match &drawing.graphic {
            SheetGraphic::Shapes { extent, items } => Ink::Shapes(*extent, items.clone()),
            SheetGraphic::Chart(source) => {
                let [w, h] = size.map(|v| (v / EMU_PER_LOGICAL_PX as f64).round().max(1.) as u32);
                let theme = drawing.theme.as_deref();
                let layout =
                    chart::layout_drawing(form, snapshot, (source, theme), fonts, style, [w, h])?;
                Ink::Chart(Box::new(layout), [w, h])
            }
            SheetGraphic::Control(control) => {
                let kind = controls::shown(snapshot, sheet, index)?;
                let look = controls::look(snapshot, control, &kind, size, fonts, style)?;
                Ink::Object(size, look)
            }
            SheetGraphic::Slicer(slicer) => Ink::Object(
                size,
                slicers::look(
                    snapshot,
                    (slicer, plain),
                    size,
                    fonts,
                    style,
                    (screen, hovered),
                )?,
            ),
            SheetGraphic::Timeline(timeline) => {
                let model = snapshot.model();
                let look = timelines::look(model, (timeline, plain), size, fonts, style, screen)?;
                Ink::Object(size, look)
            }
            SheetGraphic::Extended(source) => {
                let [w, h] = size.map(|v| (v / EMU_PER_LOGICAL_PX as f64).round().max(1.) as u32);
                let layout = chart::extended_layout(
                    snapshot,
                    source,
                    drawing.theme.as_deref(),
                    fonts,
                    style,
                    w,
                    h,
                )?;
                Ink::Chart(Box::new(layout), [w, h])
            }
            SheetGraphic::Unsupported => return Err(RenderError::InvalidGrid),
        }))
    }

    /// The grey box that marks a drawing without a drawn form, as in documents.
    pub fn missing(size: [f64; 2]) -> Self {
        let extent = size.map(|v| v.round().max(1.) as u64);
        let edge = EMU_PER_PT.unsigned_abs().min(extent[0]).min(extent[1]);
        let drawing = Drawing {
            left_emu: (edge / 2) as i64,
            top_emu: (edge / 2) as i64,
            width_emu: extent[0] - edge,
            height_emu: extent[1] - edge,
            shape: Shape::Rectangle,
        };
        let style = DrawingStyle {
            fill: Some(Fill::Solid([238, 238, 238, 255])),
            stroke: Some(Stroke {
                width_emu: edge,
                rgba: [128, 128, 128, 255],
            }),
            ..DrawingStyle::default()
        };
        Self(Ink::Shapes(extent, vec![(drawing, style)]))
    }

    /// Whether everything that the drawing asks for is drawn.
    pub fn complete(&self) -> bool {
        match &self.0 {
            Ink::Chart(layout, _) => layout.complete(),
            Ink::Shapes(..) | Ink::Object(..) => true,
        }
    }

    /// Labels that miss a font or a character. The issue counts bytes of the label.
    pub fn label_issues(&self) -> impl Iterator<Item = (&str, &FontIssue)> {
        let found: Vec<(&str, &FontIssue)> = match &self.0 {
            Ink::Chart(layout, _) => layout
                .font_issues()
                .map(|(label, issue)| (label.text.as_str(), issue))
                .collect(),
            Ink::Object(_, look) => look
                .labels
                .iter()
                .flat_map(|label| {
                    label
                        .layout
                        .issues
                        .iter()
                        .map(|issue| (&*label.text, issue))
                })
                .collect(),
            Ink::Shapes(..) => Vec::new(),
        };
        found.into_iter()
    }

    /// From back to front. `scale` is the number of frame units per EMU of a line width.
    pub fn pieces(&self, frame: Rect, scale: f64) -> Vec<Piece<'_>> {
        let (extent, items, labels) = match &self.0 {
            Ink::Chart(layout, size) => {
                return vec![Piece::Chart {
                    layout,
                    size: *size,
                    frame,
                }];
            }
            Ink::Shapes(extent, items) => (extent.map(|v| v as f64), items, &[][..]),
            Ink::Object(extent, look) => (*extent, &look.shapes, &look.labels[..]),
        };
        let zoom = [
            (frame.right - frame.left) / extent[0],
            (frame.bottom - frame.top) / extent[1],
        ];
        let place = |[x, y]: [f64; 2]| [frame.left + x * zoom[0], frame.top + y * zoom[1]];
        let mut pieces = Vec::new();
        for (drawing, style) in items {
            let left = frame.left + drawing.left_emu as f64 * zoom[0];
            let top = frame.top + drawing.top_emu as f64 * zoom[1];
            let picture = match &drawing.shape {
                Shape::Picture(picture) => Some(picture),
                _ => None,
            };
            if let Some(picture) = picture {
                pieces.push(Piece::Picture {
                    picture,
                    frame: Rect {
                        left,
                        top,
                        right: left + drawing.width_emu as f64 * zoom[0],
                        bottom: top + drawing.height_emu as f64 * zoom[1],
                    },
                    angle: style.angle,
                    flips: [style.flip_x, style.flip_y],
                });
            }
            let Some(path) = outline(drawing) else {
                continue;
            };
            let fill = match &style.fill {
                Some(Fill::Solid(rgba)) if picture.is_none() => Some(*rgba),
                _ => None,
            };
            if fill.is_some() || style.stroke.is_some() {
                pieces.push(Piece::Path {
                    path: turned(&path, drawing, style, zoom, scale),
                    fill,
                    stroke: style.stroke,
                    origin: [left, top],
                });
            }
        }
        for label in labels {
            let Some(line) = label.layout.lines.first() else {
                continue;
            };
            let [x0, y0, x1, y1] = label.clip;
            let ([left, top], [right, bottom]) = (place([x0, y0]), place([x1, y1]));
            pieces.push(Piece::Text {
                text: &label.text,
                line,
                origin: place(label.at),
                zoom,
                rgba: label.rgba,
                clip: Rect {
                    left,
                    top,
                    right,
                    bottom,
                },
            });
        }
        pieces
    }

    /// `frame` is in canvas pixels, `scale` in pixels per EMU of a line width.
    pub fn paint(
        &self,
        canvas: &mut GlyphCanvas,
        frame: Rect,
        scale: f64,
        fonts: &Fonts,
        medium: Medium,
    ) -> Result<()> {
        for piece in self.pieces(frame, scale) {
            match piece {
                Piece::Chart { layout, frame, .. } => {
                    let (left, top) = (frame.left.round(), frame.top.round());
                    let width = (frame.right.round() - left).max(1.);
                    let height = (frame.bottom.round() - top).max(1.);
                    let page = layout
                        .paint_until(width as u32, height as u32, || Ok::<_, RenderError>(()))?;
                    canvas.image(&page, [left as i64, top as i64])?;
                }
                Piece::Picture {
                    picture,
                    frame,
                    angle,
                    flips,
                } => canvas.picture(picture, frame, angle, flips, fonts, medium)?,
                Piece::Path {
                    path,
                    fill,
                    stroke,
                    origin,
                } => canvas.path(&path, fill, stroke, origin, scale)?,
                Piece::Text {
                    line,
                    origin: [x, y],
                    zoom,
                    rgba,
                    clip,
                    ..
                } => {
                    let (width, height) = canvas.size();
                    let edge = |value: f64, limit: u32| value.clamp(0., limit.into());
                    let left = edge(clip.left, width).floor() as u32;
                    let top = edge(clip.top, height).floor() as u32;
                    let right = edge(clip.right, width).ceil() as u32;
                    let bottom = edge(clip.bottom, height).ceil() as u32;
                    if left >= right || top >= bottom {
                        continue;
                    }
                    let mut part =
                        GlyphCanvas::new(right - left, bottom - top, GlyphCanvas::MAX_BYTES)?;
                    let origin = DevicePoint {
                        x: x - f64::from(left),
                        y: y - f64::from(top),
                    };
                    part.stretched_line(fonts, line, origin, zoom, 0, rgba)?;
                    canvas.image(&part.into_image(), [left.into(), top.into()])?;
                }
            }
        }
        Ok(())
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
