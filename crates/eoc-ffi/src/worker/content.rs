//! What a document in a worker holds: edits, text, cells, fonts, results and its bytes.

use std::sync::Arc;

use eoc::desk::{
    Answer, Basis, Command, ObjectInfo, ObjectKind, Operation, Query, Revision, Scope, Update,
};
use eoc::model::{CellAddress, CellRange, CellValue, EditTarget, ModelError, ObjectId, halves};
use eoc::{DocumentApp, RegionCell};

use super::{Host, WorkerCell, basis, credential, numbers};
use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::{
    cell_value, chart_word, file_format, name_buffer, none, place, position, unused_fields_are_zero,
};
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, bytes, check_array, fill, input, inputs, text, value};
use crate::registry;
use crate::snapshot::{result, state};
use crate::task::Outcome;

/// State, kind, number and text of a cell.
type CellContent = (u32, u32, f64, String);

fn unexpected() -> Failure {
    Failure::internal("worker.answer")
}

fn target(at: eoc_target) -> Result<EditTarget, ModelError> {
    place(ObjectId::from_value(at.object), at)
}

fn operation(edit: &eoc_edit, text: &str) -> Result<Operation, ModelError> {
    if !unused_fields_are_zero(edit) {
        return Err(ModelError::InvalidLocation);
    }
    let text = text.to_owned();
    if edit.kind == EOC_EDIT_INSERT_PARAGRAPH && none(&edit.target) {
        return Ok(Operation::InsertParagraph { before: None, text });
    }
    Ok(match (edit.kind, target(edit.target)?) {
        (EOC_EDIT_INSERT_PARAGRAPH, EditTarget::Object(id)) => Operation::InsertParagraph {
            before: Some(id),
            text,
        },
        (EOC_EDIT_REPLACE_TEXT, target) => Operation::ReplaceText {
            target,
            bytes: position(edit.start)?..position(edit.end)?,
            text,
        },
        (EOC_EDIT_SET_CELL, EditTarget::Cell(cell)) => Operation::SetCell {
            cell,
            value: cell_value(edit, &text)?,
        },
        (EOC_EDIT_MOVE_OBJECT, EditTarget::Object(object)) => Operation::MoveObject {
            object,
            to: position(edit.start)?,
        },
        (EOC_EDIT_REMOVE_OBJECT, EditTarget::Object(id)) => Operation::RemoveObject(id),
        _ => return Err(ModelError::InvalidLocation),
    })
}

fn describe_object(found: &ObjectInfo) -> eoc_object_info {
    let (kind, rows, columns) = match found.kind {
        ObjectKind::Paragraph { .. } => (EOC_OBJECT_PARAGRAPH, 0, 0),
        ObjectKind::Table { rows, columns, .. } => (EOC_OBJECT_TABLE, rows, columns),
        ObjectKind::Chart => (EOC_OBJECT_CHART, 0, 0),
        ObjectKind::Equation => (EOC_OBJECT_EQUATION, 0, 0),
        ObjectKind::Drawing { .. } => (EOC_OBJECT_DRAWING, 0, 0),
    };
    eoc_object_info {
        size: 0,
        version: 0,
        object: found.id.value(),
        kind,
        reserved: 0,
        rows,
        columns,
    }
}

impl Host<'_> {
    /// Applies the operations as one step. `changed` has the object of each, or `None` for a new one.
    fn change(
        &mut self,
        document: u64,
        basis: Basis,
        operations: Vec<Operation>,
        changed: Option<Vec<Option<u64>>>,
    ) -> Result<(Vec<u64>, Revision), Failure> {
        let command = Command::Transaction(operations);
        let Update {
            version, changes, ..
        } = self.run(document, (basis, None), command)?;
        let Some(changed) = changed else {
            return Ok((Vec::new(), version));
        };
        let changes = match changes {
            Some(changes) => changes,
            None => match self.ask(document, version.into(), Query::Changes) {
                Ok(Answer::Changes(changes)) => changes,
                // The edit is done, and only the numbers of its new objects are missing.
                _ => return Err(Failure::unknown("worker.changes")),
            },
        };
        // Numbers grow, so the new objects are in the order of their edits.
        let mut inserted = changes.inserted.iter().map(|id| id.value());
        let objects = changed
            .into_iter()
            .map(|known| known.or_else(|| inserted.next()));
        let objects = objects.collect::<Option<_>>();
        let objects = objects.ok_or_else(|| Failure::unknown("worker.changes"))?;
        Ok((objects, version))
    }

    fn cell_text(
        &mut self,
        document: u64,
        basis: Basis,
        at: EditTarget,
    ) -> Result<String, Failure> {
        match self.ask(document, basis, Query::Text(at))? {
            Answer::Text(text) => Ok(text),
            _ => Err(unexpected()),
        }
    }

    fn text(&mut self, document: u64, basis: Basis, at: EditTarget) -> Result<String, Failure> {
        let text = self.cell_text(document, basis, at)?;
        let EditTarget::Cell(cell) = at else {
            return Ok(text);
        };
        // The text of a formula cell is the value its file stored.
        Ok(
            match self.known(document, basis, cell)?.map(|found| found.value) {
                Some(CellValue::Formula(source)) if !source.is_empty() => {
                    halves::visible(&source).into_owned()
                }
                _ => text,
            },
        )
    }

    /// What the document knows about a cell. `None` when it is blank.
    fn known(
        &mut self,
        document: u64,
        basis: Basis,
        cell: CellAddress,
    ) -> Result<Option<RegionCell>, Failure> {
        let range = CellRange {
            table: cell.table,
            first_row: cell.row,
            first_column: cell.column,
            row_count: 1,
            column_count: 1,
        };
        match self.ask(document, basis, Query::Region(range))? {
            Answer::Region(region) => Ok(region.cells.into_iter().next()),
            _ => Err(unexpected()),
        }
    }

    fn cell(
        &mut self,
        document: u64,
        basis: Basis,
        cell: CellAddress,
    ) -> Result<CellContent, Failure> {
        // Also refuses a cell that holds paragraphs instead of a value.
        let source = self.cell_text(document, basis, EditTarget::Cell(cell))?;
        let Some(found) = self.known(document, basis, cell)? else {
            return Ok((EOC_CELL_INPUT, EOC_VALUE_BLANK, 0.0, String::new()));
        };
        if found.result.is_some() || matches!(found.value, CellValue::Formula(_)) {
            let shown = found.result.as_ref();
            let (kind, number, text) = shown.map_or((EOC_VALUE_BLANK, 0.0, ""), result);
            let text = halves::visible(text).into_owned();
            return Ok((state(found.state), kind, number, text));
        }
        let (kind, number, text) = match found.value {
            CellValue::Blank => (EOC_VALUE_BLANK, 0.0, String::new()),
            CellValue::Number(number) => (EOC_VALUE_NUMBER, number, String::new()),
            CellValue::Boolean(value) => (EOC_VALUE_BOOLEAN, f64::from(value), String::new()),
            CellValue::Text(_) => (EOC_VALUE_TEXT, 0.0, source),
            CellValue::Error(_) => (EOC_VALUE_ERROR, 0.0, source),
            CellValue::Formula(_) => return Err(unexpected()),
        };
        Ok((EOC_CELL_INPUT, kind, number, text))
    }

    fn set_word(&mut self, document: u64, word: u32, text: String) -> Result<(), Failure> {
        self.key(document)?;
        let mut words = self.words.get(&document).cloned().unwrap_or_default();
        *match word {
            EOC_CHART_WORD_TITLE => &mut words.chart_title,
            EOC_CHART_WORD_AXIS_TITLE => &mut words.axis_title,
            EOC_CHART_WORD_INCREASE => &mut words.increase,
            EOC_CHART_WORD_DECREASE => &mut words.decrease,
            EOC_CHART_WORD_TOTAL => &mut words.total,
            _ => return Err(Failure::argument("document.chart_word")),
        } = text;
        let basis = self.current(document)?;
        self.run(document, (basis, None), Command::SetWords(words.clone()))?;
        self.words.insert(document, words);
        Ok(())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_create(
    worker: eoc_worker,
    format: u32,
    variant: u32,
    document: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable number.
        let output = unsafe { Place::new(document)? };
        let format =
            file_format(format, variant).ok_or_else(|| Failure::argument("document.format"))?;
        output.write(registry::get::<WorkerCell>(worker)?.call(move |host| {
            if format.app() != host.app {
                return Err(Failure::argument("worker.app"));
            }
            host.open(format)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_open_bytes(
    worker: eoc_worker,
    data: *const u8,
    length: u64,
    secret: *const u8,
    secret_length: u64,
    document: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable ranges and a writable number.
        let (data, secret, output) = unsafe {
            (
                bytes(data, length)?,
                bytes(secret, secret_length)?,
                Place::new(document)?,
            )
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        cell.engine.limits.check_input(length)?;
        let (data, secret) = (data.to_vec(), credential(secret));
        output.write(cell.call(move |host| host.open_data(&data, secret))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_edit(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    edits: *const eoc_edit,
    count: u64,
    objects: *mut u64,
    result: *mut eoc_revision,
) -> eoc_status {
    guard(|| {
        check_array(objects)?;
        // SAFETY: eoc.h requires readable values, `count` readable edits and a writable revision.
        let (expected, edits, output) =
            unsafe { (value(expected)?, inputs(edits, count)?, Place::new(result)?) };
        if edits.is_empty() {
            return Err(Failure::argument("document.edits"));
        }
        let mut operations = Vec::new();
        operations
            .try_reserve_exact(edits.len())
            .map_err(Failure::memory)?;
        for (index, edit) in edits.iter().enumerate() {
            // SAFETY: eoc.h requires the text of every edit to stay readable until this call returns.
            let text = unsafe { text(edit.text, edit.text_length) }.map_err(|e| e.edit(index))?;
            let operation = operation(edit, text);
            operations.push(operation.map_err(|e| Failure::from(e).edit(index))?);
        }
        let changed = (!objects.is_null()).then(|| {
            let known = |edit: &eoc_edit| {
                (edit.kind != EOC_EDIT_INSERT_PARAGRAPH).then_some(edit.target.object)
            };
            edits.iter().map(known).collect()
        });
        let cell = registry::get::<WorkerCell>(worker)?;
        let (changed, version) =
            cell.call(move |host| host.change(document, basis(expected), operations, changed))?;
        // SAFETY: eoc.h requires null or room for one object per edit, and null got no numbers.
        unsafe { fill(objects, &changed) };
        output.write(numbers(version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_refresh_pivot(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    report: *const eoc_target,
    result: *mut eoc_revision,
    names: *mut eoc_buffer,
    more: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable values and three writable ones.
        let (expected, report, output, holder, rest) = unsafe {
            (
                value(expected)?,
                value(report)?,
                Place::new(result)?,
                Place::new(names)?,
                Place::new(more)?,
            )
        };
        let EditTarget::Cell(at) = self::target(report)? else {
            return Err(Failure::argument("pivot.report"));
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        let update = cell.call(move |host| {
            let command = Command::RefreshPivot(at);
            host.run(document, (basis(expected), None), command)
        })?;
        let lost = &update.lost_fields;
        holder.write(name_buffer(lost.names.iter().map(String::as_str))?);
        rest.write(lost.more as u64);
        output.write(numbers(update.version));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_object(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    index: u64,
    info: *mut eoc_object_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable sized struct.
        let (expected, output) = unsafe { (value(expected)?, Output::new(info)?) };
        let first = position(index)?;
        let found = registry::get::<WorkerCell>(worker)?.call(move |host| {
            let query = Query::Objects { first, count: 1 };
            match host.ask(document, basis(expected), query)? {
                Answer::Objects(found) => Ok(found.first().map(describe_object)),
                _ => Err(unexpected()),
            }
        })?;
        output.write(found.ok_or_else(|| Failure::argument("worker.index"))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_text(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    target: *const eoc_target,
    buffer: *mut eoc_buffer,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable values and a writable handle.
        let (expected, at, output) =
            unsafe { (value(expected)?, value(target)?, Place::new(buffer)?) };
        let at = self::target(at)?;
        let cell = registry::get::<WorkerCell>(worker)?;
        let text = cell.call(move |host| host.text(document, basis(expected), at))?;
        output.write(registry::insert_buffer(Buffer::Bytes(text.into_bytes()))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_cell(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    target: *const eoc_target,
    result: *mut eoc_cell_result,
    buffer: *mut eoc_buffer,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable values, a writable sized struct and a writable handle.
        let (expected, at, output, holder) = unsafe {
            (
                value(expected)?,
                value(target)?,
                Output::new(result)?,
                Place::new(buffer)?,
            )
        };
        let EditTarget::Cell(at) = self::target(at)? else {
            return Err(Failure::argument("snapshot.cell"));
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        let (state, value_kind, number, text) =
            cell.call(move |host| host.cell(document, basis(expected), at))?;
        let text = text.into_bytes();
        // The bytes do not move with their vector, and the buffer keeps them until it is released.
        let lent = eoc_text {
            data: text.as_ptr().cast(),
            length: text.len() as u64,
        };
        holder.write(registry::insert_buffer(Buffer::Bytes(text))?);
        output.write(eoc_cell_result {
            size: 0,
            version: 0,
            state,
            value_kind,
            number,
            text: lent,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_add_font(
    worker: eoc_worker,
    document: u64,
    data: *const u8,
    length: u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable range.
        let data = unsafe { bytes(data, length)? };
        let cell = registry::get::<WorkerCell>(worker)?;
        cell.engine.limits.check_input(length)?;
        let data = data.to_vec();
        cell.call(move |host| {
            let key = host.key(document)?;
            Ok(host.instance.attach_font(key, &data)?)
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_set_chart_word(
    worker: eoc_worker,
    document: u64,
    word: u32,
    value: *const c_char,
    length: u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable range.
        let value = unsafe { text(value, length)? }.to_owned();
        chart_word(word)?;
        let cell = registry::get::<WorkerCell>(worker)?;
        cell.engine.limits.check_input(length)?;
        cell.call(move |host| host.set_word(document, word, value))
    })
}

fn recalculate(
    cell: Arc<WorkerCell>,
    document: u64,
    options: eoc_recalculate_options,
) -> Result<u64, Failure> {
    let scope = match options.command {
        EOC_RECALCULATE_CHANGED => Scope::Recalculate,
        EOC_RECALCULATE_FULL => Scope::Full,
        EOC_RECALCULATE_REBUILD => Scope::Rebuild,
        _ => return Err(Failure::argument("document.recalculate")),
    };
    if cell.app != DocumentApp::Table {
        return Err(Failure::new(EOC_UNSUPPORTED, "document.recalculate"));
    }
    // The worker calculates within its own limits.
    if options.cell_limit != 0 || options.parallelism != 0 {
        return Err(Failure::argument("worker.recalculate"));
    }
    let (now, seed) = (options.now, options.seed);
    let calculate = move |host: &mut Host<'_>, cancelled: &dyn Fn() -> bool| {
        let command = Command::Calculate { scope, now, seed };
        let at = (basis(options.expected), None);
        let update = host.run_until(document, at, command, cancelled)?;
        let report = update.calculated.ok_or_else(unexpected)?;
        Ok((update.version, report.failed as u64))
    };
    cell.background(EOC_TASK_RECALCULATE, calculate, |_, (version, failed)| {
        Outcome::Revision(numbers(version), failed)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_recalculate_async(
    worker: eoc_worker,
    document: u64,
    options: *const eoc_recalculate_options,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(task)?) };
        let cell = registry::get::<WorkerCell>(worker)?;
        output.write(recalculate(cell, document, options)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_encode(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    buffer: *mut eoc_buffer,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable handle.
        let (expected, output) = unsafe { (value(expected)?, Place::new(buffer)?) };
        let encoded = registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            Ok(host.instance.encode(key, expected.revision)?)
        })?;
        output.write(registry::insert_buffer(Buffer::Bytes(encoded))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_mark_saved(
    worker: eoc_worker,
    document: u64,
    saved: *const eoc_revision,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision.
        let saved = unsafe { value(saved)? };
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            let (revision, calculation) = (saved.revision, saved.calculation);
            host.instance.mark_saved(key, revision, calculation)?;
            Ok(())
        })
    })
}
