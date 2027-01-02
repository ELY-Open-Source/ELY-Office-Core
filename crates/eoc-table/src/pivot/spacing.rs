//! Reports of older files lack rows and columns that Excel 16.0.20625 needs. At its refresh it writes
//! the filters over the cells above such a report, and a table with its filter in the first row is lost.
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc_model::{CellAddress, CellRange, ModelError, Object, PivotTable, Snapshot, Transaction};

use super::output::{Draft, clear, place, write};
use super::{Error, Report, Result, get, summarize_until};
use crate::edit::error;
use crate::remap::move_range;
use crate::workbook::table;

/// Whether a report can have the cells that it lacks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Room {
    /// A saved XLSX file gives the cells to the report.
    Free,
    /// The first cell in the way. The report stays as it is.
    Taken(CellAddress),
    /// The report stays as it is, because its records are missing or its cells cannot move.
    Unknown,
}

/// A report that lacks cells which Excel needs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cramped {
    pub name: String,
    pub output: CellRange,
    pub room: Room,
    /// Its filters stand directly above the table. Excel destroys cells when it refreshes such a report.
    /// Others show `#SPILL!` where they have no room.
    pub close: bool,
}

impl Cramped {
    /// Whether cells are lost when Excel refreshes the report in a saved file.
    pub fn is_dangerous(&self) -> bool {
        self.close && self.room != Room::Free
    }
}

/// The reports that lack cells, in the order of the worksheets.
pub fn cramped(snapshot: &Snapshot) -> Vec<Cramped> {
    spaced(snapshot).1
}

/// The content with the missing cells, where there is room for them. None when nothing changes.
pub fn spaced(snapshot: &Snapshot) -> (Option<Snapshot>, Vec<Cramped>) {
    let model = snapshot.model();
    let sheets = model.order().iter().filter_map(|&id| table(model, id).ok());
    let reports = sheets.flat_map(|sheet| sheet.pivots());
    let anchors: Vec<_> = reports
        .filter(|report| report.layout.tight || report.layout.close)
        .map(|report| report.layout.anchor)
        .collect();
    let (mut state, mut found) = (None, Vec::new());
    for anchor in anchors {
        let now = state.as_ref().unwrap_or(snapshot);
        let Ok(report) = get(now, anchor) else {
            continue;
        };
        let mut cramped = Cramped {
            name: report.layout.name.clone(),
            output: report.output,
            room: Room::Free,
            close: report.layout.close,
        };
        // The empty row below the filters is enough to lose nothing.
        let wide = widened(now, report, false);
        let tried = if report.layout.close && report.layout.tight {
            wide.or_else(|_| widened(now, report, true))
        } else {
            wide
        };
        match tried {
            Ok(next) => state = Some(next),
            Err(Error::Conflict(at)) => cramped.room = Room::Taken(at),
            Err(code) => {
                eprintln!("stage=pivot_spacing code={code:?}");
                cramped.room = Room::Unknown;
            }
        }
        found.push(cramped);
    }
    (state, found)
}

/// `tight` keeps the headings of the older file, and only the empty row is new.
fn widened(snapshot: &Snapshot, old: &PivotTable, tight: bool) -> Result<Snapshot> {
    let stop = AtomicBool::new(false);
    let sheet = table(snapshot.model(), old.output.table)?;
    let mut layout = old.layout.clone();
    (layout.tight, layout.close) = (tight, false);
    let report = summarize_until(&layout, &old.cache, &stop)?;
    let draft = Draft {
        layout,
        cache: Arc::clone(&old.cache),
        old: Some(old.output),
    };
    // This refuses cells that are taken. Its cells lack the formats and the references of the old ones.
    let planned = place(snapshot, sheet, vec![(draft, report.clone())], &stop)?;
    let (pivots, looks) = (planned.pivots(), planned.pivot_looks());
    Ok(snapshot.preview_edit(|tx| {
        release(tx, old.output)?;
        shift(tx, old, &report)?;
        let id = old.output.table;
        let mut next = table(tx.model(), id)?.clone();
        next.set_pivots(pivots.to_vec()).map_err(error)?;
        next.set_pivot_looks(looks.to_vec()).map_err(error)?;
        let refused = |code| match code {
            Error::Model(code) => code,
            _ => ModelError::InvalidRange(old.output),
        };
        let area = report.range;
        // The older layout lists every chosen item of a filter beside it.
        for row in 0..old.layout.filter_rows() {
            for column in area.column_count..old.output.column_count {
                clear(&mut next, area.first_row + row, area.first_column + column)
                    .map_err(refused)?;
            }
        }
        for row in 0..area.row_count {
            for column in (0..area.column_count).filter(|&column| report.covers(row, column)) {
                if let Some(value) = report.cell(row, column) {
                    let (row, column) = (area.first_row + row, area.first_column + column);
                    write(&mut next, row, column, value).map_err(refused)?;
                }
            }
        }
        tx.replace(id, Object::Table(next))
    })?)
}

/// Cells of a report cannot move, so the sheet goes on without it for a moment.
fn release(tx: &mut Transaction<'_>, output: CellRange) -> std::result::Result<(), ModelError> {
    let mut sheet = table(tx.model(), output.table)?.clone();
    let others = sheet.pivots().iter().filter(|other| other.output != output);
    let others = others.cloned().collect();
    sheet.set_pivots(others).map_err(error)?;
    tx.replace(output.table, Object::Table(sheet))
}

/// Moves the table below the filters, with its formats and all references to it.
fn shift(
    tx: &mut Transaction<'_>,
    old: &PivotTable,
    report: &Report,
) -> std::result::Result<(), ModelError> {
    let filters = old.layout.filter_rows();
    let (rows, columns) = old.layout.plain_headings();
    let down = report.first_data_row.saturating_sub(filters + rows);
    let right = report.first_data_column.saturating_sub(columns);
    if (down, right) == (0, 0) {
        return Ok(());
    }
    let first = (old.output.first_row + filters, old.output.first_column);
    let body = CellRange {
        first_row: first.0,
        row_count: old.output.row_count - filters,
        column_count: old.output.column_count.min(report.body_columns - right),
        ..old.output
    };
    let to = CellAddress {
        table: body.table,
        row: first.0 + down,
        column: first.1 + right,
    };
    move_range(tx, body, to)
}
