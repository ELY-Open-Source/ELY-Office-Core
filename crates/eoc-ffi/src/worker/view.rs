//! Views of documents in a worker. The worker draws them whole, and this process keeps the last picture.

use std::num::NonZeroU64;

use ::eoc_worker::{FrameInfo, Surface};
use eoc::desk::{Answer, Command, Quad, Query, Revision, ViewReport};
use eoc::model::{EditTarget, ObjectId};
use eoc::render::DevicePoint;
use eoc::{DeleteDirection, DocumentApp, Layout, Position};

use super::{Host, WorkerCell, basis, numbers};
use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::place;
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, input, outputs, text, value};
use crate::registry;
use crate::view::{describe_range, describe_target, direction, mode, viewport};

fn unexpected() -> Failure {
    Failure::internal("worker.answer")
}

const NOTHING: eoc_target = eoc_target {
    object: 0,
    row: 0,
    column: 0,
    kind: 0,
    reserved: 0,
};

fn describe_mark(kind: u32, target: eoc_target, quad: Quad) -> eoc_worker_mark {
    let [a, b, c, d] = quad;
    eoc_worker_mark {
        size: 0,
        version: 0,
        target,
        corners: [a.x, a.y, b.x, b.y, c.x, c.y, d.x, d.y],
        kind,
        reserved: 0,
    }
}

fn target(at: eoc_target) -> Result<EditTarget, Failure> {
    Ok(place(ObjectId::from_value(at.object), at)?)
}

fn describe_picture(info: &FrameInfo) -> eoc_tile {
    eoc_tile {
        size: 0,
        version: 0,
        area: eoc_rect {
            x: 0,
            y: 0,
            width: info.width,
            height: info.height,
        },
        stride: u64::from(info.width) * 4,
        generation: info.frame,
        pixel_format: EOC_PIXEL_RGBA8_SRGB,
        premultiplied: 1,
    }
}

impl Host<'_> {
    /// Views end with the process that held them.
    pub(super) fn seat(&mut self, document: u64, view: u64) -> Result<&mut Surface, Failure> {
        let surface = self.surfaces.get_mut(&(document, view));
        surface.ok_or_else(Failure::handle)
    }

    fn attach(&mut self, document: u64, layout: Layout) -> Result<u64, Failure> {
        let basis = self.current(document)?;
        let view = self.views + 1;
        self.run(document, (basis, Some(view)), Command::AttachView(layout))?;
        self.views = view;
        self.surfaces.insert((document, view), Surface::default());
        Ok(view)
    }

    /// Runs a command of a view on exactly this revision, or on the current one.
    pub(super) fn steer(
        &mut self,
        (document, view): (u64, u64),
        expected: Option<eoc_revision>,
        command: Command,
    ) -> Result<Revision, Failure> {
        self.seat(document, view)?;
        let basis = match expected {
            Some(expected) => basis(expected),
            None => self.current(document)?,
        };
        Ok(self.run(document, (basis, Some(view)), command)?.version)
    }

    pub(super) fn view(&mut self, document: u64, view: u64) -> Result<ViewReport, Failure> {
        self.seat(document, view)?;
        let basis = self.current(document)?;
        match self.ask(document, basis, Query::View(view))? {
            Answer::View(report) => Ok(report),
            _ => Err(unexpected()),
        }
    }

    /// Shows a sheet or slide and returns how many there are. Past the end it changes nothing.
    fn turn(&mut self, document: u64, view: u64, index: u64) -> Result<(u64, bool), Failure> {
        self.seat(document, view)?;
        let basis = self.current(document)?;
        let pages: Vec<Command> = match self.app {
            DocumentApp::Show => match self.ask(document, basis, Query::Slides)? {
                Answer::Slides(slides) => slides
                    .into_iter()
                    .map(|slide| Command::ShowSlide(slide.id))
                    .collect(),
                _ => return Err(unexpected()),
            },
            DocumentApp::Table => {
                let all = Query::Objects {
                    first: 0,
                    count: usize::MAX,
                };
                match self.ask(document, basis, all)? {
                    Answer::Objects(found) => found
                        .into_iter()
                        .filter(|found| {
                            matches!(&found.kind, eoc::desk::ObjectKind::Table { sheet, .. } if sheet.is_some())
                        })
                        .map(|found| Command::ShowSheet(found.id))
                        .collect(),
                    _ => return Err(unexpected()),
                }
            }
            DocumentApp::Doc => return Err(Failure::new(EOC_UNSUPPORTED, "worker.page")),
        };
        let count = pages.len() as u64;
        let page = usize::try_from(index)
            .ok()
            .and_then(|index| pages.into_iter().nth(index));
        let Some(page) = page else {
            return Ok((count, false));
        };
        self.run(document, (basis, Some(view)), page)?;
        Ok((count, true))
    }

    fn paint(
        &mut self,
        document: u64,
        view: u64,
        revision: u64,
    ) -> Result<(eoc_tile, Vec<u8>), Failure> {
        let key = self.key(document)?;
        let surface = self.surfaces.get_mut(&(document, view));
        let surface = surface.ok_or_else(Failure::handle)?;
        self.instance.paint(key, (view, revision), surface)?;
        let info = surface.info().ok_or_else(unexpected)?;
        Ok((describe_picture(info), surface.pixels().to_vec()))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_attach(
    worker: eoc_worker,
    document: u64,
    content_width: u64,
    content_height: u64,
    view: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable number.
        let output = unsafe { Place::new(view)? };
        let size = |emu| NonZeroU64::new(emu).ok_or_else(|| Failure::argument("view.content"));
        let layout = Layout {
            content_width_emu: size(content_width)?,
            content_height_emu: size(content_height)?,
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        output.write(cell.call(move |host| host.attach(document, layout))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_set_viewport(
    worker: eoc_worker,
    document: u64,
    view: u64,
    viewport: *const eoc_viewport,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable viewport.
        let options = unsafe { input(viewport)? };
        let viewport = self::viewport(&options)?;
        let cell = registry::get::<WorkerCell>(worker)?;
        let bytes = u64::from(options.width) * u64::from(options.height) * 4;
        let limit = cell.engine.limits.tile_bytes;
        if bytes > limit {
            return Err(
                Failure::new(EOC_RESOURCE_LIMIT, "engine.max_tile_bytes").versions(limit, bytes)
            );
        }
        cell.call(move |host| {
            host.steer((document, view), None, Command::SetViewport(viewport))?;
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_show(
    worker: eoc_worker,
    document: u64,
    view: u64,
    index: u64,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable number.
        let total = unsafe { Place::new(count)? };
        let cell = registry::get::<WorkerCell>(worker)?;
        let (count, shown) = cell.call(move |host| host.turn(document, view, index))?;
        total.write(count);
        if !shown {
            return Err(Failure::argument("view.index").versions(count, index));
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_select(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    target: *const eoc_target,
    mode: u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable values.
        let (expected, at) = unsafe { (value(expected)?, value(target)?) };
        let command = Command::SelectTarget {
            target: self::target(at)?,
            mode: self::mode(mode)?,
        };
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.steer((document, view), Some(expected), command)?;
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_select_text(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    target: *const eoc_target,
    offset: u64,
    mode: u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable values.
        let (expected, at) = unsafe { (value(expected)?, value(target)?) };
        let offset = usize::try_from(offset).map_err(|_| Failure::argument("view.offset"))?;
        let command = Command::SelectText {
            target: self::target(at)?,
            at: Position::Utf8(offset),
            mode: self::mode(mode)?,
        };
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.steer((document, view), Some(expected), command)?;
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_selection(
    worker: eoc_worker,
    document: u64,
    view: u64,
    index: u64,
    selection: *mut eoc_selection,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct and a writable count.
        let (output, total) = unsafe { (Output::new(selection)?, Place::new(count)?) };
        let cell = registry::get::<WorkerCell>(worker)?;
        let ranges = cell.call(move |host| host.view(document, view))?.ranges;
        output.write(describe_range(&ranges, index, total)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_type_text(
    worker: eoc_worker,
    document: u64,
    view: u64,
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
        let command = Command::Type(text.to_owned());
        let cell = registry::get::<WorkerCell>(worker)?;
        let version =
            cell.call(move |host| host.steer((document, view), Some(expected), command))?;
        output.write(numbers(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_delete_text(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    direction: u32,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable and a writable revision.
        let (expected, output) = unsafe { (value(expected)?, Place::new(result)?) };
        let direction: DeleteDirection = self::direction(direction)?;
        let cell = registry::get::<WorkerCell>(worker)?;
        let version = cell.call(move |host| {
            host.steer((document, view), Some(expected), Command::Delete(direction))
        })?;
        output.write(numbers(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_paint(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    pixels: *mut eoc_buffer,
    tile: *mut eoc_tile,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision, a writable handle and a writable sized struct.
        let (expected, buffer, output) =
            unsafe { (value(expected)?, Place::new(pixels)?, Output::new(tile)?) };
        let cell = registry::get::<WorkerCell>(worker)?;
        let (tile, painted) =
            cell.call(move |host| host.paint(document, view, expected.revision))?;
        buffer.write(registry::insert_buffer(Buffer::Bytes(painted))?);
        output.write(tile);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_hit(
    worker: eoc_worker,
    document: u64,
    view: u64,
    x: f64,
    y: f64,
    hit: *mut eoc_worker_hit,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(hit)? };
        let point = DevicePoint { x, y };
        let found = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            let basis = host.current(document)?;
            match host.ask(document, basis, Query::Hit { view, point })? {
                Answer::Hit(found) => Ok(found),
                _ => Err(unexpected()),
            }
        })?;
        let (target, offset, kind) = match found {
            None => (NOTHING, 0, EOC_HIT_NONE),
            Some(hit) => match hit.at {
                Some(at) => (describe_target(hit.target), at.utf8 as u64, EOC_HIT_TEXT),
                None => (describe_target(hit.target), 0, EOC_HIT_OBJECT),
            },
        };
        output.write(eoc_worker_hit {
            size: 0,
            version: 0,
            target,
            offset,
            kind,
            reserved: 0,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_marks(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    marks: *mut eoc_worker_mark,
    capacity: u64,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision, room for `capacity` sized structs and a writable number.
        let (expected, places, total) = unsafe {
            (
                value(expected)?,
                outputs(marks, capacity)?,
                Place::new(count)?,
            )
        };
        let found = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            match host.ask(document, basis(expected), Query::Geometry(view))? {
                Answer::Geometry(found) => Ok(found),
                _ => Err(unexpected()),
            }
        })?;
        total.write((found.carets.len() + found.selected.len()) as u64);
        let carets = found.carets.into_iter();
        let carets = carets.map(|quad| describe_mark(EOC_OVERLAY_CARET, NOTHING, quad));
        let selected = found.selected.into_iter().map(|(target, quad)| {
            describe_mark(EOC_OVERLAY_SELECTION, describe_target(target), quad)
        });
        for (place, mark) in places.into_iter().zip(carets.chain(selected)) {
            place.write(mark);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_view_release(
    worker: eoc_worker,
    document: u64,
    view: u64,
) -> eoc_status {
    guard(|| {
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.steer((document, view), None, Command::DetachView)?;
            host.surfaces.remove(&(document, view));
            Ok(())
        })
    })
}
