use std::collections::BTreeMap;

use crate::edit::{Axis, Resize};
use crate::workbook::table;
use eoc_model::{CellRange, EditTarget, Model, ModelError, Object, ObjectId, Table, TableError};

#[derive(Clone, Copy)]
struct Edit {
    id: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
    length: u32,
}

impl Edit {
    fn project(self, area: CellRange, source: bool) -> Result<CellRange, ModelError> {
        if area.table != self.id {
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
        let data = source && self.axis == Axis::Rows && self.at > *first;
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
                    *len -= end.min(last) - self.at;
                    if *len < 2 {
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

// Output cells move with their sheet. Only refresh may replace the existing cache or report values.
pub(crate) fn resize(
    model: &Model,
    plans: &mut BTreeMap<ObjectId, Table>,
    id: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
) -> Result<(), ModelError> {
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
    for &owner in model.order() {
        let Object::Table(original) = model.object(owner)? else {
            continue;
        };
        let old = original.pivots();
        if old.is_empty() || owner != id && !old.iter().any(|p| p.layout.source.table == id) {
            continue;
        }
        let mut pivots = old.to_vec();
        for p in &mut pivots {
            p.layout.source = edit.project(p.layout.source, true)?;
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
    }
    Ok(())
}
