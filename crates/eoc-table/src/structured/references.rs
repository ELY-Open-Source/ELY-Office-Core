use super::*;
use crate::formula::{Endpoint, Item, Reference, Structured, Target, quote_sheet};
use eoc_model::{DefinedName, SlicerSource};

pub(super) fn escaped(name: &str) -> String {
    let mut text = String::new();
    for ch in name.chars() {
        if matches!(ch, '\'' | '[' | ']' | '#' | '@') {
            text.push('\'');
        }
        text.push(ch);
    }
    text
}

fn selector(s: &Structured) -> String {
    let name = s.table.as_deref().unwrap_or_default();
    let column = s.first_column.as_deref().map(escaped);
    if let Some(col) = &column
        && s.last_column.is_none()
    {
        match s.items.as_slice() {
            [] => return format!("{name}[{col}]"),
            [Item::ThisRow] => return format!("{name}[@{col}]"),
            _ => {}
        }
    }
    let mut fields = s
        .items
        .iter()
        .map(|item| {
            match item {
                Item::All => "[#All]",
                Item::Data => "[#Data]",
                Item::Headers => "[#Headers]",
                Item::Totals => "[#Totals]",
                Item::ThisRow => "[#This Row]",
            }
            .to_owned()
        })
        .collect::<Vec<_>>();
    if let Some(col) = column {
        let mut field = format!("[{col}]");
        if let Some(last) = &s.last_column {
            field.push_str(&format!(":[{}]", escaped(last)));
        }
        fields.push(field);
    }
    format!("{name}[{}]", fields.join(","))
}

fn absolute(area: CellRange, sheet: &str, with_sheet: bool) -> String {
    let mut out = if with_sheet {
        format!("{}!", quote_sheet(sheet))
    } else {
        String::new()
    };
    let endpoint = |row, col| Endpoint {
        row: Some(row),
        column: Some(col),
        absolute_row: true,
        absolute_column: true,
    };
    endpoint(area.first_row, area.first_column).write(&mut out);
    if area.row_count > 1 || area.column_count > 1 {
        out.push(':');
        endpoint(
            area.first_row + area.row_count - 1,
            area.first_column + area.column_count - 1,
        )
        .write(&mut out);
    }
    out
}

#[derive(Clone, Copy)]
pub(super) enum Change<'a> {
    Name(&'a str),
    Column(&'a str, &'a str),
    Detach,
    Delete,
    Removed(&'a BTreeSet<String>),
}

pub(super) struct Revision<'a> {
    pub owner: ObjectId,
    pub original: &'a StructuredTable,
    pub op: Change<'a>,
}

impl Revision<'_> {
    fn matches(&self, model: &Model, r: &Reference, here: Option<u32>) -> bool {
        if r.workbook.is_some()
            || r.end_sheet.is_some()
            || r.sheet
                .as_ref()
                .is_some_and(|n| model.sheet_by_name(n) != Some(self.owner))
        {
            return false;
        }
        let table = match &r.target {
            Target::Name(name) => Some(name.as_str()),
            Target::Structured(s) => s.table.as_deref(),
            Target::Cells { .. } => return false,
        };
        table.map_or(here == Some(self.original.id), |name| {
            name.to_uppercase() == self.original.name.to_uppercase()
        })
    }

    pub(super) fn rewrite(
        &self,
        model: &Model,
        source: &str,
        site: Option<CellAddress>,
        here: Option<u32>,
    ) -> Result<Option<String>> {
        let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
        let mut result = None;
        for r in parsed.references().iter().rev() {
            if !self.matches(model, r, here) {
                continue;
            }
            let mut span = r.target_bytes();
            let target = match self.op {
                Change::Name(name) => {
                    match &r.target {
                        Target::Name(_) => {}
                        Target::Structured(s) if s.table.is_some() => {
                            span.end = span.start
                                + s.table.as_ref().ok_or(ModelError::InvalidFormula)?.len();
                        }
                        _ => continue,
                    }
                    name.to_owned()
                }
                Change::Column(old, new) => {
                    let Target::Structured(s) = &r.target else {
                        continue;
                    };
                    let mut changed = s.clone();
                    for col in [&mut changed.first_column, &mut changed.last_column]
                        .into_iter()
                        .flatten()
                    {
                        if col.to_uppercase() == old.to_uppercase() {
                            *col = new.to_owned();
                        }
                    }
                    if *s == changed {
                        continue;
                    }
                    selector(&changed)
                }
                Change::Detach => {
                    let area = match &r.target {
                        Target::Name(_) => Some(self.original.data_range(self.owner)),
                        Target::Structured(s) => {
                            if s.items == [Item::ThisRow] && site.is_none() {
                                return Err(ModelError::InvalidFormula);
                            }
                            s.area(self.original, self.owner, site, r.taken)
                        }
                        _ => continue,
                    };
                    span = r.bytes.clone();
                    let title = &model
                        .sheet(self.owner)
                        .ok_or(ModelError::InvalidLocation)?
                        .name;
                    if let Some(area) = area.filter(|a| a.row_count != 0) {
                        absolute(area, title, site.is_none_or(|at| at.table != self.owner))
                    } else {
                        "#REF!".into()
                    }
                }
                Change::Delete | Change::Removed(_) => {
                    if let Change::Removed(names) = self.op {
                        let Target::Structured(s) = &r.target else {
                            continue;
                        };
                        if ![&s.first_column, &s.last_column]
                            .into_iter()
                            .flatten()
                            .any(|col| names.contains(&col.to_uppercase()))
                        {
                            continue;
                        }
                    }
                    span = r.bytes.clone();
                    "#REF!".into()
                }
            };
            result
                .get_or_insert_with(|| source.to_owned())
                .replace_range(span, &target);
        }
        if let Some(code) = &result {
            formula::parse(code).map_err(|_| ModelError::InvalidFormula)?;
        }
        Ok(result)
    }

    pub(super) fn apply(&self, model: &Model, plans: &mut Tables) -> Result<()> {
        for &owner in model.order() {
            if model.sheet(owner).is_none() {
                continue;
            }
            let current = plans.get(&owner).unwrap_or(table(model, owner)?);
            let mut updated = None;
            for (row, column) in current.indexed_cells(CellKind::Formula) {
                let site = CellAddress {
                    table: owner,
                    row,
                    column,
                };
                let here = current.structured_at(row, column).map(|t| t.id);
                let code = current
                    .formula(row, column)
                    .ok_or(ModelError::InvalidFormula)?;
                if let Some(replacement) = self.rewrite(model, code, Some(site), here)? {
                    let draft = updated.get_or_insert_with(|| current.clone());
                    if !draft.formula_regions().is_empty() {
                        draft.set_formula_regions(Vec::new()).map_err(error)?;
                    }
                    draft
                        .set_value(row, column, CellValue::Formula(replacement))
                        .map_err(error)?;
                }
            }
            let mut annotations = current.annotations().clone();
            for rule in &mut annotations.rules {
                let row = rule.range.first_row;
                let column = rule.range.first_column;
                let site = CellAddress {
                    table: owner,
                    row,
                    column,
                };
                let here = current.structured_at(row, column).map(|t| t.id);
                for code in &mut rule.formulas {
                    if let Some(replacement) = self.rewrite(model, code, Some(site), here)? {
                        *code = replacement;
                    }
                }
            }
            if &annotations != current.annotations() {
                updated
                    .get_or_insert_with(|| current.clone())
                    .set_annotations(annotations)
                    .map_err(error)?;
            }
            transform(current, &mut updated, |t, at, source| {
                if matches!(self.op, Change::Detach) && t == self.original.id {
                    return Ok(None);
                }
                self.rewrite(
                    model,
                    source,
                    Some(CellAddress {
                        table: owner,
                        row: at.0,
                        column: at.1,
                    }),
                    Some(t),
                )
            })?;
            if let Some(mut changed) = updated {
                crate::remap::rewritten(current, &mut changed)?;
                plans.insert(owner, changed);
            }
        }
        Ok(())
    }
}

fn transform(
    current: &Table,
    updated: &mut Option<Table>,
    mut apply: impl FnMut(u32, (u32, u32), &str) -> Result<Option<String>>,
) -> Result<()> {
    if current.structured_tables().is_empty() {
        return Ok(());
    }
    let mut tables = current.structured_tables().to_vec();
    for t in &mut tables {
        let first = t.data_rows().start;
        for (i, column) in t.columns.iter_mut().enumerate() {
            let col = t.first_column + i as u32;
            if let Some(code) = &mut column.calculated
                && let Some(replacement) = apply(t.id, (first, col), code)?
            {
                *code = replacement;
            }
            if let TableTotal::Formula(code) = &mut column.total
                && let Some(replacement) = apply(t.id, (t.rows.end - 1, col), code)?
            {
                *code = replacement;
            }
        }
    }
    if tables != current.structured_tables() {
        updated
            .get_or_insert_with(|| current.clone())
            .set_structured_tables(tables)
            .map_err(error)?;
    }
    Ok(())
}

/// A formula whose references to its own table name the table, for a cell outside of it.
pub(crate) fn named(source: &str, table: &str) -> Result<String> {
    let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
    let mut text = source.to_owned();
    for reference in parsed.references().iter().rev() {
        if matches!(&reference.target, Target::Structured(own) if own.table.is_none()) {
            text.insert_str(reference.target_bytes().start, table);
        }
    }
    Ok(text)
}

pub(crate) fn map_templates(
    current: &Table,
    updated: &mut Option<Table>,
    mut apply: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<()> {
    transform(current, updated, |_, _, source| apply(source))
}

pub(crate) fn rewrite_templates(
    model: &Model,
    plans: &mut Tables,
    mut apply: impl FnMut(ObjectId, &str) -> Result<Option<String>>,
) -> Result<()> {
    for &id in model.order() {
        if model.sheet(id).is_none() {
            continue;
        }
        let old = table(model, id)?;
        let current = plans.get(&id).unwrap_or(old);
        let mut updated = None;
        transform(current, &mut updated, |table_id, _, source| {
            if let Some(t) = old.structured_tables().iter().find(|t| t.id == table_id)
                && current.structured_tables().iter().any(|next| {
                    next.id == table_id
                        && (t.rows != next.rows || t.column_range() != next.column_range())
                })
            {
                // The surviving row already supplied the projected formula during a structural edit.
                return Ok(None);
            }
            apply(id, source)
        })?;
        if let Some(next) = updated {
            plans.insert(id, next);
        }
    }
    Ok(())
}

fn revise(tx: &mut Transaction<'_>, owner: ObjectId, id: u32, op: Change<'_>) -> Result<()> {
    let model = tx.model();
    let sheet = writable(model, owner)?;
    let original = sheet
        .structured_tables()
        .iter()
        .find(|t| t.id == id)
        .ok_or(ModelError::InvalidLocation)?;
    let revision = Revision {
        owner,
        original,
        op,
    };
    let mut plans = Tables::new();
    revision.apply(model, &mut plans)?;
    let new = match op {
        Change::Name(new) => Some(Some(new)),
        Change::Detach => Some(None),
        _ => None,
    };
    let mut kept = None;
    if let Some(new) = new {
        crate::pivot::rename_source(model, &mut plans, &original.name, new)?;
        kept = crate::pivot::renamed(model, &original.name, new);
    }
    let mut names = Vec::new();
    for item in model.defined_names() {
        if let Some(formula) = revision.rewrite(model, &item.formula, None, None)? {
            names.push(DefinedName {
                formula,
                ..item.clone()
            });
        }
    }
    let grid = plans.entry(owner).or_insert_with(|| sheet.clone());
    let mut definitions = grid.structured_tables().to_vec();
    let pos = definitions
        .iter()
        .position(|t| t.id == id)
        .ok_or(ModelError::InvalidLocation)?;
    let t = &mut definitions[pos];
    match op {
        Change::Name(new) => t.name = new.to_owned(),
        Change::Column(old, new) => {
            let index = t.column(old).ok_or(ModelError::InvalidLocation)?;
            t.columns[(index - t.first_column) as usize].name = new.to_owned();
            if t.header {
                grid.set_value(t.rows.start, index, CellValue::Text(new.to_owned()))
                    .map_err(error)?;
            }
        }
        Change::Detach => {
            definitions.remove(pos);
        }
        _ => return Err(ModelError::InvalidLocation),
    }
    metadata(grid, definitions)?;
    if let Change::Column(old, new) = op {
        let column = original.column(old).ok_or(ModelError::InvalidLocation)?;
        let column = original.columns[(column - original.first_column) as usize].id;
        crate::slicers::rename(
            model,
            &mut plans,
            &SlicerSource::Table { table: id, column },
            old,
            new,
        )?;
    }
    let lost = crate::slicers::drop_orphans(model, &mut plans)?;
    for (sheet, changed) in plans {
        tx.replace(sheet, Object::Table(changed))?;
    }
    for name in names {
        tx.set_defined_name(name)?;
    }
    for name in lost {
        tx.remove_defined_name(None, &name)?;
    }
    if let Some(kept) = kept {
        tx.set_kept_pivots(kept);
    }
    Ok(())
}

pub fn rename(tx: &mut Transaction<'_>, sheet: ObjectId, id: u32, name: &str) -> Result<()> {
    check_name(tx.model(), name, Some(id))?;
    revise(tx, sheet, id, Change::Name(name))
}

pub fn rename_column(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    id: u32,
    column_id: u32,
    name: &str,
) -> Result<()> {
    header(name)?;
    let grid = table(tx.model(), sheet)?;
    let t = grid
        .structured_tables()
        .iter()
        .find(|t| t.id == id)
        .ok_or(ModelError::InvalidLocation)?;
    let i = index(t, column_id)?;
    if t.column(name)
        .is_some_and(|n| n - t.first_column != i as u32)
    {
        return Err(ModelError::NameConflict);
    }
    let previous = t.columns[i].name.clone();
    revise(tx, sheet, id, Change::Column(&previous, name))
}

/// Convert to a range, retaining the data and converting table references to absolute A1 areas.
pub fn remove(tx: &mut Transaction<'_>, sheet: ObjectId, id: u32) -> Result<()> {
    revise(tx, sheet, id, Change::Detach)
}
