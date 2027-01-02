//! Searching and replacing on a task thread, for documents of this process and of a worker.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eoc::model::{EditTarget, ModelError};
use eoc::{
    Direction, FindError, FindScope, Position, Search, SearchError, SearchOptions, TextRange,
};

use crate::abi::*;
use crate::document::{DocumentCell, position, revision, target};
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, input, text};
use crate::registry;
use crate::task::{Outcome, Task};
use crate::view::describe_range;

const FLAGS: u32 =
    EOC_FIND_REGEX | EOC_FIND_CASE_SENSITIVE | EOC_FIND_WHOLE_WORD | EOC_FIND_BACKWARD;

pub(crate) struct Matches(pub(crate) Vec<TextRange>);

impl From<FindError> for Failure {
    fn from(error: FindError) -> Self {
        match error {
            FindError::Model(error) => error.into(),
            FindError::Search(SearchError::Cancelled) => Self::new(EOC_CANCELLED, "task.cancelled"),
            FindError::Search(SearchError::InvalidPattern) => Self::argument("find.pattern"),
            FindError::Search(SearchError::InvalidRange) => Self::argument("find.range"),
        }
    }
}

/// A search that owns its texts, so that it can run after the call returned.
pub(crate) struct Request {
    pub(crate) pattern: String,
    pub(crate) options: SearchOptions,
    search: Search,
    pub(crate) expected: eoc_revision,
    scope: u32,
    target: eoc_target,
    bytes: Range<usize>,
    pub(crate) replacement: String,
}

impl Request {
    /// # Safety
    /// The texts of `options` must satisfy the contract of `eoc_find_options`.
    pub(crate) unsafe fn new(options: &eoc_find_options) -> Result<Self, Failure> {
        // SAFETY: The caller guarantees both texts.
        let (pattern, replacement) = unsafe {
            (
                text(options.pattern.data, options.pattern.length)?,
                text(options.replacement.data, options.replacement.length)?,
            )
        };
        if options.flags & !FLAGS != 0 || options.scope > EOC_FIND_RANGE {
            return Err(Failure::argument("find.options"));
        }
        let has = |flag| options.flags & flag != 0;
        let how = SearchOptions {
            regex: has(EOC_FIND_REGEX),
            case_sensitive: has(EOC_FIND_CASE_SENSITIVE),
            whole_word: has(EOC_FIND_WHOLE_WORD),
            direction: if has(EOC_FIND_BACKWARD) {
                Direction::Backward
            } else {
                Direction::Forward
            },
        };
        Ok(Self {
            search: Search::new(pattern, how).map_err(FindError::from)?,
            pattern: pattern.into(),
            options: how,
            expected: options.expected,
            scope: options.scope,
            target: options.target,
            bytes: position(options.start)?..position(options.end)?,
            replacement: replacement.into(),
        })
    }

    pub(crate) fn scope(
        &self,
        find: impl FnOnce(eoc_target) -> Result<EditTarget, ModelError>,
    ) -> Result<FindScope, Failure> {
        Ok(match self.scope {
            EOC_FIND_DOCUMENT => FindScope::Document,
            EOC_FIND_TARGET => FindScope::Target(find(self.target)?),
            _ => FindScope::Range {
                target: find(self.target)?,
                positions: Position::Utf8(self.bytes.start)..Position::Utf8(self.bytes.end),
            },
        })
    }
}

/// # Safety
/// `options` and `task` must satisfy the contract of the exported searches.
unsafe fn start(
    document: eoc_document,
    options: *const eoc_find_options,
    task: *mut eoc_task,
    kind: u32,
    run: fn(&DocumentCell, &Request, &Arc<Task>) -> Result<Outcome, Failure>,
) -> eoc_status {
    guard(|| {
        // SAFETY: The caller guarantees readable options and a writable handle.
        let (request, output) = unsafe { (Request::new(&input(options)?)?, Place::new(task)?) };
        let cell = registry::get::<DocumentCell>(document)?;
        let owner = Arc::clone(&cell);
        let job = move |task: &Arc<Task>| run(&owner, &request, task);
        let (started, task) = Task::start(cell.engine(), Some(&cell), kind, Box::new(job))?;
        cell.track(&task)?;
        output.write(started);
        Ok(())
    })
}

fn find(cell: &DocumentCell, request: &Request, task: &Arc<Task>) -> Result<Outcome, Failure> {
    let expected = cell.version(request.expected);
    let stop = || task.cancelled().load(Ordering::Acquire);
    let found = cell.read(|session| {
        let snapshot = session.document(cell.id)?.checked_snapshot(expected)?;
        let scope = request.scope(|at| target(snapshot.model(), at))?;
        Ok(session.find_text(expected, &request.search, scope, stop)?)
    })?;
    Ok(Outcome::Matches(Arc::new(Matches(found))))
}

fn replace(cell: &DocumentCell, request: &Request, task: &Arc<Task>) -> Result<Outcome, Failure> {
    let expected = cell.version(request.expected);
    let stop = || task.cancelled().load(Ordering::Acquire);
    let (version, count) = cell.write(expected, |session| {
        let snapshot = session.document(cell.id)?.checked_snapshot(expected)?;
        let scope = request.scope(|at| target(snapshot.model(), at))?;
        let text = &request.replacement;
        let (next, count) = session.replace_all(expected, &request.search, scope, text, stop)?;
        Ok((next.version(), count))
    })?;
    Ok(Outcome::Replaced(revision(version), count as u64))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_find_async(
    document: eoc_document,
    options: *const eoc_find_options,
    task: *mut eoc_task,
) -> eoc_status {
    // SAFETY: eoc.h requires readable options and a writable handle.
    unsafe { start(document, options, task, EOC_TASK_FIND, find) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_document_replace_async(
    document: eoc_document,
    options: *const eoc_find_options,
    task: *mut eoc_task,
) -> eoc_status {
    // SAFETY: eoc.h requires readable options and a writable handle.
    unsafe { start(document, options, task, EOC_TASK_REPLACE, replace) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_matches_get(
    matches: eoc_matches,
    index: u64,
    selection: *mut eoc_selection,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct and a writable number.
        let (output, total) = unsafe { (Output::new(selection)?, Place::new(count)?) };
        let matches = registry::get::<Matches>(matches)?;
        output.write(describe_range(&matches.0, index, total)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_matches_release(matches: eoc_matches) -> eoc_status {
    guard(|| registry::remove::<Matches>(matches).map(drop))
}
