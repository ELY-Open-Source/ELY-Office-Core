//! Copied content of documents in a worker, in the formats that other programs read.

use std::ops::Range;

use eoc::desk::{Answer, Basis, Command, CopyReport, Query};
use eoc::table::format::Locale;

use super::{Host, WorkerCell, basis, numbers};
use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::position;
use crate::failure::{Failure, guard};
use crate::input::flag;
use crate::raw::{Output, Place, bytes, input, text, value};
use crate::registry;

fn unexpected() -> Failure {
    Failure::internal("worker.answer")
}

fn describe(report: CopyReport) -> eoc_worker_clip {
    eoc_worker_clip {
        size: 0,
        version: 0,
        clip: report.clip,
        pictures: report.pictures as u64,
        left_out: report.left_out as u64,
        lost_changes: report.lost_changes,
        confidential: report.confidential.into(),
    }
}

/// Bytes, the part that holds the content, and how much the format cannot express.
type Part = (Vec<u8>, Range<usize>, usize);

impl Host<'_> {
    fn part(&mut self, document: u64, query: Query) -> Result<Part, Failure> {
        // A clip does not change, so its queries hold for every revision.
        let whole = |data: Vec<u8>, left_out| (data, 0..0, left_out);
        Ok(match self.ask(document, Basis::revision(0), query)? {
            Answer::Text(text) => whole(text.into_bytes(), 0),
            Answer::Picture(data) | Answer::ClipPackage(data) => whole(data, 0),
            Answer::ClipRtf(rtf) => whole(rtf.data, rtf.left_out),
            Answer::ClipHtml(html) => (html.text.into_bytes(), html.fragment, html.left_out),
            _ => return Err(unexpected()),
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_copy(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    cut: u32,
    clip: *mut eoc_worker_clip,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable sized struct.
        let (expected, output) = unsafe { (value(expected)?, Output::new(clip)?) };
        let command = if flag(cut, "view.cut")? {
            Command::Cut
        } else {
            Command::Copy
        };
        let copied = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            Ok(host
                .run(document, (basis(expected), Some(view)), command)?
                .copied)
        })?;
        output.write(describe(copied.ok_or_else(unexpected)?));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_finish_cut(
    worker: eoc_worker,
    document: u64,
    clip: u64,
    expected: *const eoc_revision,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable and a writable revision.
        let (expected, output) = unsafe { (value(expected)?, Place::new(result)?) };
        let finish = Command::FinishCut(clip);
        let update = registry::get::<WorkerCell>(worker)?
            .call(move |host| host.run(document, (basis(expected), None), finish))?;
        output.write(numbers(update.version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_abandon_cut(
    worker: eoc_worker,
    document: u64,
    clip: u64,
) -> eoc_status {
    guard(|| {
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            let basis = host.current(document)?;
            host.run(document, (basis, None), Command::AbandonCut(clip))?;
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_clip_get(
    worker: eoc_worker,
    document: u64,
    clip: u64,
    format: u32,
    index: u64,
    part: *mut eoc_clip_part,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(part)? };
        if index != 0 && format != EOC_CLIP_PICTURE {
            return Err(Failure::argument("clip.index"));
        }
        let query = match format {
            EOC_CLIP_TEXT => Query::ClipText(clip),
            EOC_CLIP_HTML => Query::ClipHtml(clip),
            EOC_CLIP_RTF => Query::ClipRtf(clip),
            EOC_CLIP_PACKAGE => Query::ClipPackage(clip),
            EOC_CLIP_PICTURE => Query::ClipPicture {
                clip,
                index: position(index)?,
            },
            _ => return Err(Failure::argument("clip.format")),
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        let (data, fragment, left_out) = cell.call(move |host| host.part(document, query))?;
        output.write(eoc_clip_part {
            size: 0,
            version: 0,
            data: registry::insert_buffer(Buffer::Bytes(data))?,
            start: fragment.start as u64,
            end: fragment.end as u64,
            left_out: left_out as u64,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_hold_clip(
    worker: eoc_worker,
    document: u64,
    source: *const eoc_clip_source,
    clip: *mut eoc_worker_clip,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable source and a writable sized struct.
        let (source, output) = unsafe { (input(source)?, Output::new(clip)?) };
        // SAFETY: eoc.h requires both ranges to stay readable until this call returns.
        let (data, locale) = unsafe {
            (
                bytes(source.data, source.length)?,
                text(source.locale, source.locale_length)?,
            )
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        cell.engine.limits.check_input(source.length)?;
        let plain = (source.start, source.end, source.year) == (0, 0, 0) && locale.is_empty();
        let command = match source.format {
            EOC_CLIP_PACKAGE if plain => Command::HoldClip(data.to_vec()),
            EOC_CLIP_RTF if plain => Command::HoldRtf(data.to_vec()),
            EOC_CLIP_HTML => {
                let text = std::str::from_utf8(data).map_err(|_| Failure::argument("abi.utf8"))?;
                let fragment = position(source.start)?..position(source.end)?;
                if !fragment.is_empty() && text.get(fragment.clone()).is_none()
                    || fragment.end < fragment.start
                {
                    return Err(Failure::argument("clip.fragment"));
                }
                Command::HoldHtml {
                    text: text.to_owned(),
                    fragment: (!fragment.is_empty()).then_some(fragment),
                    locale: Locale::from_tag(locale)
                        .map_err(|_| Failure::argument("clip.locale"))?,
                    year: source.year,
                }
            }
            _ => return Err(Failure::argument("clip.format")),
        };
        let held = cell.call(move |host| {
            let basis = host.current(document)?;
            Ok(host.run(document, (basis, None), command)?.copied)
        })?;
        output.write(match held {
            Some(held) => describe(held),
            // The content shows nothing, and the clip before it stays.
            None => eoc_worker_clip {
                size: 0,
                version: 0,
                clip: 0,
                pictures: 0,
                left_out: 0,
                lost_changes: 0,
                confidential: 0,
            },
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_paste_clip(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    clip: u64,
    pasted: *mut eoc_worker_pasted,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable sized struct.
        let (expected, output) = unsafe { (value(expected)?, Output::new(pasted)?) };
        let update = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            let paste = Command::PasteClip(clip);
            host.run(document, (basis(expected), Some(view)), paste)
        })?;
        output.write(eoc_worker_pasted {
            size: 0,
            version: 0,
            revision: numbers(update.version),
            left_out: update.left_out as u64,
            changed_rules: update.changed_rules as u64,
            lost_changes: update.lost_changes,
            reserved: 0,
        });
        Ok(())
    })
}
