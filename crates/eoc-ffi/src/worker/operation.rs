use eoc::ReviewItem;
use eoc::desk::{Answer, Command, Query};

use super::{WorkerCell, basis, numbers};
use crate::abi::*;
use crate::failure::{Failure, guard};
use crate::operation::{Numbered, changed, operations, unknown_items};
use crate::raw::{Place, value};
use crate::registry;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_apply(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    operations: *const eoc_operation,
    count: u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision, `count` operations and a writable revision.
        let (expected, operations, output) = unsafe {
            (
                value(expected)?,
                self::operations(operations, count)?,
                Place::new(result)?,
            )
        };
        let version = registry::get::<WorkerCell>(worker)?.call(move |host| {
            let command = Command::Transaction(operations);
            Ok(host
                .run(document, (basis(expected), None), command)?
                .version)
        })?;
        output.write(numbers(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_items(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    kind: u32,
    ids: *mut u64,
    capacity: u64,
    count: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision, room for `capacity` numbers and a writable number.
        let (expected, output) =
            unsafe { (value(expected)?, Numbered::new(ids, capacity, count)?) };
        let query = match kind {
            EOC_ITEMS_SLIDES => Query::Slides,
            EOC_ITEMS_COMMENTS => Query::ReviewItems,
            EOC_ITEMS_NEW_OBJECTS
            | EOC_ITEMS_CHANGED_SLIDES
            | EOC_ITEMS_CHANGED_STYLES
            | EOC_ITEMS_CHANGED_COMMENTS => Query::Changes,
            _ => return Err(unknown_items()),
        };
        let answer = registry::get::<WorkerCell>(worker)?
            .call(move |host| host.ask(document, basis(expected), query))?;
        let found = match answer {
            Answer::Slides(slides) => slides.iter().map(|slide| slide.id.value()).collect(),
            Answer::ReviewItems(items) => {
                let mut comments: Vec<_> = items
                    .iter()
                    .filter_map(|item| match item {
                        ReviewItem::Comment { id, .. } => Some(id.value()),
                        ReviewItem::Revision { .. } => None,
                    })
                    .collect();
                comments.sort_unstable();
                comments
            }
            Answer::Changes(changes) => changed(kind, &changes)?,
            _ => return Err(Failure::internal("worker.answer")),
        };
        output.write(&found);
        Ok(())
    })
}
