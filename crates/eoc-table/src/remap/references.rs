use super::{Change, Result, intersection, translated};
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

/// Which cells a formula speaks for when its references move.
#[derive(Clone, Copy)]
pub(super) enum Reach {
    /// One cell, or cells that all read alike.
    Cell,
    /// As many rows and columns of cells from this one on, each with its own relative references.
    /// Excel follows these only if all they read has moved.
    Spread(u32, u32),
    /// Cells beside a cut. Excel loses their relative references to what was cut.
    Beside,
}

impl Reach {
    /// What all the cells read through one reference.
    pub fn union(self, area: CellRange, reference: &Reference) -> CellRange {
        let (Self::Spread(rows, columns), &Target::Cells { first, last }) =
            (self, &reference.target)
        else {
            return area;
        };
        let last = last.unwrap_or(first);
        let (down, right) = (rows - 1, columns - 1);
        let mut union = area;
        if first.row.is_some() && !(first.absolute_row && last.absolute_row) {
            union.row_count = union.row_count.saturating_add(down);
            if first.absolute_row != last.absolute_row
                && first.absolute_row == (first.row > last.row)
            {
                // The fixed end is the lower one, so the cells only shorten the range.
                union.row_count = area.row_count;
            }
        }
        if first.column.is_some() && !(first.absolute_column && last.absolute_column) {
            union.column_count = union.column_count.saturating_add(right);
            if first.absolute_column != last.absolute_column
                && first.absolute_column == (first.column > last.column)
            {
                union.column_count = area.column_count;
            }
        }
        union
    }
}

fn relative(reference: &Reference) -> bool {
    let Target::Cells { first, last } = reference.target else {
        return false;
    };
    let ends = [Some(first), last];
    ends.into_iter()
        .flatten()
        .any(|end| !end.absolute_row || !end.absolute_column)
}

/// A formula for a rule that only knows its own sheet: prefixes that name one of these are dropped.
pub(crate) fn localised(model: &Model, source: &str, sheets: [ObjectId; 2]) -> Result<String> {
    let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
    let mut text = source.to_owned();
    for reference in parsed.references().iter().rev() {
        let own = reference
            .sheet
            .as_ref()
            .and_then(|name| model.sheet_by_name(name));
        if matches!(reference.target, Target::Cells { .. })
            && reference.workbook.is_none()
            && reference.end_sheet.is_none()
            && own.is_some_and(|id| sheets.contains(&id))
        {
            text.replace_range(reference.bytes.start..reference.target_bytes().start, "");
        }
    }
    Ok(text)
}

impl Change<'_> {
    /// What a reference reads now.
    fn followed(
        self,
        area: CellRange,
        reference: &Reference,
        reach: Reach,
    ) -> Result<Option<CellRange>> {
        match (self, reach) {
            (Self::Transfer { from, to, .. }, Reach::Spread(..)) if relative(reference) => {
                let union = reach.union(area, reference);
                if intersection(union, from) == Some(union) {
                    return Ok(Some(translated(area, from, to)));
                }
                let covered = intersection(union, to) == Some(union);
                Ok((!covered || intersection(union, from).is_some()).then_some(area))
            }
            (Self::Swap(swap), Reach::Beside)
                if relative(reference) && intersection(area, swap.cut()) == Some(area) =>
            {
                Ok(None)
            }
            _ => self.reference(area),
        }
    }

    fn subject(self) -> Option<ObjectId> {
        match self {
            Self::Structure { sheet, .. } => Some(sheet),
            Self::Swap(swap) => Some(swap.range.table),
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
        reach: Reach,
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
            // Excel leaves a reference over several sheets as it is, whatever moves on one of them.
            if end != id {
                return Ok(None);
            }
        }
        let old = reference.range(id).ok_or(ModelError::InvalidFormula)?;
        let mapped = self.followed(old, reference, reach)?;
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
        let target = reference.target_bytes();
        let Some(new) = mapped else {
            // Excel keeps the name of the sheet that a formula names.
            let sheet = &original[reference.bytes.start..target.start];
            return Ok(Some(format!("{sheet}#REF!")));
        };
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
        self.reached(model, source, (owner, next_owner), Reach::Cell)
    }

    pub(super) fn reached(
        self,
        model: &Model,
        source: &str,
        (owner, next_owner): (Option<ObjectId>, Option<ObjectId>),
        reach: Reach,
    ) -> Result<Option<String>> {
        let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
        let mut rewritten = None;
        for reference in parsed.references().iter().rev() {
            if let Some(new) = self.target(model, source, reference, owner, next_owner, reach)? {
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
