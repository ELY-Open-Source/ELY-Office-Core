//! What a view shows. Pictures, hits, carets and selections come from the layout that also exports.

use super::areas::Drawn;
use super::row::{self, Quad, Row};
use super::{Cause, Desk, PageCount, Refused, Result, Revision, Site};
use crate::doc::{OutputPage, PaginationError, ReviewView};
use crate::export::image::PageError;
use crate::export::screen::{self, Stage, Window};
use crate::export::show;
use crate::frame::redrawn;
use crate::model::{
    DocumentId, EMU_PER_LOGICAL_PX, Model, ModelError, Object, ObjectId, Shape, SheetVisibility,
    SlideId, Snapshot, Version,
};
use crate::query::{PAGE_STEP, holds_blocks, inside};
use crate::render::{
    DevicePoint, DeviceRect, GlyphCanvas, RenderError, Rotation, SlideHitMap, SlideTextLine,
    Viewport, layout_slide_text,
};
use crate::table::grid::{ColumnMetrics, GridLayout, GridView, Selection};
use crate::text::{Fonts, TextStyle, boundary};
use crate::{Boundary, EditTarget, FileError, Position, SelectMode, Session, View};

/// Space between two pages in a view.
pub const PAGE_GAP_EMU: i64 = 12 * EMU_PER_LOGICAL_PX;
/// How far from a thin line of a slide a point still counts as on it.
const REACH_PX: f64 = 3.;

/// A view with the sheet or slide it shows.
pub(super) struct Seat {
    pub view: View,
    pub shown: Option<Shown>,
    /// Caret of the text being composed, in its bytes.
    pub caret: usize,
    /// What the last picture showed.
    pub drawn: Option<Drawn>,
    pub review: ReviewView,
    /// The last picture of a slide.
    pub stage: Option<Stage>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Shown {
    Sheet(ObjectId),
    Slide(SlideId),
}

/// What lies under a point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hit {
    pub target: EditTarget,
    /// The nearest text position, when the target's own text was hit.
    pub at: Option<Boundary>,
}

/// Where the selection is in a view, in device pixels. Parts outside the window are left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    pub version: Revision,
    /// The focus of each text range, one logical pixel wide, or the caret of composed text.
    pub carets: Vec<Quad>,
    pub selected: Vec<(EditTarget, Quad)>,
    /// Where the text being composed starts, for the candidate window.
    pub composition: Option<Quad>,
}

impl From<PaginationError> for Refused {
    fn from(error: PaginationError) -> Self {
        let at = |cause: Cause, object: ObjectId| Self {
            site: Some(Site::Object(object)),
            ..cause.into()
        };
        match error {
            PaginationError::Model(error) => error.into(),
            PaginationError::Layout(error) => RenderError::Layout(error).into(),
            PaginationError::Render { object, reason } => at(Cause::Render(reason), object),
            PaginationError::MissingGlyph { object, .. }
            | PaginationError::MissingDate(object)
            | PaginationError::Unsupported(object)
            | PaginationError::Overflow(object) => at(
                Cause::Render(RenderError::UnsupportedObject(object)),
                object,
            ),
            PaginationError::ResourceLimit => RenderError::ResourceLimit.into(),
            PaginationError::StaleLayout => RenderError::StaleFrame.into(),
            error => {
                eprintln!("stage=view_pages error={error:?}");
                RenderError::InvalidGeometry.into()
            }
        }
    }
}

impl From<PageError> for Refused {
    fn from(error: PageError) -> Self {
        let object = |id| Self {
            site: Some(Site::Object(id)),
            ..RenderError::UnsupportedObject(id).into()
        };
        match error {
            PageError::Render(error) => error.into(),
            PageError::Object {
                object: id, source, ..
            } => Self {
                site: Some(Site::Object(id)),
                ..source.unwrap_or(RenderError::UnsupportedObject(id)).into()
            },
            PageError::Show(error) => match error {
                show::Error::Model(error) => error.into(),
                show::Error::Render(error) => error.into(),
                show::Error::Text(error) => RenderError::Layout(error).into(),
                show::Error::UnsupportedObject(id)
                | show::Error::MissingPoster(id)
                | show::Error::TextOverflow(id) => object(id),
                show::Error::UnsupportedSlide(id) => Self {
                    site: Some(Site::Slide(id)),
                    ..Cause::File(FileError::Unsupported).into()
                },
                error => {
                    eprintln!("stage=view_slide error={error:?}");
                    RenderError::InvalidGeometry.into()
                }
            },
            PageError::Limit => RenderError::ResourceLimit.into(),
            PageError::Memory(error) => RenderError::Memory(error).into(),
            PageError::Cancelled => ModelError::Cancelled.into(),
            error => {
                eprintln!("stage=view error={error:?}");
                RenderError::InvalidGeometry.into()
            }
        }
    }
}

/// Device pixels per EMU.
pub(super) fn scale(viewport: Viewport) -> f64 {
    viewport.zoom() * viewport.system_scale() / EMU_PER_LOGICAL_PX as f64
}

/// The device pixel of a page's corner. A page narrower than the window stands in its middle.
pub(super) fn corner(viewport: Viewport, width_emu: i64, top_emu: i64) -> [i64; 2] {
    let scale = scale(viewport);
    let px = |emu: f64| (emu * scale).round() as i64;
    let spare = (i64::from(viewport.width()) - px(width_emu as f64)).max(0) / 2;
    [
        spare - px(viewport.scroll().x),
        px(top_emu as f64) - px(viewport.scroll().y),
    ]
}

fn straight(viewport: Viewport) -> Result<()> {
    if viewport.is_rotated() {
        return Err(RenderError::InvalidGeometry.into());
    }
    Ok(())
}

pub(super) fn upright([x, y]: [f64; 2], [right, bottom]: [f64; 2]) -> Quad {
    [[x, y], [right, y], [right, bottom], [x, bottom]].map(|[x, y]| DevicePoint { x, y })
}

/// The device position of a place on a page whose corner is at `at`.
pub(super) fn place_on_page(at: [i64; 2], scale: f64, x: i64, y: i64) -> [f64; 2] {
    [
        at[0] as f64 + x as f64 * scale,
        at[1] as f64 + y as f64 * scale,
    ]
}

/// Copies opaque rows whose first pixel goes to `at`. Both sides are premultiplied RGBA.
fn copy(pixels: &mut [u8], [width, height]: [u32; 2], at: [i64; 2], source: (&[u8], [u32; 2])) {
    let (data, [columns, rows]) = source;
    let from = (-at[0]).max(0).min(i64::from(columns));
    let to = (i64::from(width) - at[0]).clamp(from, i64::from(columns));
    if from == to {
        return;
    }
    for row in 0..i64::from(rows) {
        let y = at[1] + row;
        if !(0..i64::from(height)).contains(&y) {
            continue;
        }
        let read = (row * i64::from(columns)) as usize * 4;
        let line = &data[read + from as usize * 4..read + to as usize * 4];
        let write = ((y * i64::from(width) + at[0] + from) * 4) as usize;
        pixels[write..write + line.len()].copy_from_slice(line);
    }
}

fn on_view(viewport: Viewport, point: DevicePoint) -> bool {
    (0. ..f64::from(viewport.width())).contains(&point.x)
        && (0. ..f64::from(viewport.height())).contains(&point.y)
}

fn sheets(model: &Model) -> impl Iterator<Item = ObjectId> + '_ {
    let order = model.order().iter().copied();
    order.filter(|&id| {
        let sheet = model.sheet(id);
        sheet.is_some_and(|sheet| sheet.visibility == SheetVisibility::Visible)
    })
}

/// The sheet or slide to draw, or `None` for a document of pages.
pub(super) fn shown(model: &Model, seat: &Seat) -> Option<Shown> {
    if let Some(&first) = model.slides().first() {
        let kept = match seat.shown {
            Some(Shown::Slide(id)) if model.slides().contains(&id) => id,
            _ => first,
        };
        return Some(Shown::Slide(kept));
    }
    let first = sheets(model).next()?;
    Some(Shown::Sheet(match seat.shown {
        Some(Shown::Sheet(id)) if model.sheet(id).is_some() => id,
        _ => first,
    }))
}

pub(super) fn grid(
    model: &Model,
    seat: &Seat,
    viewport: Viewport,
    columns: ColumnMetrics,
    sheet: ObjectId,
) -> Result<GridView> {
    let (width, height) = (viewport.width(), viewport.height());
    let mut grid = GridView::new(width, height, viewport.zoom(), viewport.system_scale())?;
    grid.scroll = viewport.scroll();
    grid.columns = columns;
    let targets = seat.view.selected_targets();
    let mut cells = targets.iter().filter_map(|target| match target {
        EditTarget::Cell(at) if at.table == sheet => Some((at.row, at.column)),
        _ => None,
    });
    let first = cells.clone().next();
    let last = cells.next_back();
    if let (Some(first), Some(last), Object::Table(table)) = (first, last, model.object(sheet)?) {
        grid.selection = Some(Selection::new(table, first, last)?);
    }
    Ok(grid)
}

/// Columns count digits of the workbook's default font.
pub(super) fn columns(
    model: &Model,
    fonts: &mut Fonts,
    viewport: Viewport,
) -> Result<ColumnMetrics> {
    let resolution = (96. * viewport.system_scale()).round() as u32;
    let style = TextStyle::default();
    Ok(ColumnMetrics::screen(model, fonts, &style, resolution)?)
}

/// The lines of a visible cell, unless it shows something else than its stored text.
pub(super) fn cell_rows(
    layout: &GridLayout<'_>,
    index: usize,
    text: &str,
    fonts: &mut Fonts,
) -> Result<Vec<Row>> {
    let Some(placed) = layout.placed_text(index, fonts, &TextStyle::default())? else {
        return Ok(Vec::new());
    };
    if placed.text.value.text != text {
        return Ok(Vec::new());
    }
    let (cos, sin) = Rotation::new(placed.angle).apply(1., 0., 0., 0.);
    let along = [cos * placed.scale, sin * placed.scale];
    let down = [-along[1], along[0]];
    let lines = placed.lines.iter().map(|&(index, base)| {
        let line = placed.text.layout.lines[index].clone();
        let ascent = line.ascent as f64;
        Row {
            origin: [base.x - down[0] * ascent, base.y - down[1] * ascent],
            line,
            base: 0,
            along,
            down,
        }
    });
    Ok(lines.collect())
}

/// The lines of a slide's text box, unless it shows a field instead of its stored text.
pub(super) fn box_rows(
    model: &Model,
    id: ObjectId,
    fonts: &mut Fonts,
    corner: [i64; 2],
    scale: f64,
) -> Result<Vec<Row>> {
    let target = EditTarget::Object(id);
    let Ok(text) = target.text(model) else {
        return Ok(Vec::new());
    };
    let (drawing, _) = model.project_drawing(id)?;
    let mut content = model.presented_box(id)?;
    if content.text() != text {
        return Ok(Vec::new());
    }
    content.width = drawing.width_emu;
    content.height = drawing.height_emu;
    let Some([start, right, _, bottom]) = model.slide_geometry(id)?.text_corners_emu else {
        return Ok(Vec::new());
    };
    // The corners follow the reading direction, which a mirrored box keeps.
    let toward = |end: [f64; 2], length: u64| -> [f64; 2] {
        std::array::from_fn(|i| (end[i] - start[i]) / length.max(1) as f64)
    };
    let across = toward(right, drawing.width_emu);
    let down = toward(bottom, drawing.height_emu);
    let layout = layout_slide_text(fonts, &content)?;
    let size = [layout.width, layout.height].map(|side| side as f64 / 2.);
    let mut rows = Vec::new();
    for line in SlideTextLine::positioned(layout, &content)? {
        if line.label {
            continue;
        }
        let turn = Rotation::new(line.rotation);
        let at = |along: f64, below: f64| -> [f64; 2] {
            let (x, y) = (line.x as f64 + along, line.y as f64 + below);
            let (x, y) = turn.apply(x, y, size[0], size[1]);
            std::array::from_fn(|i| {
                corner[i] as f64 + (start[i] + across[i] * x + down[i] * y) * scale
            })
        };
        // A long step keeps the direction exact.
        const STEP: f64 = 1_048_576.;
        let origin = at(0., 0.);
        let toward = |end: [f64; 2]| std::array::from_fn(|i| (end[i] - origin[i]) / STEP);
        rows.push(Row {
            base: content.paragraphs[line.paragraph].bytes.start,
            origin,
            along: toward(at(STEP, 0.)),
            down: toward(at(0., STEP)),
            line: line.line,
        });
    }
    Ok(rows)
}

/// The topmost text box with a line close to a point. An unfilled box has nothing else to hit.
fn near_text(
    model: &Model,
    slide: SlideId,
    fonts: &mut Fonts,
    (corner, scale): ([i64; 2], f64),
    point: DevicePoint,
) -> Result<Option<ObjectId>> {
    for layer in model.slide_layers(slide)?.iter().rev() {
        let id = layer.id;
        let boxed = matches!(model.object(id)?,
            Object::Drawing(drawing) if matches!(drawing.shape, Shape::TextBox(_)));
        if boxed
            && model.slide_object_visible(id)?
            && row::near(&box_rows(model, id, fonts, corner, scale)?, point, REACH_PX)
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

impl Desk {
    pub(super) fn seat(&self, number: u64) -> Result<(&Seat, Viewport)> {
        let seat = self.views.get(&number).ok_or(Cause::MissingView)?;
        let viewport = seat.view.viewport().ok_or(RenderError::InvalidGeometry)?;
        Ok((seat, viewport))
    }

    /// Width and height of a view's window in device pixels.
    pub fn window(&self, number: u64) -> Result<(u32, u32)> {
        let (_, viewport) = self.seat(number)?;
        Ok((viewport.width(), viewport.height()))
    }

    /// Brings up the pages of the review view that this view shows.
    pub(super) fn turn_to(&mut self, number: u64) -> Result<()> {
        let review = self.views.get(&number).ok_or(Cause::MissingView)?.review;
        let current = std::mem::replace(&mut self.options.review, review);
        if current != review {
            // Each review view keeps its own pages, so views side by side do not lay out anew.
            let kept = |review: ReviewView| review as usize;
            std::mem::swap(&mut self.pages, &mut self.others[kept(current)]);
            std::mem::swap(&mut self.pages, &mut self.others[kept(review)]);
        }
        Ok(())
    }

    /// Lays out pages until the window is full and returns them with their corners in the window.
    pub(super) fn visible_pages(
        &mut self,
        snapshot: &Snapshot,
        viewport: Viewport,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<(u32, [i64; 2])>> {
        straight(viewport)?;
        let (pages, fonts, options) = (&mut self.pages, &mut self.fonts, &self.options);
        let mut progress = pages.through(snapshot, fonts, options, 1)?;
        let mut found = Vec::new();
        let (mut top, mut number) = (0, 1);
        loop {
            if number > progress.confirmed {
                if cancelled() {
                    return Err(ModelError::Cancelled.into());
                }
                if progress.total.is_none() {
                    progress = pages.through(snapshot, fonts, options, number)?;
                }
                if number > progress.confirmed {
                    return Ok(found);
                }
            }
            let page = pages.page(snapshot, number)?;
            let at = corner(viewport, page.width, top);
            if at[1] >= i64::from(viewport.height()) {
                return Ok(found);
            }
            let end = corner(viewport, page.width, top + page.height);
            if end[1] > 0 {
                found.push((number, at));
            }
            top += page.height + PAGE_GAP_EMU;
            number += 1;
        }
    }

    /// Lays out pages up to this one, as the view shows them.
    pub(super) fn count_pages(
        &mut self,
        session: &Session<'_>,
        number: u64,
        through: u32,
        snapshot: Snapshot,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PageCount> {
        self.turn_to(number)?;
        let (snapshot, _) = self.seen_by(session, number, snapshot)?;
        let seat = self.views.get(&number).ok_or(Cause::MissingView)?;
        if through == 0 || shown(snapshot.model(), seat).is_some() {
            return Err(ModelError::InvalidLocation.into());
        }
        let (pages, fonts, options) = (&mut self.pages, &mut self.fonts, &self.options);
        let mut next = PAGE_STEP.min(through);
        loop {
            if cancelled() {
                return Err(ModelError::Cancelled.into());
            }
            let progress = pages.through(&snapshot, fonts, options, next)?;
            let total = progress.total.unwrap_or(through);
            (self.watch).advance(u64::from(progress.confirmed), Some(u64::from(total)));
            if progress.total.is_some() || next == through {
                return Ok(PageCount {
                    confirmed: progress.confirmed,
                    total: progress.total,
                });
            }
            next = next.saturating_add(PAGE_STEP).min(through);
        }
    }

    /// Draws a view into cleared premultiplied RGBA pixels of its window size and reports whether
    /// a font had to be replaced. Everything beside the pages or the slide stays transparent.
    pub fn paint(
        &mut self,
        session: &Session<'_>,
        id: DocumentId,
        number: u64,
        pixels: &mut [u8],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool> {
        self.turn_to(number)?;
        let snapshot = session.document(id)?.snapshot()?;
        let (snapshot, composed) = self.seen_by(session, number, snapshot)?;
        let replaced = self.draw(&snapshot, number, pixels, cancelled)? || self.fonts_failed;
        if let Some(composed) = &composed {
            self.mark_composed(&snapshot, number, composed, pixels, cancelled)?;
        }
        self.drew(&snapshot, number, composed.as_ref(), cancelled)?;
        Ok(replaced)
    }

    fn draw(
        &mut self,
        snapshot: &Snapshot,
        number: u64,
        pixels: &mut [u8],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let viewport = self.seat(number)?.1;
        let columns = columns(snapshot.model(), &mut self.fonts, viewport)?;
        let (seat, _) = self.seat(number)?;
        let window = [viewport.width(), viewport.height()];
        if pixels.len() as u64 != u64::from(window[0]) * u64::from(window[1]) * 4 {
            return Err(RenderError::InvalidGeometry.into());
        }
        let scale = scale(viewport);
        match shown(snapshot.model(), seat) {
            Some(Shown::Sheet(sheet)) => {
                let grid = grid(snapshot.model(), seat, viewport, columns, sheet)?;
                let layout = grid.layout(snapshot, sheet)?;
                let whole = DeviceRect {
                    x: 0,
                    y: 0,
                    width: window[0],
                    height: window[1],
                };
                let style = TextStyle::default();
                let tile = layout.paint(&mut self.fonts, &style, whole, GlyphCanvas::MAX_BYTES)?;
                pixels.copy_from_slice(tile.pixels());
                Ok(false)
            }
            Some(Shown::Slide(slide)) => {
                straight(viewport)?;
                let size = snapshot.model().slide_size();
                let size = size.ok_or(RenderError::InvalidGeometry)?;
                let seat = self.views.get_mut(&number).ok_or(Cause::MissingView)?;
                let last = seat.stage.take();
                let last =
                    last.and_then(|last| redrawn(last.snapshot(), snapshot).map(|ids| (last, ids)));
                let fonts = &mut self.fonts;
                let stop = &mut || cancelled();
                let stage = Stage::new(snapshot, slide, fonts, scale, last, stop)?;
                let at = corner(viewport, size.width_emu as i64, 0);
                let image = stage.image();
                let source = (image.rgba.as_slice(), [image.width, image.height]);
                copy(pixels, window, at, source);
                let replaced = !stage.issues().is_empty();
                seat.stage = Some(stage);
                Ok(replaced)
            }
            None => {
                let mut replaced = false;
                for (physical, at) in self.visible_pages(snapshot, viewport, cancelled)? {
                    let page = self.pages.page(snapshot, physical)?;
                    replaced |= page.lines.iter().any(|line| !line.issues.is_empty());
                    let side = [page.width, page.height].map(|v| (v as f64 * scale).round() as i64);
                    let from: [i64; 2] = std::array::from_fn(|i| at[i].max(0));
                    let to: [i64; 2] =
                        std::array::from_fn(|i| (at[i] + side[i]).min(i64::from(window[i])));
                    if to[0] <= from[0] || to[1] <= from[1] {
                        continue;
                    }
                    let part = Window {
                        origin: [from[0] - at[0], from[1] - at[1]],
                        width: (to[0] - from[0]) as u32,
                        height: (to[1] - from[1]) as u32,
                        scale,
                    };
                    let image =
                        screen::page(snapshot, &self.fonts, page, &part, [255; 4], &mut || {
                            cancelled()
                        })?;
                    let source = (image.rgba.as_slice(), [image.width, image.height]);
                    copy(pixels, window, from, source);
                }
                Ok(replaced)
            }
        }
    }

    /// The page under a point with the point in its own EMUs. Text beside a line belongs to it.
    fn aim(
        &mut self,
        snapshot: &Snapshot,
        viewport: Viewport,
        point: DevicePoint,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Aimed>> {
        let scale = scale(viewport);
        for (physical, at) in self.visible_pages(snapshot, viewport, cancelled)? {
            let page = self.pages.page(snapshot, physical)?;
            let x = ((point.x - at[0] as f64) / scale).floor() as i64;
            let y = ((point.y - at[1] as f64) / scale).floor() as i64;
            if !(0..page.width).contains(&x) || !(0..page.height).contains(&y) {
                continue;
            }
            let image = page.images.iter().rev().find(|image| {
                let area = image.bounds;
                !image.behind
                    && !image.repeated
                    && (area.left..area.right).contains(&x)
                    && (area.top..area.bottom).contains(&y)
            });
            if let Some(image) = image {
                return Ok(Some(Aimed::Object(image.object)));
            }
            for (x, y) in std::iter::once((x, y)).chain(beside(page, x, y)) {
                if self.pages.hit(snapshot, physical, x, y)?.is_some() {
                    return Ok(Some(Aimed::Text {
                        physical,
                        point: (x, y),
                    }));
                }
            }
            return Ok(None);
        }
        Ok(None)
    }

    pub(super) fn hit(
        &mut self,
        session: &Session<'_>,
        id: DocumentId,
        number: u64,
        point: DevicePoint,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Hit>> {
        self.turn_to(number)?;
        let snapshot = session.document(id)?.snapshot()?;
        let model = snapshot.model();
        let viewport = self.seat(number)?.1;
        let columns = columns(snapshot.model(), &mut self.fonts, viewport)?;
        let (seat, _) = self.seat(number)?;
        if !on_view(viewport, point) {
            return Ok(None);
        }
        let in_text = |target: EditTarget, byte: Option<usize>| -> Result<Hit> {
            let text = byte.map(|byte| Ok::<_, ModelError>((target.text(model)?, byte)));
            let at = text.transpose()?;
            Ok(Hit {
                target,
                at: at.and_then(|(text, byte)| boundary(text, Position::Utf8(byte))),
            })
        };
        match shown(model, seat) {
            Some(Shown::Sheet(sheet)) => {
                let grid = grid(model, seat, viewport, columns, sheet)?;
                let layout = grid.layout(&snapshot, sheet)?;
                let Some(cell) = layout.hit(point)? else {
                    return Ok(None);
                };
                let target = EditTarget::Cell(cell);
                let text = target.text(model)?;
                let index = layout.visible().iter().position(|c| c.address == cell);
                let rows = match index {
                    Some(index) => cell_rows(&layout, index, text, &mut self.fonts)?,
                    None => Vec::new(),
                };
                in_text(target, row::hit(&rows, text, point)).map(Some)
            }
            Some(Shown::Slide(slide)) => {
                straight(viewport)?;
                let size = model.slide_size().ok_or(RenderError::InvalidGeometry)?;
                let (at, scale) = (corner(viewport, size.width_emu as i64, 0), scale(viewport));
                let place = [
                    (point.x - at[0] as f64) / scale,
                    (point.y - at[1] as f64) / scale,
                ];
                let map = SlideHitMap::new(&snapshot, slide, &mut self.fonts)?;
                let id = match map.hit(place, REACH_PX / scale)? {
                    Some(hit) => hit.id,
                    None => match near_text(model, slide, &mut self.fonts, (at, scale), point)? {
                        Some(id) => id,
                        None => return Ok(None),
                    },
                };
                let target = EditTarget::Object(id);
                let rows = box_rows(model, id, &mut self.fonts, at, scale)?;
                let byte = target
                    .text(model)
                    .ok()
                    .and_then(|text| row::hit(&rows, text, point));
                in_text(target, byte).map(Some)
            }
            None => match self.aim(&snapshot, viewport, point, cancelled)? {
                None => Ok(None),
                Some(Aimed::Object(id)) => in_text(EditTarget::Object(id), None).map(Some),
                Some(Aimed::Text { physical, point }) => {
                    let found = self.pages.hit(&snapshot, physical, point.0, point.1)?;
                    found
                        .map(|found| in_text(found.target, Some(found.byte)))
                        .transpose()
                }
            },
        }
    }

    /// Selects what lies under a point. A miss keeps the selection.
    pub(super) fn select_point(
        &mut self,
        session: &Session<'_>,
        expected: Version,
        number: u64,
        (point, mode): (DevicePoint, SelectMode),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<()> {
        self.turn_to(number)?;
        let snapshot = session
            .document(expected.document)?
            .checked_snapshot(expected)?;
        let (seat, viewport) = self.seat(number)?;
        if on_view(viewport, point) && shown(snapshot.model(), seat).is_none() {
            let aimed = self.aim(&snapshot, viewport, point, cancelled)?;
            if let Some(Aimed::Text { physical, point }) = aimed {
                let seat = self.views.get_mut(&number).ok_or(Cause::MissingView)?;
                let pages = &self.pages;
                session.point_page(&mut seat.view, expected, pages, physical, point, mode)?;
                return Ok(());
            }
        }
        let Some(hit) = self.hit(session, expected.document, number, point, cancelled)? else {
            return Ok(());
        };
        let seat = self.views.get_mut(&number).ok_or(Cause::MissingView)?;
        match (hit.target, hit.at) {
            // A click on a cell selects the cell. Its text is entered with a text selection.
            (EditTarget::Object(_), Some(at)) => {
                let at = Position::Utf8(at.utf8);
                session.select_text(&mut seat.view, expected, hit.target, at, mode)?;
            }
            _ => session.select_target(&mut seat.view, expected, hit.target, mode)?,
        }
        Ok(())
    }

    pub(super) fn geometry(
        &mut self,
        session: &Session<'_>,
        id: DocumentId,
        number: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Geometry> {
        self.turn_to(number)?;
        let current = session.document(id)?.snapshot()?;
        let version = current.version().into();
        let (snapshot, composed) = self.seen_by(session, number, current)?;
        let (seat, viewport) = self.seat(number)?;
        let shown = shown(snapshot.model(), seat);
        let mut found = match shown {
            _ if composed.is_some() => {
                let mut found = Geometry::default();
                if let Some(composed) = &composed {
                    let placed = self.placed(&snapshot, number, composed, cancelled)?;
                    found.carets.extend(placed.caret);
                    found.composition = placed.start;
                }
                found
            }
            Some(Shown::Sheet(sheet)) => {
                self.sheet_geometry(session, &snapshot, number, viewport, sheet)?
            }
            Some(Shown::Slide(slide)) => {
                self.slide_geometry(session, &snapshot, number, viewport, slide)?
            }
            None => self.page_geometry(session, &snapshot, number, viewport, cancelled)?,
        };
        found.version = version;
        let on_window = |quad: &Quad| {
            let reach = |pick: fn(&DevicePoint) -> f64, limit: u32| {
                quad.iter().any(|p| pick(p) > 0.) && quad.iter().any(|p| pick(p) < f64::from(limit))
            };
            reach(|p| p.x, viewport.width()) && reach(|p| p.y, viewport.height())
        };
        found.carets.retain(on_window);
        found.selected.retain(|(_, quad)| on_window(quad));
        Ok(found)
    }

    fn page_geometry(
        &mut self,
        session: &Session<'_>,
        snapshot: &Snapshot,
        number: u64,
        viewport: Viewport,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Geometry> {
        let visible = self.visible_pages(snapshot, viewport, cancelled)?;
        let view = &self.views.get(&number).ok_or(Cause::MissingView)?.view;
        let scale = scale(viewport);
        let place = |at: [i64; 2], x: i64, y: i64| place_on_page(at, scale, x, y);
        let expected = snapshot.version();
        let stops = match session.selection_positions(view, expected, &self.pages) {
            // The end of the selection may lie on a page that nobody has looked at yet.
            Err(PaginationError::IncompleteLayout) => {
                self.pages
                    .finish(snapshot, &mut self.fonts, &self.options)?;
                session.selection_positions(view, expected, &self.pages)?
            }
            stops => stops?,
        };
        let mut found = Geometry::default();
        for [anchor, focus] in stops {
            for (stop, composing) in [(focus, false), (anchor, true)] {
                let Some(stop) = stop else { continue };
                if composing && view.preedit().is_none() {
                    continue;
                }
                let shown = visible.iter().find(|(physical, _)| *physical == stop.page);
                let Some(&(_, at)) = shown else { continue };
                let item = &self.pages.page(snapshot, stop.page)?.lines[stop.line];
                let (x, y) = item.level(stop.x, stop.y);
                let far = item.on_page(x + EMU_PER_LOGICAL_PX, y + item.line.thickness);
                let start = place(at, stop.x.min(far.0), stop.y.min(far.1));
                let end = place(at, stop.x.max(far.0), stop.y.max(far.1));
                if composing {
                    found.composition = Some(upright(start, end));
                } else {
                    found.carets.push(upright(start, end));
                }
            }
        }
        let ranges = session.text_ranges(view)?;
        let texts = ranges
            .iter()
            .map(|range| (range.target, range.target, range.bytes()));
        let mut wanted: Vec<_> = texts.filter(|(_, _, bytes)| !bytes.is_empty()).collect();
        if ranges.is_empty() {
            let model = snapshot.model();
            let whole = |target: EditTarget| 0..target.text(model).map_or(0, str::len);
            for target in view.selected_targets() {
                match target {
                    EditTarget::Cell(at) if holds_blocks(model, at) => {
                        let parts = inside(model, at)?.into_iter();
                        wanted.extend(parts.map(|part| (target, part, whole(part))));
                    }
                    _ => wanted.push((target, target, whole(target))),
                }
            }
        }
        for &(physical, at) in &visible {
            for (target, part, bytes) in &wanted {
                let areas = self
                    .pages
                    .selected(snapshot, physical, *part, bytes.clone())?;
                let page = self.pages.page(snapshot, physical)?;
                let images = page.images.iter();
                let images = images
                    .filter(|image| !image.repeated && *part == EditTarget::Object(image.object));
                for area in areas.into_iter().chain(images.map(|image| image.bounds)) {
                    let quad = upright(
                        place(at, area.left, area.top),
                        place(at, area.right, area.bottom),
                    );
                    found.selected.push((*target, quad));
                }
            }
        }
        Ok(found)
    }

    fn sheet_geometry(
        &mut self,
        session: &Session<'_>,
        snapshot: &Snapshot,
        number: u64,
        viewport: Viewport,
        sheet: ObjectId,
    ) -> Result<Geometry> {
        let model = snapshot.model();
        let columns = columns(model, &mut self.fonts, viewport)?;
        let (seat, _) = self.seat(number)?;
        let layout = grid(model, seat, viewport, columns, sheet)?;
        let layout = layout.layout(snapshot, sheet)?;
        let ranges = session.text_ranges(&seat.view)?;
        let composing = seat.view.preedit().is_some();
        let mut found = Geometry::default();
        for (index, cell) in layout.visible().iter().enumerate() {
            let target = EditTarget::Cell(cell.address);
            let mut in_text = ranges
                .iter()
                .filter(|range| range.target == target)
                .peekable();
            if in_text.peek().is_none() {
                if cell.selected {
                    let area = cell.clip;
                    let start = [f64::from(area.x), f64::from(area.y)];
                    let end = [
                        f64::from(area.x + area.width),
                        f64::from(area.y + area.height),
                    ];
                    found.selected.push((target, upright(start, end)));
                }
                continue;
            }
            let text = target.text(model)?;
            let rows = cell_rows(&layout, index, text, &mut self.fonts)?;
            for range in in_text {
                add_text(&mut found, &rows, text, range, composing);
            }
        }
        Ok(found)
    }

    fn slide_geometry(
        &mut self,
        session: &Session<'_>,
        snapshot: &Snapshot,
        number: u64,
        viewport: Viewport,
        slide: SlideId,
    ) -> Result<Geometry> {
        straight(viewport)?;
        let model = snapshot.model();
        let (seat, _) = self.seat(number)?;
        let size = model.slide_size().ok_or(RenderError::InvalidGeometry)?;
        let (at, scale) = (corner(viewport, size.width_emu as i64, 0), scale(viewport));
        let ranges = session.text_ranges(&seat.view)?;
        let composing = seat.view.preedit().is_some();
        let targets = seat.view.selected_targets();
        let mut found = Geometry::default();
        for target in targets {
            let EditTarget::Object(id) = target else {
                continue;
            };
            if model.slide_of(id)? != Some(slide) {
                continue;
            }
            let mut in_text = ranges
                .iter()
                .filter(|range| range.target == target)
                .peekable();
            if in_text.peek().is_none() {
                let corners = model.slide_geometry(id)?.corners_emu;
                let quad = corners.map(|[x, y]| DevicePoint {
                    x: at[0] as f64 + x * scale,
                    y: at[1] as f64 + y * scale,
                });
                found.selected.push((target, quad));
                continue;
            }
            let text = target.text(model)?;
            let rows = box_rows(model, id, &mut self.fonts, at, scale)?;
            for range in in_text {
                add_text(&mut found, &rows, text, range, composing);
            }
        }
        Ok(found)
    }
}

fn add_text(
    found: &mut Geometry,
    rows: &[Row],
    text: &str,
    range: &crate::TextRange,
    composing: bool,
) {
    let width = EMU_PER_LOGICAL_PX as f64;
    let bytes = range.bytes();
    found
        .carets
        .extend(row::caret(rows, text, range.focus.utf8, width));
    if composing {
        found.composition = row::caret(rows, text, bytes.start, width);
    }
    let areas = row::selected(rows, text, &bytes).into_iter();
    found
        .selected
        .extend(areas.map(|quad| (range.target, quad)));
}

enum Aimed {
    Object(ObjectId),
    Text { physical: u32, point: (i64, i64) },
}

/// Points on the lines nearest to a place without text, closest first.
fn beside(page: &OutputPage, x: i64, y: i64) -> impl Iterator<Item = (i64, i64)> + use<> {
    let mut near: Vec<_> = page
        .lines
        .iter()
        .filter(|item| item.line.thickness > 0)
        .map(|item| {
            let b = item.bounds();
            let on = (
                x.clamp(b.left, (b.right - 1).max(b.left)),
                y.clamp(b.top, (b.bottom - 1).max(b.top)),
            );
            ((on.1.abs_diff(y), on.0.abs_diff(x)), on)
        })
        .collect();
    near.sort_unstable();
    near.into_iter().map(|(_, on)| on)
}
