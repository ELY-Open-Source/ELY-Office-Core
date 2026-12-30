use super::*;
use crate::edit::{Axis, Resize};
use references::{Change, Revision};

#[derive(Clone, Copy)]
struct Edit {
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
}

impl Edit {
    fn affected(self, t: &StructuredTable) -> Range<u32> {
        if self.axis == Axis::Rows {
            t.rows.clone()
        } else {
            t.column_range()
        }
    }

    fn inside(self, range: &Range<u32>) -> bool {
        self.op == Resize::Insert && self.at > range.start && self.at < range.end
    }

    fn removed(self, index: u32) -> bool {
        self.op == Resize::Delete && (self.at..self.at + self.count).contains(&index)
    }

    fn edge(self, index: u32) -> u32 {
        match self.op {
            Resize::Insert if index >= self.at => index + self.count,
            Resize::Insert => index,
            Resize::Delete => index - index.saturating_sub(self.at).min(self.count),
        }
    }

    fn span(self, t: &StructuredTable) -> Range<u32> {
        let span = self.affected(t);
        if span.end <= self.at {
            span
        } else {
            self.edge(span.start)..self.edge(span.end)
        }
    }

    fn deleted(
        self,
        t: &StructuredTable,
        mut apply: impl FnMut(Change<'_>) -> Result<()>,
    ) -> Result<()> {
        if self.op == Resize::Delete {
            if self.span(t).is_empty() {
                apply(Change::Delete)?;
            } else if self.axis == Axis::Columns {
                let removed = t
                    .column_range()
                    .zip(&t.columns)
                    .filter(|(col, _)| self.removed(*col))
                    .map(|(_, c)| c.name.to_uppercase())
                    .collect::<BTreeSet<_>>();
                if !removed.is_empty() {
                    apply(Change::Removed(&removed))?;
                }
            }
        }
        Ok(())
    }

    fn rows(self, t: &mut StructuredTable, span: Range<u32>) -> Result<()> {
        if t.header && self.removed(t.rows.start) {
            return Err(ModelError::InvalidLocation);
        }
        if t.totals && self.removed(t.rows.end - 1) {
            t.totals = false;
        }
        t.rows = span;
        Ok(())
    }

    fn columns(self, sheet: &mut Table, t: &mut StructuredTable, span: Range<u32>) -> Result<()> {
        let old = t.column_range();
        if self.inside(&old) {
            let mut next = t
                .columns
                .iter()
                .map(|col| col.id)
                .max()
                .ok_or(ModelError::InvalidLocation)?;
            let mut used = t
                .columns
                .iter()
                .map(|c| c.name.to_uppercase())
                .collect::<BTreeSet<_>>();
            let mut additions = Vec::new();
            let mut ordinal = 0;
            for col in self.at..self.at + self.count {
                next = next.checked_add(1).ok_or(ModelError::IdExhausted)?;
                let title = loop {
                    ordinal += 1;
                    let name = format!("Column{ordinal}");
                    if used.insert(name.to_uppercase()) {
                        break name;
                    }
                };
                if t.header {
                    sheet
                        .set_value(t.rows.start, col, CellValue::Text(title.clone()))
                        .map_err(error)?;
                }
                additions.push(column(next, title));
            }
            let index = (self.at - old.start) as usize;
            t.columns.splice(index..index, additions);
        } else if self.op == Resize::Delete {
            let first = self.at.saturating_sub(old.start).min(old.len() as u32);
            let end = (self.at + self.count)
                .saturating_sub(old.start)
                .min(old.len() as u32);
            t.columns.drain(first as usize..end as usize);
        }
        t.first_column = span.start;
        Ok(())
    }

    fn templates(
        self,
        source: &Table,
        target: &Table,
        old: &StructuredTable,
        t: &mut StructuredTable,
        formulas: &BTreeSet<(u32, u32)>,
        project: &mut impl FnMut(&str) -> Result<Option<String>>,
    ) -> Result<()> {
        let original = old
            .column_range()
            .zip(&old.columns)
            .map(|(n, c)| (c.id, n))
            .collect::<BTreeMap<_, _>>();
        let first = t.data_rows().start;
        for (i, c) in t.columns.iter_mut().enumerate() {
            let Some(&before) = original.get(&c.id) else {
                continue;
            };
            let column = t.first_column + i as u32;
            if let Some(template) = &mut c.calculated {
                let parsed = parse(template)?;
                let rows = old.data_rows();
                let mut projected = None;
                for &(_, row) in formulas.range((before, rows.start)..(before, rows.end)) {
                    let after = if self.axis == Axis::Columns {
                        row
                    } else if self.removed(row) {
                        continue;
                    } else {
                        self.edge(row)
                    };
                    let Some(formula) = source.formula(row, before) else {
                        continue;
                    };
                    let expected = parsed
                        .shifted(i64::from(row - old.data_rows().start), 0)
                        .map_err(|_| ModelError::InvalidFormula)?;
                    if formula != expected {
                        continue;
                    }
                    let remapped = target
                        .formula(after, column)
                        .ok_or(ModelError::InvalidFormula)?;
                    projected = Some((remapped.to_owned(), after));
                    break;
                }
                let (code, after) = if let Some(sample) = projected {
                    sample
                } else {
                    // Every row may have an exception. Project the template at the first surviving row.
                    let row = if self.axis == Axis::Rows && self.removed(rows.start) {
                        self.at + self.count
                    } else {
                        rows.start
                    };
                    let example = parsed
                        .shifted(i64::from(row - rows.start), 0)
                        .map_err(|_| ModelError::InvalidFormula)?;
                    let after = if self.axis == Axis::Rows {
                        self.edge(row)
                    } else {
                        row
                    };
                    (project(&example)?.unwrap_or(example), after)
                };
                *template = parse(&code)?
                    .shifted(i64::from(first) - i64::from(after), 0)
                    .map_err(|_| ModelError::InvalidFormula)?;
            }
            if let TableTotal::Formula(code) = &mut c.total
                && t.totals
                && let Some(value) = target.formula(t.rows.end - 1, column)
            {
                *code = value.to_owned();
            }
        }
        Ok(())
    }
}

pub(crate) fn resize(
    model: &Model,
    plans: &mut Tables,
    sheet: ObjectId,
    axis: Axis,
    range: Range<u32>,
    op: Resize,
    mut project: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<()> {
    let at = range.start;
    let count = range.end - at;
    let edit = Edit {
        axis,
        at,
        count,
        op,
    };
    let source = table(model, sheet)?;
    if source.structured_tables().is_empty() {
        return Ok(());
    }
    let grid = plans.get_mut(&sheet).ok_or(ModelError::InvalidLocation)?;
    let mut next = Vec::new();
    let mut remaining = LIMIT;
    let mut formulas = BTreeSet::new();
    if source
        .structured_tables()
        .iter()
        .any(|t| t.columns.iter().any(|c| c.calculated.is_some()))
    {
        for (row, column) in source.indexed_cells(CellKind::Formula) {
            remaining = remaining
                .checked_sub(size_of::<(u32, u32)>())
                .ok_or(ModelError::ResourceLimit)?;
            formulas.insert((column, row));
        }
    }
    for old in source.structured_tables() {
        let span = edit.span(old);
        if span.is_empty() {
            continue;
        }
        let mut t = old.clone();
        if span != edit.affected(old) {
            match axis {
                Axis::Rows => edit.rows(&mut t, span)?,
                Axis::Columns => edit.columns(grid, &mut t, span)?,
            }
            edit.templates(source, grid, old, &mut t, &formulas, &mut project)?;
            if axis == Axis::Rows && edit.inside(&old.rows) {
                for i in 0..t.columns.len() {
                    fill(grid, &t, i, at..at + count, &mut remaining, false)?;
                }
            }
        }
        next.push(t);
    }
    grid.set_structured_tables(next).map_err(error)?;
    for original in source.structured_tables() {
        edit.deleted(original, |op| {
            Revision {
                owner: sheet,
                original,
                op,
            }
            .apply(model, plans)
        })?;
    }
    Ok(())
}

pub(crate) fn project_name(
    model: &Model,
    sheet: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
    source: &str,
) -> Result<Option<String>> {
    if op == Resize::Insert {
        return Ok(None);
    }
    let edit = Edit {
        axis,
        at,
        count,
        op,
    };
    let mut result = None;
    for original in table(model, sheet)?.structured_tables() {
        edit.deleted(original, |op| {
            let revision = Revision {
                owner: sheet,
                original,
                op,
            };
            if let Some(text) =
                revision.rewrite(model, result.as_deref().unwrap_or(source), None, None)?
            {
                result = Some(text);
            }
            Ok(())
        })?;
    }
    Ok(result)
}
