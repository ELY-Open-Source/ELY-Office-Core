//! Focus, actions, caret, clipboard text and composition of a view.

use eoc::desk::Availability;
use eoc::model::{ModelError, halves};
use eoc::{Action, CompositionId, DisabledReason, Movement, Session, View};

use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::revision;
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, text, value, values};
use crate::registry;
use crate::view::{ViewCell, describe_target};

pub(crate) fn action(value: u32) -> Result<Action, Failure> {
    Ok(match value {
        EOC_ACTION_UNDO => Action::Undo,
        EOC_ACTION_REDO => Action::Redo,
        EOC_ACTION_COPY => Action::Copy,
        EOC_ACTION_CUT => Action::Cut,
        EOC_ACTION_PASTE => Action::Paste,
        EOC_ACTION_DELETE_BACKWARD => Action::DeleteBackward,
        EOC_ACTION_DELETE_FORWARD => Action::DeleteForward,
        EOC_ACTION_APPLY_STYLE => Action::ApplyStyle,
        EOC_ACTION_BOLD => Action::Bold,
        EOC_ACTION_ITALIC => Action::Italic,
        _ => return Err(Failure::argument("view.action")),
    })
}

/// State and reason of an action.
pub(crate) fn describe_action(state: Availability) -> Result<(u32, u32), Failure> {
    Ok(match state {
        Availability::Available => (EOC_ACTION_AVAILABLE, EOC_REASON_NONE),
        Availability::Mixed => (EOC_ACTION_MIXED, EOC_REASON_NONE),
        Availability::ReadOnly => (EOC_ACTION_READ_ONLY, EOC_REASON_NONE),
        Availability::Failed => return Err(Failure::new(EOC_CONFLICT, "view.action_state")),
        Availability::Disabled(reason) => {
            let reason = match reason {
                DisabledReason::NothingToUndo => EOC_REASON_NOTHING_TO_UNDO,
                DisabledReason::NothingToRedo => EOC_REASON_NOTHING_TO_REDO,
                DisabledReason::NoSelection => EOC_REASON_NO_SELECTION,
                DisabledReason::EmptySelection => EOC_REASON_EMPTY_SELECTION,
                DisabledReason::AtBoundary => EOC_REASON_AT_BOUNDARY,
                DisabledReason::Composing => EOC_REASON_COMPOSING,
            };
            (EOC_ACTION_DISABLED, reason)
        }
    })
}

pub(crate) fn movement(value: u32) -> Result<Movement, Failure> {
    Ok(match value {
        EOC_MOVE_PREVIOUS => Movement::Previous,
        EOC_MOVE_NEXT => Movement::Next,
        EOC_MOVE_PREVIOUS_WORD => Movement::PreviousWord,
        EOC_MOVE_NEXT_WORD => Movement::NextWord,
        EOC_MOVE_START => Movement::Start,
        EOC_MOVE_END => Movement::End,
        _ => return Err(Failure::argument("view.movement")),
    })
}

pub(crate) fn flag(value: u32, key: &str) -> Result<bool, Failure> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Failure::argument(key)),
    }
}

/// One of the selected texts as a buffer.
pub(crate) fn pick(mut texts: Vec<String>, index: u64) -> Result<u64, Failure> {
    let count = texts.len() as u64;
    if index >= count {
        return Err(Failure::argument("view.index").versions(count, index));
    }
    let picked = texts.swap_remove(index as usize);
    let bytes = halves::visible(&picked).into_owned().into_bytes();
    registry::insert_buffer(Buffer::Bytes(bytes))
}

/// # Safety
/// The array and its texts must stay readable until the exported call returns.
pub(crate) unsafe fn texts(given: *const eoc_text, count: u64) -> Result<Vec<String>, Failure> {
    // SAFETY: The caller guarantees `count` readable values.
    let given = unsafe { values(given, count)? };
    let owned = given.iter().enumerate().map(|(index, item)| {
        // SAFETY: The caller guarantees every text.
        let text = unsafe { text(item.data, item.length) };
        text.map(String::from).map_err(|e| e.edit(index))
    });
    owned.collect()
}

impl ViewCell {
    fn change<R>(
        &self,
        work: impl FnOnce(&Session<'static>, &mut View) -> Result<R, ModelError>,
    ) -> Result<R, Failure> {
        let mut view = self.lock()?;
        self.document.read(|session| Ok(work(session, &mut view)?))
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_view_set_focus(view: eoc_view, focused: u32) -> eoc_status {
    guard(|| {
        let focused = flag(focused, "view.focused")?;
        registry::get::<ViewCell>(view)?.change(|_, view| {
            view.set_focused(focused);
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_info_get(view: eoc_view, info: *mut eoc_view_info) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let cell = registry::get::<ViewCell>(view)?;
        let state = cell.change(|session, view| session.view_state(view))?;
        output.write(eoc_view_info {
            size: 0,
            version: 0,
            revision: revision(state.version),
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
pub unsafe extern "C" fn eoc_view_action(
    view: eoc_view,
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
        let cell = registry::get::<ViewCell>(view)?;
        let expected = cell.document.version(expected);
        let found = cell.change(|session, view| {
            session
                .document(expected.document)?
                .checked_snapshot(expected)?;
            Ok(session.action_state(view, expected, action))
        })?;
        let (found, why) = describe_action(found.into())?;
        state.write(found);
        reason.write(why);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_move_caret(
    view: eoc_view,
    expected: *const eoc_revision,
    movement: u32,
    extend: u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision.
        let expected = unsafe { value(expected)? };
        let (movement, extend) = (self::movement(movement)?, flag(extend, "view.extend")?);
        let cell = registry::get::<ViewCell>(view)?;
        let expected = cell.document.version(expected);
        cell.change(|session, view| session.move_caret(view, expected, movement, extend))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_copy_text(
    view: eoc_view,
    expected: *const eoc_revision,
    index: u64,
    buffer: *mut eoc_buffer,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable handle.
        let (expected, output) = unsafe { (value(expected)?, Place::new(buffer)?) };
        let cell = registry::get::<ViewCell>(view)?;
        let expected = cell.document.version(expected);
        let texts = cell.change(|session, view| {
            session
                .document(expected.document)?
                .checked_snapshot(expected)?;
            session.selected_text(view)
        })?;
        output.write(pick(texts, index)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_paste_text(
    view: eoc_view,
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
        let texts: Vec<_> = texts.iter().map(String::as_str).collect();
        let cell = registry::get::<ViewCell>(view)?;
        output.write(cell.edit(expected, |session, view, expected| {
            session.paste_text(view, expected, &texts)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_begin_composition(
    view: eoc_view,
    expected: *const eoc_revision,
    composition: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable number.
        let (expected, output) = unsafe { (value(expected)?, Place::new(composition)?) };
        let cell = registry::get::<ViewCell>(view)?;
        let expected = cell.document.version(expected);
        let id = cell.change(|session, view| session.begin_composition(view, expected))?;
        output.write(id.value());
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_update_composition(
    view: eoc_view,
    composition: u64,
    text: *const c_char,
    length: u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable text.
        let text = unsafe { self::text(text, length)? };
        let id = CompositionId::from_value(composition);
        let cell = registry::get::<ViewCell>(view)?;
        cell.change(|session, view| session.update_composition(view, id, text))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_composition_anchor(
    view: eoc_view,
    composition: u64,
    target: *mut eoc_target,
    offset: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable target and a writable number.
        let (target, offset) = unsafe { (Place::new(target)?, Place::new(offset)?) };
        let id = CompositionId::from_value(composition);
        let cell = registry::get::<ViewCell>(view)?;
        let (at, start) = cell.change(|session, view| session.ime_anchor(view, id))?;
        target.write(describe_target(at));
        offset.write(start.utf8 as u64);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_view_commit_composition(
    view: eoc_view,
    composition: u64,
    text: *const c_char,
    length: u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable text and a writable revision.
        let (text, output) = unsafe { (self::text(text, length)?, Place::new(result)?) };
        let id = CompositionId::from_value(composition);
        let cell = registry::get::<ViewCell>(view)?;
        // The document refuses the commit unless the composition still starts from this revision.
        let base = cell.change(|session, view| {
            let state = session.view_state(view)?.composition;
            let state = state.filter(|state| state.id == id);
            state
                .map(|state| state.version)
                .ok_or(ModelError::StaleComposition)
        })?;
        output.write(cell.edit(revision(base), |session, view, _| {
            session.commit_composition(view, id, text)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_view_cancel_composition(view: eoc_view, composition: u64) -> eoc_status {
    guard(|| {
        let id = CompositionId::from_value(composition);
        registry::get::<ViewCell>(view)?
            .change(|session, view| session.cancel_composition(view, id))
    })
}
