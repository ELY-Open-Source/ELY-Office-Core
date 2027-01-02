//! Reports whose source worksheet is removed. As in Excel they keep their records and everything that
//! can be made from them, and only a refresh fails.
use eoc_model::{ModelError, Object, ObjectId, PivotLayout, PivotLost, Table, Transaction};

/// Leaves the name of its source and the formats of the columns in a layout, in place of the worksheet.
pub(crate) fn part(layout: &mut PivotLayout, source: &Table, name: &str) {
    let range = layout.source;
    let formats = (0..range.column_count).map(|column| {
        let code = source.number_format(range.first_row + 1, range.first_column + column);
        code.map(str::to_owned)
    });
    layout.lost = Some(PivotLost {
        sheet: Some(name.to_owned()),
        linked: false,
        formats: formats.collect(),
    });
    layout.source.table = layout.anchor.table;
}

/// Takes the worksheet out of every report on another one that reads from it, in the edit that removes
/// it and before that. Reports on the worksheet itself go with it.
pub fn lose_source(tx: &mut Transaction<'_>, sheet: ObjectId) -> Result<(), ModelError> {
    let model = tx.model();
    let name = model.sheet(sheet).ok_or(ModelError::InvalidLocation)?;
    let name = name.name.clone();
    let Object::Table(source) = model.object(sheet)? else {
        return Err(ModelError::InvalidLocation);
    };
    let source = source.clone();
    let mut kept = model.kept_pivots().to_vec();
    for pivot in &mut kept {
        if pivot.source.table == sheet && pivot.output.table != sheet {
            pivot.source.table = pivot.output.table;
            pivot.lost = true;
        }
    }
    if kept != model.kept_pivots() {
        tx.set_kept_pivots(kept);
    }
    for owner in tx.model().order().to_vec() {
        let Object::Table(table) = tx.model().object(owner)? else {
            continue;
        };
        let reads = |range: eoc_model::CellRange| range.table == sheet && owner != sheet;
        if !table
            .pivots()
            .iter()
            .any(|pivot| reads(pivot.layout.source))
        {
            continue;
        }
        let mut pivots = table.pivots().to_vec();
        for layout in pivots.iter_mut().map(|pivot| &mut pivot.layout) {
            if reads(layout.source) {
                part(layout, &source, &name);
            }
        }
        let mut next = table.clone();
        next.set_pivots(pivots)
            .map_err(|_| ModelError::InvalidLocation)?;
        tx.replace(owner, Object::Table(next))?;
    }
    Ok(())
}
