//! Focus, actions, caret, clipboard text, composition and searches of documents in a worker.

use std::sync::Arc;

use eoc::CompositionId;
use eoc::desk::{Answer, Command, Query, SearchFor};
use eoc::model::ObjectId;

use super::{Host, WorkerCell, basis, numbers};
use crate::abi::*;
use crate::document::place;
use crate::failure::{Failure, guard};
use crate::find::{Matches, Request};
use crate::input::{action, describe_action, flag, movement, pick, texts};
use crate::raw::{Output, Place, input, text, value};
use crate::registry;
use crate::task::Outcome;
use crate::view::describe_target;

fn unexpected() -> Failure {
    Failure::internal("worker.answer")
}

/// A command of a view that gives nothing back.
fn command(
    worker: eoc_worker,
    at: (u64, u64),
    expected: Option<eoc_revision>,
    command: Command,
) -> Result<(), Failure> {
    registry::get::<WorkerCell>(worker)?.call(move |host| {
        host.steer(at, expected, command)?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_view_set_focus(
    worker: eoc_worker,
    document: u64,
    view: u64,
    focused: u32,
) -> eoc_status {
    guard(|| {
        let focused = Command::SetFocused(flag(focused, "view.focused")?);
        command(worker, (document, view), None, focused)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_info_get(
    worker: eoc_worker,
    document: u64,
    view: u64,
    info: *mut eoc_view_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let cell = registry::get::<WorkerCell>(worker)?;
        let state = cell.call(move |host| host.view(document, view))?;
        output.write(eoc_view_info {
            size: 0,
            version: 0,
            revision: numbers(state.version),
            targets: state.targets.len() as u64,
            ranges: state.ranges.len() as u64,
            composition: state.composition.map_or(0, |found| found.id.value()),
            focused: state.focused.into(),
            can_go_back: state.can_go_back.into(),
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_action(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    action: u32,
    state: *mut u32,
    reason: *mut u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and two writable numbers.
        let (expected, state, reason) =
            unsafe { (value(expected)?, Place::new(state)?, Place::new(reason)?) };
        let action = self::action(action)?;
        let found = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            match host.ask(document, basis(expected), Query::Actions(view))? {
                Answer::Actions(found) => Ok(found),
                _ => Err(unexpected()),
            }
        })?;
        let found = found.into_iter().find(|(known, _)| *known == action);
        let (found, why) = describe_action(found.ok_or_else(unexpected)?.1)?;
        state.write(found);
        reason.write(why);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_move_caret(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    movement: u32,
    extend: u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision.
        let expected = unsafe { value(expected)? };
        let moved = Command::MoveCaret {
            movement: self::movement(movement)?,
            extend: flag(extend, "view.extend")?,
        };
        command(worker, (document, view), Some(expected), moved)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_copy_text(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    index: u64,
    buffer: *mut eoc_buffer,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable handle.
        let (expected, output) = unsafe { (value(expected)?, Place::new(buffer)?) };
        let texts = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            match host.ask(document, basis(expected), Query::SelectedText(view))? {
                Answer::SelectedText(texts) => Ok(texts),
                _ => Err(unexpected()),
            }
        })?;
        output.write(pick(texts, index)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_paste_text(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    texts: *const eoc_text,
    count: u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable values, `count` readable texts and a writable revision.
        let (expected, texts, output) = unsafe {
            (
                value(expected)?,
                self::texts(texts, count)?,
                Place::new(result)?,
            )
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        let version = cell.call(move |host| {
            host.steer((document, view), Some(expected), Command::Paste(texts))
        })?;
        output.write(numbers(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_begin_composition(
    worker: eoc_worker,
    document: u64,
    view: u64,
    expected: *const eoc_revision,
    composition: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable number.
        let (expected, output) = unsafe { (value(expected)?, Place::new(composition)?) };
        let begun = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.steer((document, view), Some(expected), Command::BeginComposition)?;
            Ok(host.view(document, view)?.composition)
        })?;
        output.write(begun.ok_or_else(unexpected)?.id.value());
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_update_composition(
    worker: eoc_worker,
    document: u64,
    view: u64,
    composition: u64,
    text: *const c_char,
    length: u64,
    caret: u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable text.
        let preedit = unsafe { self::text(text, length)? }.to_owned();
        let update = Command::UpdateComposition {
            id: CompositionId::from_value(composition),
            preedit,
            caret: usize::try_from(caret).map_err(|_| Failure::argument("view.offset"))?,
        };
        command(worker, (document, view), None, update)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_composition_anchor(
    worker: eoc_worker,
    document: u64,
    view: u64,
    composition: u64,
    target: *mut eoc_target,
    offset: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable target and a writable number.
        let (target, offset) = unsafe { (Place::new(target)?, Place::new(offset)?) };
        let id = CompositionId::from_value(composition);
        let (at, start) = registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.seat(document, view)?;
            let basis = host.current(document)?;
            match host.ask(document, basis, Query::ImeAnchor { view, id })? {
                Answer::ImeAnchor { target, at } => Ok((target, at)),
                _ => Err(unexpected()),
            }
        })?;
        target.write(describe_target(at));
        offset.write(start.utf8 as u64);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_view_commit_composition(
    worker: eoc_worker,
    document: u64,
    view: u64,
    composition: u64,
    text: *const c_char,
    length: u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable text and a writable revision.
        let (text, output) = unsafe { (self::text(text, length)?, Place::new(result)?) };
        let commit = Command::CommitComposition {
            id: CompositionId::from_value(composition),
            text: text.to_owned(),
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        let version = cell.call(move |host| host.steer((document, view), None, commit))?;
        output.write(numbers(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_view_cancel_composition(
    worker: eoc_worker,
    document: u64,
    view: u64,
    composition: u64,
) -> eoc_status {
    guard(|| {
        let cancel = Command::CancelComposition(CompositionId::from_value(composition));
        command(worker, (document, view), None, cancel)
    })
}

fn search(request: &Request) -> Result<SearchFor, Failure> {
    Ok(SearchFor {
        pattern: request.pattern.clone(),
        options: request.options,
        scope: request.scope(|at| place(ObjectId::from_value(at.object), at))?,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_find_async(
    worker: eoc_worker,
    document: u64,
    options: *const eoc_find_options,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options with two readable texts and a writable handle.
        let (request, output) = unsafe { (Request::new(&input(options)?)?, Place::new(task)?) };
        let (search, expected) = (search(&request)?, request.expected);
        let cell = registry::get::<WorkerCell>(worker)?;
        let find = move |host: &mut Host<'_>, _: &dyn Fn() -> bool| match host.ask(
            document,
            basis(expected),
            Query::Find(search),
        )? {
            Answer::Found(found) => Ok(found),
            _ => Err(unexpected()),
        };
        output.write(cell.background(EOC_TASK_FIND, find, |_, found| {
            Outcome::Matches(Arc::new(Matches(found)))
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_replace_async(
    worker: eoc_worker,
    document: u64,
    options: *const eoc_find_options,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options with two readable texts and a writable handle.
        let (request, output) = unsafe { (Request::new(&input(options)?)?, Place::new(task)?) };
        let expected = request.expected;
        let replace = Command::ReplaceAll {
            search: search(&request)?,
            replacement: request.replacement,
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        let run = move |host: &mut Host<'_>, cancelled: &dyn Fn() -> bool| {
            host.run_until(document, (basis(expected), None), replace, cancelled)
        };
        output.write(cell.background(EOC_TASK_REPLACE, run, |_, update| {
            Outcome::Replaced(numbers(update.version), update.replaced)
        })?);
        Ok(())
    })
}
