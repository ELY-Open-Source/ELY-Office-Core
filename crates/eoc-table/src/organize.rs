mod clip;
mod filter;
mod paste;
mod region;
mod series;
mod text;

pub use clip::{Arriving, CopiedCells, PasteLimits, PastedCells, paste_cells, paste_pictures};
pub use filter::{
    FILTER_DATABASE, apply_filter, check_texts, clear_filter, filter_database,
    read_filter_visibility, reapply_filters, settle,
};
pub(crate) use filter::{
    Matcher, excluded_rows, is_database, moment, publish as publish_filters, resize_filters,
    sync_database, wildcard,
};
pub use paste::{Paste, PasteOptions, paste_special};
pub(crate) use paste::{copy_look, copy_style};
pub use region::region;
pub use series::extend;
pub use text::{
    Find, RecordEnding, SearchIn, SplitOptions, delimited_row, find, replace_all, split_columns,
};

use std::collections::BTreeSet;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, EditTarget, ModelError, Object,
    ObjectId, Snapshot, Table, TableError, Version,
};

use crate::workbook::table;

type Result<T> = std::result::Result<T, ModelError>;

fn error(err: TableError) -> ModelError {
    match err {
        TableError::ResourceLimit => ModelError::ResourceLimit,
        _ => ModelError::InvalidLocation,
    }
}

fn range_table(source: &Snapshot, range: CellRange) -> Result<&Table> {
    let sheet = table(source.model(), range.table)?;
    if !range.fits(sheet) || source.model().sheet(range.table).is_none() {
        return Err(ModelError::InvalidRange(range));
    }
    Ok(sheet)
}

fn cell(range: CellRange, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: range.table,
        row,
        column,
    }
}

fn value(s: &Snapshot, t: &Table, at: CellAddress) -> Result<CellValue> {
    let v = t.value(at.row, at.column);
    let Some(result) = s.checked_result(at)? else {
        return Ok(v);
    };
    Ok(settled(result))
}

fn settled(result: &CalculatedValue) -> CellValue {
    match result {
        CalculatedValue::Blank => CellValue::Blank,
        CalculatedValue::Number(x) => CellValue::Number(*x),
        CalculatedValue::Text(x) => CellValue::Text(x.clone()),
        CalculatedValue::Error(x) => CellValue::Error(x.clone()),
        CalculatedValue::Boolean(x) => CellValue::Boolean(*x),
    }
}

fn check_target(s: &Snapshot, t: &Table, at: CellAddress) -> Result<()> {
    if at.row >= t.rows()
        || at.column >= t.columns()
        || !t.is_anchor(at.row, at.column)
        || t.cell(at.row, at.column)
            .is_some_and(|c| c.row_span > 1 || c.column_span > 1)
    {
        return Err(ModelError::InvalidCell(at));
    }
    check_cell(s, at)
}

fn check_cell(s: &Snapshot, at: CellAddress) -> Result<()> {
    if s.spills().any(|(owner, r)| {
        owner != at
            && r.table == at.table
            && (r.first_row..r.first_row + r.row_count).contains(&at.row)
            && (r.first_column..r.first_column + r.column_count).contains(&at.column)
    }) {
        return Err(ModelError::InvalidCell(at));
    }
    s.model().check_edit_target(EditTarget::Cell(at))
}

fn check_limit(range: CellRange, limit: usize) -> Result<()> {
    if u64::from(range.row_count) * u64::from(range.column_count) > limit as u64 {
        return Err(ModelError::ResourceLimit);
    }
    Ok(())
}

fn display(value: &CellValue) -> String {
    match value {
        CellValue::Blank => String::new(),
        CellValue::Text(v) | CellValue::Error(v) | CellValue::Formula(v) => v.clone(),
        CellValue::Number(n) => n.to_string(),
        CellValue::Boolean(b) => if *b { "TRUE" } else { "FALSE" }.into(),
    }
}

#[derive(Ord, PartialOrd, Eq, PartialEq)]
enum Key {
    Blank,
    Text(String),
    Number(u64),
    Boolean(bool),
    Error(String),
}

fn key(v: CellValue) -> Result<Key> {
    Ok(match v {
        CellValue::Blank => Key::Blank,
        CellValue::Text(s) => Key::Text(eoc_model::collation::key(&s)),
        CellValue::Number(n) => Key::Number(if n == 0.0 { 0 } else { n.to_bits() }),
        CellValue::Boolean(b) => Key::Boolean(b),
        CellValue::Error(s) => Key::Error(s),
        CellValue::Formula(_) => return Err(ModelError::InvalidFormula),
    })
}

fn compact_filters(
    sheet: &Table,
    range: CellRange,
    kept: &[u32],
) -> Result<Vec<eoc_model::AutoFilter>> {
    let mut filters = sheet.filters().to_vec();
    let columns = range.first_column..range.first_column + range.column_count;
    let rows = range.first_row..range.first_row + range.row_count;
    for filter in &mut filters {
        if filter.rows.start >= rows.end
            || filter.rows.end <= rows.start
            || filter.columns.start >= columns.end
            || filter.columns.end <= columns.start
        {
            continue;
        }
        if filter.columns != columns
            || filter.rows.start + 1 != rows.start
            || filter.rows.end != rows.end
        {
            return Err(ModelError::InvalidRange(range));
        }
        if filter
            .criteria
            .iter()
            .any(|c| matches!(c.condition, eoc_model::FilterCondition::Preserved))
        {
            return Err(ModelError::ReadOnly);
        }
        let mut spans: Vec<std::ops::Range<u32>> = Vec::new();
        let mut hidden = filter.excluded.iter().peekable();
        for (i, &old) in kept.iter().enumerate() {
            while hidden.peek().is_some_and(|r| r.end <= old) {
                hidden.next();
            }
            if hidden.peek().is_some_and(|r| r.contains(&old)) {
                let row = rows.start + i as u32;
                if let Some(last) = spans.last_mut()
                    && last.end == row
                {
                    last.end = row + 1;
                } else {
                    spans.push(row..row + 1);
                }
            }
        }
        filter.rows.end = rows.start + kept.len() as u32;
        filter.excluded = spans;
    }
    Ok(filters)
}

pub fn remove_duplicates(
    doc: &Document,
    source: &Snapshot,
    range: CellRange,
    columns: &[u32],
    header: bool,
    limit: usize,
) -> Result<(Snapshot, u32)> {
    let sheet = range_table(source, range)?;
    check_limit(range, limit)?;
    if columns.is_empty()
        || columns.iter().copied().collect::<BTreeSet<_>>().len() != columns.len()
        || columns
            .iter()
            .any(|c| !(range.first_column..range.first_column + range.column_count).contains(c))
    {
        return Err(ModelError::InvalidRange(range));
    }
    let start = range.first_row + u32::from(header);
    let right = range.first_column + range.column_count;
    let mut end = range.first_row + range.row_count;
    let mut structured = None;
    for t in sheet.structured_tables() {
        if t.rows.start >= end
            || t.rows.end <= range.first_row
            || t.first_column >= right
            || t.column_range().end <= range.first_column
        {
            continue;
        }
        if start != t.data_rows().start
            || !(range == t.range(range.table)
                || range == t.filter_range(range.table)
                || range == t.data_range(range.table))
        {
            return Err(ModelError::InvalidRange(range));
        }
        structured = Some(t);
        end = t.data_rows().end;
    }
    let mut seen = BTreeSet::new();
    let mut keep = Vec::new();
    let mut remove = Vec::new();
    for r in start..end {
        let item = columns
            .iter()
            .map(|&c| key(value(source, sheet, cell(range, r, c))?))
            .collect::<Result<Vec<_>>>()?;
        if seen.insert(item) {
            keep.push(r)
        } else {
            remove.push(r)
        }
    }
    if remove.is_empty() {
        return Ok((doc.checked_snapshot(source.version())?, 0));
    }
    let count = remove.len() as u32;
    let data = CellRange {
        first_row: start,
        row_count: end - start,
        ..range
    };
    let filters = compact_filters(sheet, data, &keep)?;
    if structured.is_some_and(|t| t.totals) {
        keep.push(end);
        end += 1;
    }
    let bottom = end - count;
    keep.extend(remove);
    for (i, old) in keep.iter().copied().enumerate() {
        let target = start + i as u32;
        if old != target || target >= bottom {
            for c in range.first_column..right {
                check_target(source, sheet, cell(range, target, c))?;
            }
        }
    }
    let next = doc.edit(source.version(), |tx| {
        // The sorted suffix lists the source records discarded after compaction.
        let discarded = &keep[(bottom - start) as usize..];
        for (at, id) in source.model().cell_comments(range.table) {
            if (range.first_column..right).contains(&at.column)
                && discarded.binary_search(&at.row).is_ok()
            {
                tx.remove_comment(id)?;
            }
        }
        crate::remap::permute_rows(
            tx,
            CellRange {
                row_count: end - start,
                ..data
            },
            &keep,
        )?;
        let mut updated = table(tx.model(), range.table)?.clone();
        for row in bottom..end {
            for column in range.first_column..right {
                updated
                    .set_value(row, column, CellValue::Blank)
                    .map_err(error)?;
            }
        }
        if let Some(original) = structured {
            let mut tables = updated.structured_tables().to_vec();
            let t = tables
                .iter_mut()
                .find(|t| t.id == original.id)
                .ok_or(ModelError::InvalidRange(range))?;
            t.rows.end = bottom;
            updated.set_structured_tables(tables).map_err(error)?;
        }
        updated.set_filters(filters).map_err(error)?;
        sync_database(tx, range.table, &updated)?;
        tx.replace(range.table, Object::Table(updated))
    })?;
    Ok((next, count))
}
