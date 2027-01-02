use std::borrow::Cow;
use std::collections::HashSet;

use eoc_model::{DefinedName, WORKSHEET_COLUMNS, WORKSHEET_ROWS};

use super::{
    Binary, CellAddress, CellRange, Engine, EvalError, Expr, Formula, MAX_SOURCE, MAX_WORK, Model,
    ModelError, Object, ObjectId, Operand, Result, Shape, Unary, Value, single, start, table,
};
use crate::formula::{self, Reference, Target};

pub(super) enum Load {
    Done(Operand),
    Name {
        sheet: ObjectId,
        name: String,
        formula: Formula,
    },
}

fn definition<'a>(
    model: &'a Model,
    local: ObjectId,
    reference: &Reference,
) -> Option<(ObjectId, &'a DefinedName)> {
    if reference.workbook.is_some() || reference.end_sheet.is_some() {
        return None;
    }
    let Target::Name(name) = &reference.target else {
        return None;
    };
    let sheet = match &reference.sheet {
        Some(title) => model.sheet_by_name(title)?,
        None => local,
    };
    entry(model, sheet, name).map(|n| (sheet, n))
}

fn entry<'a>(model: &'a Model, sheet: ObjectId, name: &str) -> Option<&'a DefinedName> {
    model
        .defined_name(Some(sheet), name)
        .or_else(|| model.defined_name(None, name))
}

/// Traverse definitions iteratively. A graph too large to verify must never be treated as stable.
pub fn volatile(formula: &Formula, at: CellAddress, model: &Model) -> bool {
    let mut stack = vec![(at.table, Cow::Borrowed(formula))];
    let mut seen = HashSet::new();
    let mut remaining = MAX_SOURCE;
    let mut nodes = MAX_WORK;
    while let Some((sheet, tree)) = stack.pop() {
        let Some(left) = nodes.checked_sub(tree.nodes().len()) else {
            return true;
        };
        nodes = left;
        if tree.nodes().iter().any(|expr| {
            let name = match &expr.kind {
                Expr::Call { name, .. } => super::call::function(name),
                Expr::Reference(index) => {
                    match super::execute::callees::stored(tree.as_ref(), *index) {
                        Some(name) => name,
                        None => return false,
                    }
                }
                _ => return false,
            };
            match name.as_str() {
                "NOW" | "TODAY" | "RAND" | "OFFSET" | "INDIRECT" => true,
                name => super::signature(name).is_some_and(|row| row.volatile),
            }
        }) {
            return true;
        }
        let references = tree
            .references()
            .iter()
            .filter_map(|target| definition(model, sheet, target));
        let calls = tree.nodes().iter().filter_map(|node| {
            let Expr::Call { name, .. } = &node.kind else {
                return None;
            };
            entry(model, sheet, name).map(|f| (sheet, f))
        });
        for (owner, name) in references.chain(calls) {
            if !seen.insert((owner, name.name.as_str())) {
                continue;
            }
            let Some(left) = remaining.checked_sub(name.formula.len()) else {
                return true;
            };
            remaining = left;
            let Ok(parsed) = formula::parse(&name.formula) else {
                return true;
            };
            stack.push((owner, Cow::Owned(parsed)));
        }
    }
    false
}

impl Engine<'_> {
    pub(super) fn defines(&self, sheet: ObjectId, name: &str) -> bool {
        entry(self.model, sheet, name).is_some()
    }

    pub(super) fn named_call(&mut self, sheet: ObjectId, name: &str) -> Result<Option<Load>> {
        entry(self.model, sheet, name)
            .map(|item| self.load_name(sheet, item))
            .transpose()
    }

    fn load_name(&mut self, sheet: ObjectId, name: &DefinedName) -> Result<Load> {
        self.source = self
            .source
            .checked_sub(name.formula.len())
            .ok_or(EvalError::Limit)?;
        let formula = formula::parse(&name.formula).map_err(|_| ModelError::InvalidFormula)?;
        Ok(Load::Name {
            sheet,
            name: name.name.clone(),
            formula,
        })
    }

    fn external_reference(&mut self, reference: &Reference, index: &str) -> Result<Load> {
        let invalid = || Load::Done(Operand::error("#REF!"));
        let missing = || EvalError::Unsupported("[]".to_owned());
        let Some(first) = &reference.sheet else {
            return Ok(invalid());
        };
        let sheets = self
            .snapshot
            .and_then(|s| s.linked_sheets(index))
            .ok_or_else(missing)?;
        self.steps(sheets.len())?;
        let find = |name: &str| {
            let upper = name.to_uppercase();
            sheets.iter().position(|s| s.name.to_uppercase() == upper)
        };
        let Some(a) = find(first) else {
            return Ok(invalid());
        };
        let Some(b) = find(reference.end_sheet.as_ref().unwrap_or(first)) else {
            return Ok(invalid());
        };
        let mut areas = Vec::new();
        for sheet in &sheets[a.min(b)..=a.max(b)] {
            let t = sheet.values.as_ref().ok_or_else(missing)?;
            let Some(area) = reference.range(sheet.id) else {
                return Ok(invalid());
            };
            if !area.fits(t) {
                return Ok(invalid());
            }
            self.linked.insert(sheet.id, t);
            areas.push(area);
        }
        Ok(Load::Done(Operand::Areas(areas)))
    }

    pub(super) fn resolve(
        &mut self,
        reference: &Reference,
        local: ObjectId,
        indirect: bool,
    ) -> Result<Load> {
        let invalid = || Load::Done(Operand::error("#REF!"));
        if let Some(index) = &reference.workbook {
            if indirect && self.model.workbook_link(index).is_none() {
                return Ok(invalid());
            }
            return self.external_reference(reference, index);
        }
        let first = match &reference.sheet {
            Some(s) => match self.model.sheet_by_name(s) {
                Some(id) => id,
                None => return Ok(invalid()),
            },
            None => local,
        };
        let at = CellAddress {
            table: first,
            ..self.at
        };
        match &reference.target {
            Target::Name(_) => {
                let Some((sheet, name)) = definition(self.model, first, reference) else {
                    if let Some(area) = reference.structured_range(self.model, at) {
                        return Ok(Load::Done(Operand::area(area)));
                    }
                    return Ok(if indirect {
                        invalid()
                    } else {
                        Load::Done(Operand::error("#NAME?"))
                    });
                };
                return self.load_name(sheet, name);
            }
            Target::Structured(s) => {
                self.steps(self.model.order().len())?;
                let Some((sheet, table)) = reference.structured_source(self.model, at) else {
                    return Ok(if indirect || s.table.is_none() {
                        invalid()
                    } else {
                        Load::Done(Operand::error("#NAME?"))
                    });
                };
                let Some(area) = s.area(table, sheet, Some(self.at), reference.taken) else {
                    if s.items == [formula::Item::ThisRow] && !table.data_rows().contains(&at.row) {
                        return Ok(Load::Done(Operand::error("#VALUE!")));
                    }
                    return Ok(invalid());
                };
                return Ok(Load::Done(Operand::area(area)));
            }
            Target::Cells { .. } => {}
        }
        let mut ranges = Vec::new();
        if let Some(title) = &reference.end_sheet {
            let Some(last) = self.model.sheet_by_name(title) else {
                return Ok(invalid());
            };
            self.steps(self.model.order().len())?;
            let order = self.model.order();
            let index = |id| order.iter().position(|&key| key == id);
            let (Some(a), Some(b)) = (index(first), index(last)) else {
                return Ok(invalid());
            };
            for &id in &order[a.min(b)..=a.max(b)] {
                if self.model.sheet(id).is_some() {
                    let Some(area) = reference.range(id) else {
                        return Ok(invalid());
                    };
                    ranges.push(area);
                }
            }
        } else if let Some(area) = reference.range(first) {
            ranges.push(area);
        }
        if ranges.is_empty() {
            return Ok(invalid());
        }
        for &area in &ranges {
            if !area.fits(table(self.model, area.table)?) {
                return Ok(invalid());
            }
        }
        Ok(Load::Done(Operand::Areas(ranges)))
    }

    pub(super) fn implicit(&self, input: Operand) -> Operand {
        match input {
            Operand::Array(mut grid) => Operand::Scalar(grid.values.remove(0)),
            Operand::Areas(areas) => {
                let mut found = None;
                for area in areas {
                    let mut point = start(area);
                    if !Shape::of(area).single() {
                        if area.row_count == 1
                            && (area.first_column..area.first_column + area.column_count)
                                .contains(&self.at.column)
                        {
                            point.column = self.at.column;
                        } else if area.column_count == 1
                            && (area.first_row..area.first_row + area.row_count)
                                .contains(&self.at.row)
                        {
                            point.row = self.at.row;
                        } else {
                            continue;
                        }
                    }
                    if found.replace(point).is_some() {
                        return Operand::error("#VALUE!");
                    }
                }
                found.map_or_else(
                    || Operand::error("#VALUE!"),
                    |point| Operand::area(single(point)),
                )
            }
            other => other,
        }
    }

    pub(super) fn spilled(&mut self, input: Operand) -> Result<Operand> {
        let Operand::Areas(areas) = input else {
            return Ok(match input {
                Operand::Scalar(Value::Error(_)) => input,
                _ => Operand::error("#REF!"),
            });
        };
        let [area] = areas.as_slice() else {
            return Ok(Operand::error("#REF!"));
        };
        if !Shape::of(*area).single() {
            return Ok(Operand::error("#REF!"));
        }
        let anchor = start(*area);
        self.dependency(*area)?;
        let value = self.value(anchor)?;
        self.probed.insert(anchor, value);
        let Some(span) = (self.spill)(anchor) else {
            // Excel reads a formula that does not spill, or cannot, as its own cell.
            let formula = matches!(self.model.object(anchor.table), Ok(Object::Table(sheet))
                if sheet.formula(anchor.row, anchor.column).is_some());
            return Ok(if formula {
                Operand::area(*area)
            } else {
                Operand::error("#REF!")
            });
        };
        if start(span) != anchor || !span.fits(table(self.model, anchor.table)?) {
            return Ok(Operand::error("#REF!"));
        }
        Ok(Operand::area(span))
    }

    pub(super) fn combine(&mut self, op: Binary, left: Operand, right: Operand) -> Result<Operand> {
        if matches!(left, Operand::Scalar(Value::Error(_))) {
            return Ok(left);
        }
        if matches!(right, Operand::Scalar(Value::Error(_))) {
            return Ok(right);
        }
        let (Operand::Areas(mut a), Operand::Areas(mut b)) = (left, right) else {
            return Ok(Operand::error("#VALUE!"));
        };
        if op == Binary::Union {
            self.steps(b.len())?;
            a.append(&mut b);
            return Ok(Operand::Areas(a));
        }
        if op == Binary::Range && (a.len() != 1 || b.len() != 1 || a[0].table != b[0].table) {
            return Ok(Operand::error("#REF!"));
        }
        let mut result = Vec::new();
        self.steps(a.len().checked_mul(b.len()).ok_or(EvalError::Limit)?)?;
        for x in a {
            for &y in &b {
                if x.table != y.table {
                    continue;
                }
                let axis = |i: u32, n: u32, j: u32, m: u32| {
                    let (first, end) = if op == Binary::Intersection {
                        (i.max(j), (i + n).min(j + m))
                    } else {
                        (i.min(j), (i + n).max(j + m))
                    };
                    (first, end.saturating_sub(first))
                };
                let (first_row, row_count) =
                    axis(x.first_row, x.row_count, y.first_row, y.row_count);
                let (first_column, column_count) = axis(
                    x.first_column,
                    x.column_count,
                    y.first_column,
                    y.column_count,
                );
                if row_count != 0 && column_count != 0 {
                    result.push(CellRange {
                        table: x.table,
                        first_row,
                        row_count,
                        first_column,
                        column_count,
                    });
                }
            }
        }
        Ok(if result.is_empty() {
            Operand::error("#NULL!")
        } else {
            Operand::Areas(result)
        })
    }

    pub(super) fn indirect(&mut self, text: &str, a1: bool, owner: ObjectId) -> Result<Load> {
        let invalid = || Load::Done(Operand::error("#REF!"));
        if text.starts_with(['=', ' ']) || text.is_empty() {
            return Ok(invalid());
        }
        self.source = self
            .source
            .checked_sub(text.len())
            .ok_or(EvalError::Limit)?;
        if !a1 {
            let Some(area) = r1c1(text, self.at, owner, self.model) else {
                return Ok(invalid());
            };
            if !area.fits(table(self.model, area.table)?) {
                return Ok(invalid());
            }
            return Ok(Load::Done(Operand::area(area)));
        }
        let Ok(tree) = formula::parse(text) else {
            return Ok(invalid());
        };
        let kind = &tree.nodes()[tree.root()].kind;
        let spill = matches!(
            kind,
            Expr::Unary {
                operator: Unary::Spill,
                ..
            }
        );
        let reference = match kind {
            Expr::Unary {
                operator: Unary::Spill,
                operand,
            } => &tree.nodes()[*operand].kind,
            other => other,
        };
        let Expr::Reference(id) = reference else {
            return Ok(invalid());
        };
        let reference = &tree.references()[*id];
        // Excel does not reach several sheets through a text.
        if reference.end_sheet.is_some() {
            return Ok(invalid());
        }
        let loaded = self.resolve(reference, owner, true)?;
        if spill {
            let Load::Done(input) = loaded else {
                return Ok(invalid());
            };
            return Ok(Load::Done(self.spilled(input)?));
        }
        Ok(loaded)
    }
}

fn r1c1(text: &str, at: CellAddress, sheet: ObjectId, model: &Model) -> Option<CellRange> {
    let (sheet, body) = if let Some((prefix, body)) = text.rsplit_once('!') {
        let marker = formula::parse(&format!("{prefix}!A1")).ok()?;
        let [reference] = marker.references() else {
            return None;
        };
        if reference.workbook.is_some()
            || reference.end_sheet.is_some()
            || !matches!(&marker.nodes()[marker.root()].kind, Expr::Reference(_))
        {
            return None;
        }
        (model.sheet_by_name(reference.sheet.as_deref()?)?, body)
    } else {
        (sheet, text)
    };
    let axis = |s: &str, origin: u32| -> Option<u32> {
        if s.is_empty() {
            Some(origin)
        } else if let Some(delta) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            origin.checked_add_signed(delta.parse::<i32>().ok()?)
        } else {
            s.parse::<u32>().ok()?.checked_sub(1)
        }
    };
    let cell = |s: &str| {
        let (row, col) = s.strip_prefix(['r', 'R'])?.split_once(['c', 'C'])?;
        Some((axis(row, at.row)?, axis(col, at.column)?))
    };
    // R2 is a whole row and C2 a whole column.
    let line = |s: &str, letters: [char; 2], origin| {
        let rest = s.strip_prefix(letters)?;
        (!rest.contains(['r', 'R', 'c', 'C'])).then(|| axis(rest, origin))?
    };
    let (a, b) = body.split_once(':').unwrap_or((body, body));
    let whole = |first: u32, last: u32, rows: bool| {
        let (from, count) = (first.min(last), first.abs_diff(last) + 1);
        CellRange {
            table: sheet,
            first_row: if rows { from } else { 0 },
            first_column: if rows { 0 } else { from },
            row_count: if rows { count } else { WORKSHEET_ROWS },
            column_count: if rows { WORKSHEET_COLUMNS } else { count },
        }
    };
    let rows = ['r', 'R'];
    if let (Some(first), Some(last)) = (line(a, rows, at.row), line(b, rows, at.row)) {
        return Some(whole(first, last, true));
    }
    let columns = ['c', 'C'];
    if let (Some(first), Some(last)) = (line(a, columns, at.column), line(b, columns, at.column)) {
        return Some(whole(first, last, false));
    }
    let ((r, c), (y, x)) = (cell(a)?, cell(b)?);
    Some(CellRange {
        table: sheet,
        first_row: r.min(y),
        first_column: c.min(x),
        row_count: r.abs_diff(y).checked_add(1)?,
        column_count: c.abs_diff(x).checked_add(1)?,
    })
}
