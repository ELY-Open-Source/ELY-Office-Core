use eoc::model::{
    CalculatedValue, CalculationState, CellAddress, CellValue, EditTarget, Object, Snapshot,
};

use crate::abi::*;
use crate::document::{revision, table_size, target};
use crate::failure::{Failure, guard};
use crate::raw::{Output, Place, value};
use crate::registry;

pub(crate) struct SnapshotCell(pub(crate) Snapshot);

fn lend(text: &str) -> eoc_text {
    eoc_text {
        data: text.as_ptr().cast(),
        length: text.len() as u64,
    }
}

fn state(snapshot: &Snapshot, cell: CellAddress) -> u32 {
    match snapshot.calculation_state(cell) {
        CalculationState::Calculated => EOC_CELL_CALCULATED,
        CalculationState::FileCache => EOC_CELL_FILE_CACHE,
        CalculationState::Stale => EOC_CELL_STALE,
        CalculationState::Computing => EOC_CELL_COMPUTING,
        CalculationState::Uncomputed => EOC_CELL_UNCOMPUTED,
        CalculationState::Failed => EOC_CELL_FAILED,
    }
}

/// Kind, number and text of a value whose text lives in the snapshot.
fn result(value: &CalculatedValue) -> (u32, f64, &str) {
    match value {
        CalculatedValue::Blank => (EOC_VALUE_BLANK, 0.0, ""),
        CalculatedValue::Number(number) => (EOC_VALUE_NUMBER, *number, ""),
        CalculatedValue::Boolean(value) => (EOC_VALUE_BOOLEAN, f64::from(*value), ""),
        CalculatedValue::Text(text) => (EOC_VALUE_TEXT, 0.0, text),
        CalculatedValue::Error(text) => (EOC_VALUE_ERROR, 0.0, text),
    }
}

fn read_cell(snapshot: &Snapshot, cell: CellAddress) -> Result<eoc_cell_result, Failure> {
    let model = snapshot.model();
    let source = EditTarget::Cell(cell).text(model)?;
    let Object::Table(table) = model.object(cell.table)? else {
        return Err(eoc::model::ModelError::InvalidCell(cell).into());
    };
    let calculated = snapshot.result(cell).or_else(|| model.formula_cache(cell));
    let (state, (value_kind, number, text)) =
        if calculated.is_some() || table.formula_kind(cell.row, cell.column).is_some() {
            (
                state(snapshot, cell),
                calculated.map_or((EOC_VALUE_BLANK, 0.0, ""), result),
            )
        } else {
            let value = match table.value(cell.row, cell.column) {
                CellValue::Blank => (EOC_VALUE_BLANK, 0.0, ""),
                CellValue::Number(number) => (EOC_VALUE_NUMBER, number, ""),
                CellValue::Boolean(value) => (EOC_VALUE_BOOLEAN, f64::from(value), ""),
                CellValue::Text(_) => (EOC_VALUE_TEXT, 0.0, source),
                CellValue::Error(_) => (EOC_VALUE_ERROR, 0.0, source),
                CellValue::Formula(_) => return Err(Failure::internal("snapshot.formula")),
            };
            (EOC_CELL_INPUT, value)
        };
    Ok(eoc_cell_result {
        size: 0,
        version: 0,
        state,
        value_kind,
        number,
        text: lend(text),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_snapshot_info_get(
    snapshot: eoc_snapshot,
    info: *mut eoc_snapshot_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        output.write(eoc_snapshot_info {
            size: 0,
            version: 0,
            revision: revision(snapshot.0.version()),
            object_count: snapshot.0.model().order().len() as u64,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_snapshot_object(
    snapshot: eoc_snapshot,
    index: u64,
    info: *mut eoc_object_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        let model = snapshot.0.model();
        let order = model.order();
        let &id = usize::try_from(index)
            .ok()
            .and_then(|index| order.get(index))
            .ok_or_else(|| {
                Failure::argument("snapshot.index").versions(order.len() as u64, index)
            })?;
        let (kind, (rows, columns)) = match model.object(id)? {
            Object::Paragraph(_) => (EOC_OBJECT_PARAGRAPH, (0, 0)),
            Object::Table(_) => (EOC_OBJECT_TABLE, table_size(model, id)?),
            Object::Chart(_) => (EOC_OBJECT_CHART, (0, 0)),
            Object::Equation(_) => (EOC_OBJECT_EQUATION, (0, 0)),
            Object::Drawing(_) => (EOC_OBJECT_DRAWING, (0, 0)),
        };
        output.write(eoc_object_info {
            size: 0,
            version: 0,
            object: id.value(),
            kind,
            reserved: 0,
            rows,
            columns,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_snapshot_text(
    snapshot: eoc_snapshot,
    target: *const eoc_target,
    text: *mut eoc_text,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable target and a writable value.
        let (at, output) = unsafe { (value(target)?, Place::new(text)?) };
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        let model = snapshot.0.model();
        // The registry keeps the immutable snapshot, and with it this text, until the handle is released.
        let target = self::target(model, at)?;
        let text = target.text(model)?;
        // The text of a formula cell is the value its file stored.
        let source = match (target, model.object(target.object())?) {
            (EditTarget::Cell(cell), Object::Table(table)) if !model.conceals_formula(cell) => {
                table.formula(cell.row, cell.column)
            }
            _ => None,
        };
        output.write(lend(source.unwrap_or(text)));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_snapshot_cell(
    snapshot: eoc_snapshot,
    target: *const eoc_target,
    result: *mut eoc_cell_result,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable target and a writable sized struct.
        let (at, output) = unsafe { (value(target)?, Output::new(result)?) };
        let snapshot = registry::get::<SnapshotCell>(snapshot)?;
        let EditTarget::Cell(cell) = self::target(snapshot.0.model(), at)? else {
            return Err(Failure::argument("snapshot.cell"));
        };
        output.write(read_cell(&snapshot.0, cell)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_snapshot_release(snapshot: eoc_snapshot) -> eoc_status {
    guard(|| registry::remove::<SnapshotCell>(snapshot).map(drop))
}
