use std::collections::BTreeMap;

use crate::edit::{Axis, Resize};
use crate::workbook::table;
use eoc_model::{
    CellRange, EditTarget, KeptPivot, Model, ModelError, Object, ObjectId, PivotLook, Table,
    TableError,
};

#[derive(Clone, Copy)]
pub(super) struct Edit {
    id: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
    length: u32,
}

impl Edit {
    pub fn project(self, area: CellRange, source: bool) -> Result<CellRange, ModelError> {
        if area.table != self.id {
            return Ok(area);
        }
        // Whole columns stay whole columns.
        if source && self.axis == Axis::Rows && area.row_count == self.length {
            return Ok(area);
        }
        let mut next = area;
        let (first, len) = match self.axis {
            Axis::Rows => (&mut next.first_row, &mut next.row_count),
            Axis::Columns => (&mut next.first_column, &mut next.column_count),
        };
        let invalid = ModelError::InvalidRange(area);
        let end = first.checked_add(*len).ok_or(invalid)?;
        if self.at >= end {
            return Ok(area);
        }
        // Rows come and go below the headings. Columns of a source may come and go everywhere.
        let columns = self.axis == Axis::Columns;
        let data = source && (columns || self.at > *first);
        match self.op {
            Resize::Insert => {
                if end
                    .checked_add(self.count)
                    .is_none_or(|after| after > self.length)
                {
                    return Err(invalid);
                }
                if self.at <= *first {
                    *first += self.count;
                } else if data {
                    *len += self.count;
                } else {
                    return Err(invalid);
                }
            }
            Resize::Delete => {
                let last = self.at.checked_add(self.count).ok_or(invalid)?;
                if last <= *first {
                    *first -= self.count;
                } else if data {
                    *len -= end.min(last) - self.at.max(*first);
                    *first = self.at.min(*first);
                    if *len < if columns { 1 } else { 2 } {
                        return Err(invalid);
                    }
                } else {
                    return Err(invalid);
                }
            }
        }
        Ok(next)
    }
}

/// Reports on a table follow its new name. Without one they stay on the cells it had.
pub(crate) fn rename_source(
    model: &Model,
    plans: &mut BTreeMap<ObjectId, Table>,
    old: &str,
    new: Option<&str>,
) -> Result<(), ModelError> {
    let area = super::named_source(model, old);
    for &owner in model.order() {
        let Object::Table(original) = model.object(owner)? else {
            continue;
        };
        let mut pivots = original.pivots().to_vec();
        let mut found = false;
        for layout in pivots.iter_mut().map(|p| &mut p.layout) {
            let name = layout.source_name.as_ref().map(|name| name.to_uppercase());
            if name == Some(old.to_uppercase()) {
                layout.source_name = new.map(str::to_owned);
                if let (None, Some(area)) = (new, area) {
                    layout.source = CellRange {
                        column_count: layout.source.column_count,
                        ..area
                    };
                }
                found = true;
            }
        }
        if found {
            model.check_edit_target(EditTarget::Object(owner))?;
            let next = plans.entry(owner).or_insert_with(|| original.clone());
            next.set_pivots(pivots)
                .map_err(|_| ModelError::InvalidLocation)?;
        }
    }
    Ok(())
}

// Output cells move with their sheet. Only refresh may replace the existing cache or report values.
// The result has the kept reports when their sources moved.
pub(crate) fn resize(
    model: &Model,
    plans: &mut BTreeMap<ObjectId, Table>,
    id: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
) -> Result<Option<Vec<KeptPivot>>, ModelError> {
    let sheet = table(model, id)?;
    let length = if axis == Axis::Rows {
        sheet.rows()
    } else {
        sheet.columns()
    };
    let edit = Edit {
        id,
        axis,
        at,
        count,
        op,
        length,
    };
    let kept = super::kept::resized(model, edit)?;
    for &owner in model.order() {
        let Object::Table(original) = model.object(owner)? else {
            continue;
        };
        let old = original.pivots();
        let looks = original.pivot_looks();
        let apart = owner != id && !old.iter().any(|p| p.layout.source.table == id);
        if apart || old.is_empty() && looks.is_empty() {
            continue;
        }
        let mut pivots = old.to_vec();
        for p in &mut pivots {
            if p.layout.lost.is_none() {
                p.layout.source = edit.project(p.layout.source, true)?;
            }
            p.output = edit.project(p.output, false)?;
            p.layout.anchor.row = p.output.first_row;
            p.layout.anchor.column = p.output.first_column;
        }
        if owner != id {
            if pivots == old {
                continue;
            }
            model.check_edit_target(EditTarget::Object(owner))?;
        }
        let next = plans.entry(owner).or_insert_with(|| original.clone());
        next.set_pivots(pivots).map_err(|e| match e {
            TableError::ResourceLimit => ModelError::ResourceLimit,
            _ => ModelError::InvalidLocation,
        })?;
        if owner == id {
            // A report moves as a whole, so its first cell leads the way.
            let moved = looks.iter().map(|look| {
                let first = CellRange {
                    table: id,
                    first_row: look.first.0,
                    first_column: look.first.1,
                    row_count: 1,
                    column_count: 1,
                };
                let to = edit.project(first, false)?;
                Ok(PivotLook {
                    first: (to.first_row, to.first_column),
                    ..look.clone()
                })
            });
            let moved = moved.collect::<Result<Vec<_>, ModelError>>()?;
            next.set_pivot_looks(moved)
                .map_err(|_| ModelError::InvalidLocation)?;
        }
    }
    Ok(kept)
}
