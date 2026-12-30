use super::{Change, Result};
use crate::formula::{self, Endpoint, Reference, Target, quote_sheet};
use eoc_model::{CellAddress, CellRange, Model, ModelError, ObjectId};

fn sheet(model: &Model, id: ObjectId) -> Result<String> {
    model
        .sheet(id)
        .map(|s| quote_sheet(&s.name))
        .ok_or(ModelError::MissingObject(id))
}

fn endpoints(mut a: Endpoint, mut b: Option<Endpoint>, range: CellRange) -> String {
    let adjust = |first: &mut Option<u32>, last: &mut Option<u32>, low: u32, count: u32| {
        if let (Some(first), Some(last)) = (first, last) {
            let high = low + count - 1;
            (*first, *last) = if *first > *last {
                (high, low)
            } else {
                (low, high)
            };
        }
    };
    if let Some(end) = &mut b {
        adjust(&mut a.row, &mut end.row, range.first_row, range.row_count);
        adjust(
            &mut a.column,
            &mut end.column,
            range.first_column,
            range.column_count,
        );
    } else {
        a.row = a.row.map(|_| range.first_row);
        a.column = a.column.map(|_| range.first_column);
    }
    let mut out = String::new();
    a.write(&mut out);
    if let Some(end) = b {
        out.push(':');
        end.write(&mut out);
    }
    out
}

pub(super) fn shifted(source: &str, from: CellAddress, to: CellAddress) -> Result<String> {
    formula::shift(
        source,
        i64::from(to.row) - i64::from(from.row),
        i64::from(to.column) - i64::from(from.column),
    )
    .map_err(|_| ModelError::InvalidFormula)
}

impl Change<'_> {
    fn subject(self) -> Option<ObjectId> {
        match self {
            Self::Structure { sheet, .. } => Some(sheet),
            Self::Transfer {
                from, copy: false, ..
            } => Some(from.table),
            _ => None,
        }
    }

    fn target(
        self,
        model: &Model,
        original: &str,
        reference: &Reference,
        owner: Option<ObjectId>,
        next_owner: Option<ObjectId>,
    ) -> Result<Option<String>> {
        if reference.workbook.is_some() {
            return Ok(None);
        }
        let unqualified = reference.sheet.is_none();
        let crossing = unqualified && owner != next_owner;
        let Target::Cells { first, last } = reference.target else {
            if crossing {
                match &reference.target {
                    Target::Name(name) if model.defined_name(owner, name).is_some() => {
                        let prefix = sheet(model, owner.ok_or(ModelError::InvalidFormula)?)?;
                        return Ok(Some(format!(
                            "{prefix}!{}",
                            &original[reference.target_bytes()]
                        )));
                    }
                    Target::Name(name) if model.defined_name(next_owner, name).is_some() => {
                        return Err(ModelError::InvalidFormula);
                    }
                    Target::Structured(s) if s.table.is_none() => {
                        return Err(ModelError::InvalidFormula);
                    }
                    _ => {}
                }
            }
            return Ok(None);
        };
        let Some(subject) = self.subject() else {
            return Ok(None);
        };
        let id = if let Some(name) = &reference.sheet {
            let Some(id) = model.sheet_by_name(name) else {
                return Ok(None);
            };
            id
        } else {
            owner.unwrap_or(subject)
        };
        if let Some(end_name) = &reference.end_sheet {
            let end = model
                .sheet_by_name(end_name)
                .ok_or(ModelError::InvalidFormula)?;
            if end != id {
                let index = |id| {
                    model
                        .order()
                        .iter()
                        .position(|&entry| entry == id)
                        .ok_or(ModelError::MissingObject(id))
                };
                let (a, b, at) = (index(id)?, index(end)?, index(subject)?);
                if (a.min(b)..=a.max(b)).contains(&at) {
                    let area = reference.range(subject).ok_or(ModelError::InvalidFormula)?;
                    if self.reference(area)? != Some(area) {
                        return Err(ModelError::InvalidRange(area));
                    }
                }
                return Ok(None);
            }
        }
        let old = reference.range(id).ok_or(ModelError::InvalidFormula)?;
        let mapped = self.reference(old)?;
        if mapped == Some(old) && !crossing {
            return Ok(None);
        }
        // A workbook name with no sheet qualifier has no unique local address in a multi-sheet book.
        if owner.is_none()
            && unqualified
            && model
                .order()
                .iter()
                .any(|&id| id != subject && model.sheet(id).is_some())
        {
            return Err(ModelError::InvalidFormula);
        }
        let Some(new) = mapped else {
            return Ok(Some("#REF!".to_owned()));
        };
        let target = reference.target_bytes();
        let mut replacement = String::new();
        if id == new.table && !unqualified {
            replacement.push_str(&original[reference.bytes.start..target.start]);
        } else if !unqualified || next_owner.unwrap_or(id) != new.table {
            replacement.push_str(&sheet(model, new.table)?);
            replacement.push('!');
        }
        if new.first_row == old.first_row
            && new.first_column == old.first_column
            && new.row_count == old.row_count
            && new.column_count == old.column_count
        {
            replacement.push_str(&original[target]);
        } else {
            replacement.push_str(&endpoints(first, last, new));
        }
        Ok(Some(replacement))
    }

    pub(super) fn formula(
        self,
        model: &Model,
        source: &str,
        owner: Option<ObjectId>,
        next_owner: Option<ObjectId>,
    ) -> Result<Option<String>> {
        let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
        let mut rewritten = None;
        for reference in parsed.references().iter().rev() {
            if let Some(new) = self.target(model, source, reference, owner, next_owner)? {
                rewritten
                    .get_or_insert_with(|| source.to_owned())
                    .replace_range(reference.bytes.clone(), &new);
            }
        }
        if let Some(text) = &rewritten {
            formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
        }
        Ok(rewritten)
    }

    pub(super) fn placed_formula(
        self,
        model: &Model,
        source: &str,
        from: CellAddress,
        to: CellAddress,
    ) -> Result<String> {
        if self.changes_targets() {
            Ok(self
                .formula(model, source, Some(from.table), Some(to.table))?
                .unwrap_or_else(|| source.to_owned()))
        } else {
            shifted(source, from, to)
        }
    }
}
