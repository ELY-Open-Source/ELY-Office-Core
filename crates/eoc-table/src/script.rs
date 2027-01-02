use std::collections::{BTreeMap, BTreeSet};

use crate::{
    calculation, edit,
    eval::EvalError,
    grid::{GridView, Selection, natural_width},
    rules,
    workbook::table,
};
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, EMU_PER_LOGICAL_PX,
    EditTarget, ModelError, Object, ObjectId, SheetProtection, Snapshot, Table, Version,
};
use eoc_render::RenderError;
use eoc_text::{Fonts, TextStyle};

const MAX_CELLS: usize = 10_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TEXT: usize = 32_767;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    Model(ModelError),
    Selection,
    Limit,
    Merged(CellAddress),
    InvalidIndex(usize),
    InvalidValue(CellAddress),
    Protected(ObjectId),
    Formula(CellAddress),
    Rule(CellAddress, rules::RuleError),
    Calculation(calculation::Error),
    Layout(CellAddress, RenderError),
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub value: Value,
    pub formula: Option<String>,
}

#[derive(Debug)]
pub struct Capture {
    version: Version,
    sheet: ObjectId,
    selection: Selection,
    cells: Vec<Cell>,
    bytes: usize,
}

#[derive(Debug, Default)]
pub struct Batch {
    /// Zero-based row-major offsets in the captured range.
    pub writes: Vec<(usize, Value)>,
    pub header_bold: Option<bool>,
    pub autofit: bool,
}

fn size(at: CellAddress, value: &Value) -> Result<usize> {
    match value {
        Value::Text(text) if text.len() <= MAX_TEXT && !text.contains('\0') => Ok(text.len()),
        Value::Number(x) if x.is_finite() => Ok(size_of::<f64>()),
        Value::Boolean(_) => Ok(1),
        Value::Blank => Ok(0),
        _ => Err(Error::InvalidValue(at)),
    }
}

fn checked_value(snapshot: &Snapshot, at: CellAddress) -> Result<Value> {
    rules::value(snapshot, at).map_err(|error| match error {
        EvalError::Pending(address) => Error::Model(ModelError::UnconfirmedCell(address)),
        EvalError::Model(error) => Error::Model(error),
        EvalError::Limit => Error::Limit,
        error => Error::Rule(at, error.into()),
    })
}

fn address(range: CellRange, index: usize) -> CellAddress {
    let i = index as u32;
    CellAddress {
        table: range.table,
        row: range.first_row + i / range.column_count,
        column: range.first_column + i % range.column_count,
    }
}

pub fn capture(snapshot: &Snapshot, sheet: ObjectId, view: &GridView) -> Result<Capture> {
    let model = snapshot.model();
    model.check_complete()?;
    let data = table(model, sheet)?;
    let selection = view.selection.as_ref().ok_or(Error::Selection)?;
    if &Selection::new(data, selection.anchor, selection.focus).map_err(|_| Error::Selection)?
        != selection
    {
        return Err(Error::Selection);
    }
    let range = selection.range(sheet);
    let count = u64::from(range.row_count) * u64::from(range.column_count);
    if count > MAX_CELLS as u64 {
        return Err(Error::Limit);
    }
    let mut owners = vec![None; count as usize];
    for (owner, spill) in snapshot.spills().filter(|(_, s)| s.table == sheet) {
        let rows = range.first_row.max(spill.first_row)
            ..(range.first_row + range.row_count).min(spill.first_row + spill.row_count);
        let columns = range.first_column.max(spill.first_column)
            ..(range.first_column + range.column_count)
                .min(spill.first_column + spill.column_count);
        if columns.is_empty() {
            continue;
        }
        for r in rows {
            let offset = (r - range.first_row) * range.column_count;
            for c in columns.clone() {
                let index = (offset + c - range.first_column) as usize;
                if owners[index].replace(owner).is_some() {
                    return Err(ModelError::InvalidFormula.into());
                }
            }
        }
    }
    let mut cells = Vec::with_capacity(count as usize);
    let mut bytes = 0;
    for (i, owner) in owners.into_iter().enumerate() {
        let at = address(range, i);
        if !data.is_anchor(at.row, at.column)
            || data
                .cell(at.row, at.column)
                .is_some_and(|c| c.row_span > 1 || c.column_span > 1)
        {
            return Err(Error::Merged(at));
        }
        let value = checked_value(snapshot, at)?;
        let origin = owner.unwrap_or(at);
        let concealed = snapshot.model().conceals_formula(origin);
        let formula = data
            .formula(origin.row, origin.column)
            .map(|source| if concealed { "" } else { source });
        if (owner.is_some() || snapshot.result(at).is_some())
            && (formula.is_none() || snapshot.confirmed_result(at).is_none())
        {
            return Err(ModelError::UnconfirmedCell(at).into());
        }
        bytes += size(at, &value)? + formula.map_or(0, str::len);
        if bytes > MAX_BYTES {
            return Err(Error::Limit);
        }
        cells.push(Cell {
            value,
            formula: formula.map(str::to_owned),
        });
    }
    let version = snapshot.version();
    eprintln!(
        "stage=script_capture version={version:?} sheet={sheet:?} count={count} bytes={bytes}"
    );
    Ok(Capture {
        version,
        sheet,
        selection: selection.clone(),
        cells,
        bytes,
    })
}

impl Capture {
    pub fn version(&self) -> Version {
        self.version
    }
    pub fn range(&self) -> CellRange {
        self.selection.range(self.sheet)
    }
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn apply(
        &self,
        doc: &Document,
        sheet: ObjectId,
        view: &GridView,
        batch: &Batch,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Snapshot> {
        let base = doc.checked_snapshot(self.version)?;
        if sheet != self.sheet || view.selection.as_ref() != Some(&self.selection) {
            return Err(Error::Selection);
        }
        if batch.writes.is_empty() && batch.header_bold.is_none() && !batch.autofit {
            return Ok(base);
        }
        if doc.is_read_only() {
            return Err(ModelError::ReadOnly.into());
        }
        let model = base.model();
        let range = self.range();
        if (batch.header_bold.is_some() || batch.autofit)
            && model.sheet(sheet).ok_or(Error::Selection)?.protection != SheetProtection::None
        {
            return Err(Error::Protected(sheet));
        }
        if batch.writes.len() > MAX_CELLS {
            return Err(Error::Limit);
        }
        let mut bytes = self.bytes;
        let mut writes = BTreeMap::new();
        for (index, value) in &batch.writes {
            let cell = self.cells.get(*index).ok_or(Error::InvalidIndex(*index))?;
            let at = address(range, *index);
            if cell.formula.is_some() {
                return Err(Error::Formula(at));
            }
            model.check_edit_target(EditTarget::Cell(at))?;
            bytes += size(at, value)?;
            if bytes > MAX_BYTES {
                return Err(Error::Limit);
            }
            let data = match value {
                Value::Number(n) => CellValue::Number(*n),
                Value::Boolean(b) => CellValue::Boolean(*b),
                Value::Text(text) if !text.is_empty() => CellValue::Text(text.clone()),
                Value::Text(_) | Value::Blank => CellValue::Blank,
                Value::Error(_) => return Err(Error::InvalidValue(at)),
            };
            if writes.insert(at, data).is_some() {
                return Err(ModelError::DuplicateCell(at).into());
            }
        }
        let mut draft = table(model, sheet)?.clone();
        for (&at, value) in &writes {
            edit::set_cell(model, &mut draft, at, value.clone())?;
        }
        let columns = range.first_column..range.first_column + range.column_count;
        if let Some(bold) = batch.header_bold {
            let r = range.first_row;
            for c in columns.clone() {
                model.check_edit_target(EditTarget::Cell(CellAddress {
                    table: sheet,
                    row: r,
                    column: c,
                }))?;
            }
            draft
                .grid_mut()
                .set_bold(r..r + 1, columns, bold)
                .map_err(edit::error)?;
        }
        let preview = base.preview_edit(|tx| tx.replace(sheet, Object::Table(draft.clone())))?;
        let evaluator = rules::Evaluator::new(&preview, &view.calculation);
        for (&at, value) in &writes {
            let check = evaluator
                .validate(at, value)
                .map_err(|e| Error::Rule(at, e))?;
            if check.severity.is_some() {
                return Err(Error::Rule(
                    at,
                    rules::RuleError::InvalidInput(Box::new(check)),
                ));
            }
        }
        if batch.autofit {
            fit(&preview, range, view, fonts, style, &mut draft)?;
            crate::drawings::hold(table(model, sheet)?, &mut draft)?;
        }
        let result = doc.edit(self.version, |tx| tx.replace(sheet, Object::Table(draft)))?;
        eprintln!(
            "stage=script_apply sheet={sheet:?} before={:?} after={:?} writes={} bold={:?} autofit={}",
            self.version,
            result.version(),
            writes.len(),
            batch.header_bold,
            batch.autofit
        );
        Ok(result)
    }
}

fn fit(
    snapshot: &Snapshot,
    range: CellRange,
    view: &GridView,
    fonts: &mut Fonts,
    style: &TextStyle,
    draft: &mut Table,
) -> Result<()> {
    let columns = range.first_column..range.first_column + range.column_count;
    let rows = 0..draft.rows();
    let context = &view.calculation;
    let mut positions = BTreeSet::new();
    let mut recalculate = false;
    for ((row, column), cell) in draft.cells_in(rows.clone(), columns.clone()) {
        if cell.row_span > 1 || cell.column_span > 1 {
            continue;
        }
        let at = CellAddress {
            table: range.table,
            row,
            column,
        };
        recalculate |=
            draft.formula(row, column).is_some() && snapshot.confirmed_result(at).is_none();
        positions.insert(at);
        if positions.len() > context.cell_limit {
            return Err(Error::Limit);
        }
    }
    for (at, _) in snapshot.results_in(range.table, rows, columns.clone()) {
        recalculate |= snapshot.confirmed_result(at).is_none();
        positions.insert(at);
        if positions.len() > context.cell_limit {
            return Err(Error::Limit);
        }
    }
    let computed = if recalculate {
        let area = CellRange {
            first_row: 0,
            row_count: draft.rows(),
            ..range
        };
        calculation::preview(snapshot, area, context).map_err(Error::Calculation)?
    } else {
        BTreeMap::new()
    };
    positions.extend(computed.keys().copied());
    if positions.len() > context.cell_limit {
        return Err(Error::Limit);
    }
    let pixel = EMU_PER_LOGICAL_PX as u64;
    let mut widths = vec![0; columns.len()];
    let mut evaluator = rules::Evaluator::new(snapshot, context);
    for at in positions {
        let input;
        let value = if let Some(value) = computed.get(&at) {
            value
        } else if recalculate
            && snapshot.result(at).is_some()
            && draft.formula(at.row, at.column).is_none()
        {
            continue;
        } else {
            input = checked_value(snapshot, at)?;
            &input
        };
        if *value == Value::Blank {
            continue;
        }
        let conditional = evaluator.style(at).map_err(|e| Error::Rule(at, e))?;
        let width = natural_width(
            view,
            snapshot.model(),
            at,
            value,
            &conditional,
            fonts,
            style,
        )
        .map_err(|e| Error::Layout(at, e))?;
        let target = &mut widths[(at.column - range.first_column) as usize];
        *target = (*target).max(width.div_ceil(pixel).min(1792) * pixel);
    }
    for (column, width) in columns.zip(widths) {
        if width == 0 && draft.grid().is_none() {
            continue;
        }
        let tracks = &mut draft.grid_mut().columns;
        tracks
            .set_size(column..column + 1, (width > 0).then_some(width))
            .map_err(edit::error)?;
    }
    Ok(())
}
