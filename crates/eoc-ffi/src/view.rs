use std::num::NonZeroU64;
use std::sync::{Arc, Mutex, MutexGuard};

use eoc::model::{EditTarget, ModelError, Version};
use eoc::render::{
    CpuTile, DevicePoint, DeviceRect, DisplayList, Draw, Overlay, Point, Rect, Target, Viewport,
};
use eoc::{DeleteDirection, Layout, Position, SelectMode, TextRange, View};

use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::{DocumentCell, revision, target};
use crate::engine::Engine;
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, input, inputs, text, value};
use crate::registry;

pub(crate) struct ViewCell {
    pub(crate) document: Arc<DocumentCell>,
    view: Mutex<View>,
}

pub(crate) struct FrameCell {
    engine: Arc<Engine>,
    list: DisplayList,
}

impl ViewCell {
    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, View>, Failure> {
        self.view.lock().map_err(Failure::poisoned)
    }

    fn select(
        &self,
        expected: Version,
        at: eoc_target,
        apply: impl FnOnce(&eoc::Session<'static>, &mut View, EditTarget) -> Result<(), ModelError>,
    ) -> Result<(), Failure> {
        let mut view = self.lock()?;
        self.document.read(|session| {
            let snapshot = session
                .document(self.document.id)?
                .checked_snapshot(expected)?;
            let target = target(snapshot.model(), at)?;
            Ok(apply(session, &mut view, target)?)
        })
    }

    pub(crate) fn edit(
        &self,
        expected: eoc_revision,
        apply: impl FnOnce(
            &eoc::Session<'static>,
            &mut View,
            Version,
        ) -> Result<eoc::model::Snapshot, ModelError>,
    ) -> Result<eoc_revision, Failure> {
        let mut view = self.lock()?;
        let expected = self.document.version(expected);
        let (version, ()) = self.document.write(expected, |session| {
            Ok((apply(session, &mut view, expected)?.version(), ()))
        })?;
        Ok(revision(version))
    }
}

pub(crate) fn mode(value: u32) -> Result<SelectMode, Failure> {
    match value {
        EOC_SELECT_REPLACE => Ok(SelectMode::Replace),
        EOC_SELECT_EXTEND => Ok(SelectMode::Extend),
        EOC_SELECT_ADD => Ok(SelectMode::Add),
        _ => Err(Failure::argument("view.mode")),
    }
}

pub(crate) fn direction(value: u32) -> Result<DeleteDirection, Failure> {
    match value {
        EOC_DELETE_BACKWARD => Ok(DeleteDirection::Backward),
        EOC_DELETE_FORWARD => Ok(DeleteDirection::Forward),
        _ => Err(Failure::argument("view.direction")),
    }
}

pub(crate) fn describe_target(target: EditTarget) -> eoc_target {
    let (row, column, kind) = match target {
        EditTarget::Object(_) => (0, 0, EOC_TARGET_OBJECT),
        EditTarget::Cell(cell) => (cell.row, cell.column, EOC_TARGET_CELL),
    };
    eoc_target {
        object: target.object().value(),
        row,
        column,
        kind,
        reserved: 0,
    }
}

/// One of the ranges. `total` receives how many there are, also when `index` is past the end.
pub(crate) fn describe_range(
    ranges: &[TextRange],
    index: u64,
    total: Place<u64>,
) -> Result<eoc_selection, Failure> {
    let count = ranges.len() as u64;
    total.write(count);
    let range = usize::try_from(index).ok().and_then(|at| ranges.get(at));
    let range = range.ok_or_else(|| Failure::argument("view.index").versions(count, index))?;
    Ok(eoc_selection {
        size: 0,
        version: 0,
        target: describe_target(range.target),
        anchor: range.anchor.utf8 as u64,
        focus: range.focus.utf8 as u64,
    })
}

pub(crate) fn viewport(options: &eoc_viewport) -> Result<Viewport, Failure> {
    if options.right_to_left > 1 {
        return Err(Failure::argument("view.right_to_left"));
    }
    let point = |x, y| Point { x, y };
    Ok(Viewport::new(
        options.width,
        options.height,
        options.zoom,
        options.system_scale,
    )?
    .with_scroll(point(options.scroll_x, options.scroll_y))?
    .with_frozen(point(options.frozen_x, options.frozen_y))?
    .with_rtl(options.right_to_left == 1)
    .with_rotation(options.angle))
}

fn overlay(draw: &eoc_draw) -> Option<Overlay> {
    match draw.role {
        EOC_OVERLAY_CARET => Some(Overlay::Caret(draw.role_index as usize)),
        EOC_OVERLAY_SELECTION if draw.role_index == 0 => Some(Overlay::Selection),
        EOC_OVERLAY_COMMENT if draw.role_index == 0 => Some(Overlay::Comment),
        EOC_OVERLAY_DRAG_HANDLE => u8::try_from(draw.role_index).ok().map(Overlay::DragHandle),
        _ => None,
    }
}

fn draw(model: &eoc::model::Model, draw: &eoc_draw) -> Result<Draw, Failure> {
    let id = model.object_id(draw.object)?;
    let kind = || Failure::argument("view.draw");
    let plain = (draw.role, draw.role_index) == (0, 0)
        && [draw.left, draw.top, draw.right, draw.bottom]
            .iter()
            .all(|n| n.to_bits() == 0);
    match draw.kind {
        EOC_DRAW_OBJECT if plain && draw.page_index == 0 => Ok(Draw::Drawing {
            id,
            angle: draw.angle,
            rgba: draw.rgba,
        }),
        EOC_DRAW_PICTURE_PAGE if plain => Ok(Draw::PicturePage {
            id,
            page_index: draw.page_index,
            angle: draw.angle,
            opacity: draw.rgba[3],
        }),
        EOC_DRAW_OVERLAY if (draw.angle, draw.page_index) == (0, 0) => Ok(Draw::Overlay {
            id,
            role: overlay(draw).ok_or_else(kind)?,
            bounds: Rect {
                left: draw.left,
                top: draw.top,
                right: draw.right,
                bottom: draw.bottom,
            },
            rgba: draw.rgba,
        }),
        _ => Err(kind()),
    }
}

fn describe_hit(found: Option<Target>) -> eoc_hit {
    let (object, kind, role, role_index) = match found {
        None => (0, EOC_HIT_NONE, 0, 0),
        Some(Target::Drawing(id)) => (id.value(), EOC_HIT_OBJECT, 0, 0),
        Some(Target::Overlay(id, role)) => {
            let (role, index) = match role {
                Overlay::Caret(index) => (EOC_OVERLAY_CARET, index as u32),
                Overlay::Selection => (EOC_OVERLAY_SELECTION, 0),
                Overlay::Comment => (EOC_OVERLAY_COMMENT, 0),
                Overlay::DragHandle(index) => (EOC_OVERLAY_DRAG_HANDLE, index.into()),
            };
            (id.value(), EOC_HIT_OVERLAY, role, index)
        }
    };
    eoc_hit {
        size: 0,
        version: 0,
        object,
        kind,
        role,
        role_index,
        reserved: 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_attach(
    document: eoc_document,
    content_width: u64,
    content_height: u64,
    view: *mut eoc_view,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(view)? };
        let size = |emu| NonZeroU64::new(emu).ok_or_else(|| Failure::argument("view.content"));
        let layout = Layout {
            content_width_emu: size(content_width)?,
            content_height_emu: size(content_height)?,
        };
        let cell = registry::get::<DocumentCell>(document)?;
        let view = cell.read(|session| Ok(session.attach_view(cell.id, layout)?))?;
        let engine = cell.engine().handle();
        let shared = Arc::new(ViewCell {
            document: cell,
            view: Mutex::new(view),
        });
        output.write(registry::insert(engine, document, shared)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_select(
    view: eoc_view,
    expected: *const eoc_revision,
    target: *const eoc_target,
    mode: u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable values.
        let (expected, at) = unsafe { (value(expected)?, value(target)?) };
        let mode = self::mode(mode)?;
        let cell = registry::get::<ViewCell>(view)?;
        let expected = cell.document.version(expected);
        cell.select(expected, at, |session, view, target| {
            session.select_target(view, expected, target, mode)
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_select_text(
    view: eoc_view,
    expected: *const eoc_revision,
    target: *const eoc_target,
    offset: u64,
    mode: u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable values.
        let (expected, at) = unsafe { (value(expected)?, value(target)?) };
        let mode = self::mode(mode)?;
        let offset = usize::try_from(offset).map_err(|_| Failure::argument("view.offset"))?;
        let cell = registry::get::<ViewCell>(view)?;
        let expected = cell.document.version(expected);
        cell.select(expected, at, |session, view, target| {
            session.select_text(view, expected, target, Position::Utf8(offset), mode)
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_selection(
    view: eoc_view,
    index: u64,
    selection: *mut eoc_selection,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct and a writable count.
        let (output, total) = unsafe { (Output::new(selection)?, Place::new(count)?) };
        let cell = registry::get::<ViewCell>(view)?;
        let ranges = {
            let view = cell.lock()?;
            cell.document
                .read(|session| Ok(session.text_ranges(&view)?))?
        };
        output.write(describe_range(&ranges, index, total)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_type_text(
    view: eoc_view,
    expected: *const eoc_revision,
    text: *const c_char,
    length: u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable inputs and a writable revision.
        let (expected, text, output) = unsafe {
            (
                value(expected)?,
                self::text(text, length)?,
                Place::new(result)?,
            )
        };
        let cell = registry::get::<ViewCell>(view)?;
        output.write(cell.edit(expected, |session, view, expected| {
            session.type_text(view, expected, text)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_delete_text(
    view: eoc_view,
    expected: *const eoc_revision,
    direction: u32,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable and a writable revision.
        let (expected, output) = unsafe { (value(expected)?, Place::new(result)?) };
        let direction = self::direction(direction)?;
        let cell = registry::get::<ViewCell>(view)?;
        output.write(cell.edit(expected, |session, view, expected| {
            session.delete_text(view, expected, direction)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_view_release(view: eoc_view) -> eoc_status {
    guard(|| registry::remove::<ViewCell>(view).map(drop))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_frame(
    view: eoc_view,
    viewport: *const eoc_viewport,
    draws: *const eoc_draw,
    count: u64,
    frame: *mut eoc_frame,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable viewport, `count` readable draws and a writable handle.
        let (options, items, output) =
            unsafe { (input(viewport)?, inputs(draws, count)?, Place::new(frame)?) };
        let viewport = self::viewport(&options)?;
        let cell = registry::get::<ViewCell>(view)?;
        let document = &cell.document;
        let list = {
            let mut view = cell.lock()?;
            document.read(|session| {
                let snapshot = session.document(document.id)?.snapshot()?;
                let draws = items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| draw(snapshot.model(), item).map_err(|e| e.edit(index)))
                    .collect::<Result<Vec<_>, _>>()?;
                document.with_fonts(session, |fonts| {
                    document
                        .engine()
                        .enter(|| Ok(session.frame_with_fonts(&mut view, viewport, &draws, fonts)?))
                })
            })?
        };
        let engine = document.engine();
        let shared = Arc::new(FrameCell {
            engine: Arc::clone(engine),
            list,
        });
        output.write(registry::insert(engine.handle(), 0, shared)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_hit(
    view: eoc_view,
    frame: eoc_frame,
    x: f64,
    y: f64,
    hit: *mut eoc_hit,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(hit)? };
        let cell = registry::get::<ViewCell>(view)?;
        let frame = registry::get::<FrameCell>(frame)?;
        let view = cell.lock()?;
        let found = cell
            .document
            .read(|session| Ok(session.hit_test(&view, &frame.list, DevicePoint { x, y })?))?;
        output.write(describe_hit(found));
        Ok(())
    })
}

fn describe_tile(tile: &CpuTile) -> eoc_tile {
    let area = tile.area();
    eoc_tile {
        size: 0,
        version: 0,
        area: eoc_rect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        },
        stride: tile.stride() as u64,
        generation: tile.key().generation(),
        pixel_format: EOC_PIXEL_RGBA8_SRGB,
        premultiplied: CpuTile::PREMULTIPLIED.into(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_frame_paint(
    frame: eoc_frame,
    area: *const eoc_rect,
    pixels: *mut eoc_buffer,
    tile: *mut eoc_tile,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable area, a writable handle and a writable sized struct.
        let (area, buffer, output) =
            unsafe { (value(area)?, Place::new(pixels)?, Output::new(tile)?) };
        let frame = registry::get::<FrameCell>(frame)?;
        let area = DeviceRect {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        };
        let limit = usize::try_from(frame.engine.limits.tile_bytes).unwrap_or(usize::MAX);
        let painted = frame.engine.enter(|| Ok(frame.list.paint(area, limit)?))?;
        let info = describe_tile(&painted);
        buffer.write(registry::insert_buffer(Buffer::Tile(Box::new(painted)))?);
        output.write(info);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_frame_release(frame: eoc_frame) -> eoc_status {
    guard(|| registry::remove::<FrameCell>(frame).map(drop))
}
