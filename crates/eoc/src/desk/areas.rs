//! Which parts of the picture a host still shows no longer match the document.

use super::compose::Composed;
use super::row::Quad;
use super::screen::{Shown, box_rows, columns, corner, grid, scale, shown};
use super::{Cause, Desk, Result};
use crate::Session;
use crate::doc::{OutputPage, PrintedLine, Turn};
use crate::model::{ChangeSet, Model, Object, ObjectId, Shape, SlideId, Snapshot, Table};
use crate::render::{DevicePoint, DeviceRect, RenderError, Viewport};
use crate::table::grid::{GridLayout, GridView};
use crate::text::Cluster;

/// More areas than this are joined into one.
const MOST: usize = 16;

/// The marks of the last picture of a view.
pub(super) struct Drawn {
    viewport: Viewport,
    snapshot: Snapshot,
    marks: Marks,
    /// The boxes of underlined text that was being composed.
    composed: Vec<Quad>,
}

enum Marks {
    Pages(Vec<(u32, [i64; 2], OutputPage)>),
    Sheet(ObjectId, Box<GridView>),
    Slide(SlideId),
}

/// Left, top, right and bottom.
type Sides = [f64; 4];

fn same_cluster(a: &Cluster, b: &Cluster) -> bool {
    (a.start, a.font, a.size_emu, a.x_size_emu, a.sideways)
        == (b.start, b.font, b.size_emu, b.x_size_emu, b.sideways)
        && a.axes == b.axes
        && a.synthesis == b.synthesis
        && a.glyphs == b.glyphs
}

/// Whether two lines look the same, wherever their text is stored.
fn same_line(a: &PrintedLine, b: &PrintedLine) -> bool {
    (a.x, a.baseline, a.turn, a.color, a.clip) == (b.x, b.baseline, b.turn, b.color, b.clip)
        && (a.line.ascent, a.line.thickness) == (b.line.ascent, b.line.thickness)
        && a.line.clusters.len() == b.line.clusters.len()
        && a.line
            .clusters
            .iter()
            .zip(&b.line.clusters)
            .all(|(a, b)| same_cluster(a, b))
}

/// The line's box with room for letters that reach out of it.
fn line_sides(item: &PrintedLine) -> [i64; 4] {
    let line = &item.line;
    let sizes = line.clusters.iter().map(|c| c.size_emu.max(c.x_size_emu));
    let em = sizes.max().unwrap_or(line.thickness);
    if item.turn != Turn::None {
        let b = item.bounds();
        return [b.left - em, b.top - em, b.right + em, b.bottom + em];
    }
    let top = item.baseline - line.ascent;
    [
        item.x - em,
        top.min(item.baseline - em * 5 / 4),
        item.x + line.advance + em,
        (top + line.thickness).max(item.baseline + em / 2),
    ]
}

/// Adds the marks between the common start and the common end of two lists.
fn compare<T>(
    (old, new): (&[T], &[T]),
    same: impl Fn(&T, &T) -> bool,
    sides: impl Fn(&T) -> [i64; 4],
    found: &mut Vec<[i64; 4]>,
) {
    let head = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| same(a, b))
        .count();
    let changed = old[..old.len() - tail]
        .iter()
        .chain(&new[..new.len() - tail]);
    found.extend(changed.map(sides));
}

fn same_picture(a: &Model, b: &Model, id: ObjectId) -> bool {
    a.object(id) == b.object(id) && a.drawing_style(id) == b.drawing_style(id)
}

fn page_changes(
    (old, before): (&OutputPage, &Model),
    (new, after): (&OutputPage, &Model),
) -> Vec<[i64; 4]> {
    let mut found = Vec::new();
    compare((&old.lines, &new.lines), same_line, line_sides, &mut found);
    compare(
        (&old.rects, &new.rects),
        |a, b| a == b,
        |r| [r.x, r.y, r.x + r.width, r.y + r.height],
        &mut found,
    );
    compare(
        (&old.unread, &new.unread),
        |a, b| a.bounds == b.bounds,
        |mark| {
            let sides = mark.bounds;
            [sides.left, sides.top, sides.right, sides.bottom]
        },
        &mut found,
    );
    compare(
        (&old.images, &new.images),
        |a, b| a == b && same_picture(before, after, a.object),
        |image| {
            // A turned picture reaches at most half its diagonal from its middle.
            let reach = (image.width + image.height) / 2;
            let (x, y) = (image.x + image.width / 2, image.y + image.height / 2);
            [x - reach, y - reach, x + reach, y + reach]
        },
        &mut found,
    );
    compare(
        (&old.equations, &new.equations),
        |a, b| (a.x, a.y, a.color, &a.layout) == (b.x, b.y, b.color, &b.layout),
        |item| {
            let (width, height) = (item.layout.width_emu(), item.layout.height_emu());
            let spare = height / 2;
            [
                item.x - spare,
                item.y - spare,
                item.x + width + spare,
                item.y + height + spare,
            ]
        },
        &mut found,
    );
    found
}

/// Whole device pixels of the window that the sides touch, with one more for rounding.
fn device(viewport: Viewport, at: [i64; 2], scale: f64, sides: Sides) -> Option<DeviceRect> {
    let limits = [viewport.width(), viewport.height()].map(f64::from);
    let low: [f64; 2] = std::array::from_fn(|i| {
        ((at[i] as f64 + sides[i] * scale).floor() - 1.).clamp(0., limits[i])
    });
    let high: [f64; 2] = std::array::from_fn(|i| {
        ((at[i] as f64 + sides[i + 2] * scale).ceil() + 1.).clamp(0., limits[i])
    });
    (low[0] < high[0] && low[1] < high[1]).then(|| DeviceRect {
        x: low[0] as u32,
        y: low[1] as u32,
        width: (high[0] - low[0]) as u32,
        height: (high[1] - low[1]) as u32,
    })
}

fn joined(areas: Vec<DeviceRect>) -> Vec<DeviceRect> {
    if areas.len() <= MOST {
        return areas;
    }
    let all = areas.into_iter().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        DeviceRect {
            x,
            y,
            width: (a.x + a.width).max(b.x + b.width) - x,
            height: (a.y + a.height).max(b.y + b.height) - y,
        }
    });
    all.into_iter().collect()
}

/// `None` when more than single cells changed.
fn cell_changes(
    viewport: Viewport,
    before: &GridLayout<'_>,
    after: &GridLayout<'_>,
    [old, new]: [&Table; 2],
) -> Result<Option<Vec<DeviceRect>>> {
    // A chart or picture may show any cell, and a fill or border reaches its neighbours.
    if !old.drawings().is_empty() || !new.drawings().is_empty() || old.grid() != new.grid() {
        return Ok(None);
    }
    let Some(changed) = after.changed_since(before)? else {
        return Ok(None);
    };
    // Long text runs over empty neighbours, so a change can show along the whole row.
    let rows = changed.into_iter().map(|index| DeviceRect {
        x: 0,
        width: viewport.width(),
        ..after.visible()[index].clip
    });
    let mut areas: Vec<DeviceRect> = rows.collect();
    areas.dedup();
    Ok(Some(areas))
}

fn quad_sides(quad: &Quad) -> Sides {
    let side = |pick: fn(&DevicePoint) -> f64, start: f64, join: fn(f64, f64) -> f64| {
        quad.iter().map(pick).fold(start, join)
    };
    [
        side(|p| p.x, f64::INFINITY, f64::min),
        side(|p| p.y, f64::INFINITY, f64::min),
        side(|p| p.x, f64::NEG_INFINITY, f64::max),
        side(|p| p.y, f64::NEG_INFINITY, f64::max),
    ]
}

impl Desk {
    fn marks(
        &mut self,
        snapshot: &Snapshot,
        number: u64,
        composed: Option<&Composed>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Drawn> {
        let composed = match composed {
            Some(composed) => self.placed(snapshot, number, composed, cancelled)?.text,
            None => Vec::new(),
        };
        let viewport = self.seat(number)?.1;
        let columns = columns(snapshot.model(), &mut self.fonts, viewport)?;
        let (seat, _) = self.seat(number)?;
        let model = snapshot.model();
        let marks = match shown(model, seat) {
            Some(Shown::Slide(slide)) => Marks::Slide(slide),
            Some(Shown::Sheet(sheet)) => Marks::Sheet(
                sheet,
                Box::new(grid(model, seat, viewport, columns, sheet)?),
            ),
            None => {
                let visible = self.visible_pages(snapshot, viewport, cancelled)?;
                let pages = visible.into_iter().map(|(physical, at)| {
                    let page = self.pages.page(snapshot, physical)?;
                    Ok((physical, at, page.clone()))
                });
                Marks::Pages(pages.collect::<Result<_>>()?)
            }
        };
        Ok(Drawn {
            viewport,
            snapshot: snapshot.clone(),
            marks,
            composed,
        })
    }

    /// Remembers what a finished picture shows.
    pub(super) fn drew(
        &mut self,
        snapshot: &Snapshot,
        number: u64,
        composed: Option<&Composed>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<()> {
        let drawn = self.marks(snapshot, number, composed, cancelled)?;
        let seat = self.views.get_mut(&number).ok_or(Cause::MissingView)?;
        seat.drawn = Some(drawn);
        Ok(())
    }

    /// Where the last picture of a view is out of date. `None` asks for the whole window.
    pub(super) fn areas(
        &mut self,
        session: &Session<'_>,
        current: Snapshot,
        number: u64,
    ) -> Result<Option<Vec<DeviceRect>>> {
        let seat = self.views.get(&number).ok_or(Cause::MissingView)?;
        let drawn = seat.drawn.as_ref().map(|old| old.viewport);
        let Some(viewport) = drawn.filter(|old| seat.view.viewport() == Some(*old)) else {
            return Ok(None);
        };
        self.turn_to(number)?;
        let (snapshot, composed) = self.seen_by(session, number, current)?;
        let new = self.marks(&snapshot, number, composed.as_ref(), &|| false)?;
        let seat = self.views.get(&number).ok_or(Cause::MissingView)?;
        let Some(old) = &seat.drawn else {
            return Ok(None);
        };
        let scale = scale(viewport);
        let (before, after) = (old.snapshot.model(), snapshot.model());
        let moved = if old.composed == new.composed {
            Vec::new()
        } else {
            let boxes = old.composed.iter().chain(&new.composed);
            boxes.map(quad_sides).collect()
        };
        let mut areas = match (&old.marks, &new.marks) {
            (Marks::Pages(old), Marks::Pages(new)) => {
                let fixed = old.len() == new.len()
                    && old.iter().zip(new).all(|((n, at, a), (m, to, b))| {
                        (n, at, a.width, a.height) == (m, to, b.width, b.height)
                    });
                if !fixed {
                    return Ok(None);
                }
                let mut areas = Vec::new();
                for ((_, at, old), (_, _, new)) in old.iter().zip(new) {
                    for sides in page_changes((old, before), (new, after)) {
                        let sides = sides.map(|side| side as f64);
                        areas.extend(device(viewport, *at, scale, sides));
                    }
                }
                areas
            }
            (Marks::Sheet(a, grid), Marks::Sheet(b, now)) if a == b => {
                let tables = [before, after].map(|model| model.object(*a));
                let (Object::Table(first), Object::Table(second)) = (tables[0]?, tables[1]?) else {
                    return Ok(None);
                };
                let layouts = (grid.layout(&old.snapshot, *a)?, now.layout(&snapshot, *a)?);
                let changed = cell_changes(viewport, &layouts.0, &layouts.1, [first, second])?;
                match changed {
                    Some(areas) => areas,
                    None => return Ok(None),
                }
            }
            (Marks::Slide(a), Marks::Slide(b)) if a == b => {
                let (slide, before) = (*a, old.snapshot.clone());
                match self.slide_areas(&before, &snapshot, viewport, slide)? {
                    Some(areas) => areas,
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let moved = moved.into_iter();
        areas.extend(moved.filter_map(|sides| device(viewport, [0; 2], 1., sides)));
        Ok(Some(joined(areas)))
    }

    fn slide_areas(
        &mut self,
        before: &Snapshot,
        after: &Snapshot,
        viewport: Viewport,
        slide: SlideId,
    ) -> Result<Option<Vec<DeviceRect>>> {
        let changes = ChangeSet::between(before.model(), after.model());
        if !changes.styles.is_empty()
            || changes.theme
            || changes.slides.contains(&slide)
            || !changes.reordered.is_empty()
        {
            return Ok(None);
        }
        let size = after.model().slide_size();
        let size = size.ok_or(RenderError::InvalidGeometry)?;
        if before.model().slide_size() != Some(size) {
            return Ok(None);
        }
        let (at, scale) = (corner(viewport, size.width_emu as i64, 0), scale(viewport));
        let named = [
            &changes.inserted,
            &changes.updated,
            &changes.removed,
            &changes.invalidated,
        ];
        let mut areas = Vec::new();
        for &id in named.into_iter().flatten() {
            for model in [before.model(), after.model()] {
                if model.slide_of(id).ok().flatten() != Some(slide) {
                    continue;
                }
                if let Some(ink) = model.slide_geometry(id)?.visible_bounds {
                    let sides = [
                        ink.left_emu as f64,
                        ink.top_emu as f64,
                        ink.left_emu as f64 + ink.width_emu as f64,
                        ink.top_emu as f64 + ink.height_emu as f64,
                    ];
                    areas.extend(device(viewport, at, scale, sides));
                }
                let boxed = matches!(model.object(id)?,
                    Object::Drawing(d)
                        if matches!(d.shape, Shape::TextBox(_)));
                if !boxed {
                    continue;
                }
                // Text may leave its box, and its letters their lines.
                for row in box_rows(model, id, &mut self.fonts, at, scale)? {
                    let quad = row.quad(0., row.line.advance as f64);
                    let spare = row.line.thickness as f64 * scale;
                    let [left, top, right, bottom] = quad_sides(&quad);
                    let sides = [left - spare, top - spare, right + spare, bottom + spare];
                    areas.extend(device(viewport, [0; 2], 1., sides));
                }
            }
        }
        Ok(Some(joined(areas)))
    }
}
