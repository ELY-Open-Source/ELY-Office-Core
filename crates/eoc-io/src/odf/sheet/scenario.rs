//! OpenFormula §6.14.10, table 22. Every result has its own substitution formula.
use std::collections::BTreeMap;

use eoc_model::{
    CalculatedValue, CellAddress, CellValue, DateSystem, FormulaKind, FormulaRegion, Model,
    ObjectId, Table,
};
use eoc_table::{
    calculation::DataTable,
    formula::{self, Endpoint, ExpressionKind, Target},
};
use roxmltree::Node;

use super::{
    COLUMN_REPEAT, COLUMNS, Changes, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, axis, cache, cells,
    constraints, extent, matrix, typed,
};
use crate::{Error, Result, sheet::reference};

const FUNCTION: &str = "MULTIPLE.OPERATIONS";
type Coord = (u32, u32);
type Cached = (Coord, CalculatedValue);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Inputs {
    anchor: Coord,
    row: Option<Coord>,
    column: Option<Coord>,
}

#[derive(Clone, Copy)]
pub(super) struct Call {
    inputs: Inputs,
    output: Coord,
}

fn address((r, c): Coord, fixed_row: bool, fixed_column: bool) -> String {
    let raw = reference(r, c);
    let letters = raw.trim_end_matches(|ch: char| ch.is_ascii_digit());
    let x = if fixed_column { "$" } else { "" };
    let y = if fixed_row { "$" } else { "" };
    format!("{x}{letters}{y}{}", r + 1)
}

fn absolute(at: Coord) -> String {
    address(at, true, true)
}

impl Inputs {
    fn formula(self) -> String {
        let row = self.row.map(absolute).unwrap_or_default();
        let column = self.column.map(absolute).unwrap_or_default();
        format!("=TABLE({row},{column})")
    }

    fn template(self, (r, c): Coord) -> Coord {
        let (top, left) = self.anchor;
        (
            if self.column.is_some() { top - 1 } else { r },
            if self.row.is_some() { left - 1 } else { c },
        )
    }
}

impl Call {
    pub(super) fn expression(self) -> String {
        let inputs = self.inputs;
        let (top, left) = inputs.anchor;
        let (r, c) = self.output;
        let template = address(
            inputs.template(self.output),
            inputs.column.is_some(),
            inputs.row.is_some(),
        );
        let mut expression = format!("{FUNCTION}([.{template}]");
        // The left column varies by row and the upper row varies by column.
        if let Some(input) = inputs.column {
            expression.push_str(&format!(
                ";[.{}];[.{}]",
                absolute(input),
                address((r, left - 1), false, true)
            ));
        }
        if let Some(input) = inputs.row {
            expression.push_str(&format!(
                ";[.{}];[.{}]",
                absolute(input),
                address((top - 1, c), true, false)
            ));
        }
        expression.push(')');
        expression
    }
}

// Never publish an unbound TABLE marker or treat an isolated substitution as an ordinary formula.
pub(super) fn reserved(source: &str) -> bool {
    let upper = source.to_ascii_uppercase();
    if !upper.contains(FUNCTION) && !upper.contains("TABLE") {
        return false;
    }
    formula::parse(source).ok().is_none_or(|parsed| {
        parsed.nodes().iter().any(|node| {
            matches!(&node.kind,ExpressionKind::Call{name,..}
            if name.eq_ignore_ascii_case(FUNCTION) || name.eq_ignore_ascii_case("TABLE"))
        })
    })
}

fn parsed(node: Node<'_, '_>) -> Option<formula::Formula> {
    let raw = node.attribute((TABLE, "formula"))?;
    let body = constraints::expression(node, raw)?;
    if !body.to_ascii_uppercase().contains(FUNCTION)
        || body.starts_with('=')
        || body.starts_with("of:=")
    {
        return None;
    }
    let source = formula::from_open_formula(body).ok()?;
    let parsed = formula::parse(&source).ok()?;
    let ExpressionKind::Call { name, arguments } = &parsed.nodes()[parsed.root()].kind else {
        return None;
    };
    if !name.eq_ignore_ascii_case(FUNCTION) || !matches!(arguments.len(), 3 | 5) {
        return None;
    }
    Some(parsed)
}

pub(crate) fn native(node: Node<'_, '_>) -> bool {
    parsed(node).is_some()
}

fn inputs(node: Node<'_, '_>, at: Coord) -> Option<Inputs> {
    let parsed = parsed(node)?;
    let ExpressionKind::Call { arguments, .. } = &parsed.nodes()[parsed.root()].kind else {
        return None;
    };
    let get = |index: usize| {
        let ExpressionKind::Reference(i) = parsed.nodes()[arguments[index]].kind else {
            return None;
        };
        let reference = &parsed.references()[i];
        if reference.workbook.is_some()
            || reference.sheet.is_some()
            || reference.end_sheet.is_some()
        {
            return None;
        }
        let Target::Cells {
            first:
                Endpoint {
                    row: Some(r),
                    column: Some(c),
                    ..
                },
            last: None,
        } = reference.target
        else {
            return None;
        };
        Some((r, c))
    };
    let template = get(0)?;
    let mut left = None;
    let mut top = None;
    for index in (1..arguments.len()).step_by(2) {
        let input = get(index)?;
        let replacement = get(index + 1)?;
        if replacement.0 == at.0 && replacement.1 < at.1 && left.is_none() {
            left = Some((input, replacement.1));
        } else if replacement.1 == at.1 && replacement.0 < at.0 && top.is_none() {
            top = Some((input, replacement.0));
        } else {
            return None;
        }
    }
    let inputs = Inputs {
        anchor: (
            top.map_or(template.0, |(_, r)| r) + 1,
            left.map_or(template.1, |(_, c)| c) + 1,
        ),
        row: top.map(|(cell, _)| cell),
        column: left.map(|(cell, _)| cell),
    };
    (inputs.row != inputs.column
        && at.0 >= inputs.anchor.0
        && at.1 >= inputs.anchor.1
        && inputs.template(at) == template)
        .then_some(inputs)
}

pub(super) fn recognized(cell: Node<'_, '_>, at: Coord) -> bool {
    !matrix::present(cell) && inputs(cell, at).is_some()
}

struct Group {
    inputs: Inputs,
    bottom: u32,
    right: u32,
    members: Vec<(Coord, Option<CalculatedValue>)>,
    safe: bool,
}

impl Group {
    fn region(&self, table: &Table) -> Option<FormulaRegion> {
        let (r, c) = self.inputs.anchor;
        let size = u64::from(self.bottom - r) * u64::from(self.right - c);
        if !self.safe || size != self.members.len() as u64 {
            return None;
        }
        for (y, x) in [self.inputs.row, self.inputs.column].into_iter().flatten() {
            if (r - 1..self.bottom).contains(&y) && (c - 1..self.right).contains(&x)
                || !table.is_anchor(y, x)
                || table
                    .cell(y, x)
                    .is_some_and(|cell| cell.row_span != 1 || cell.column_span != 1)
            {
                return None;
            }
        }
        let area = FormulaRegion {
            rows: r..self.bottom,
            columns: c..self.right,
            kind: FormulaKind::DataTable,
        };
        templates(table, self.inputs, &area).then_some(area)
    }
}

fn templates(table: &Table, inputs: Inputs, area: &FormulaRegion) -> bool {
    let (r, c) = inputs.anchor;
    let len = match (inputs.row, inputs.column) {
        (Some(_), None) => area.rows.len(),
        (None, Some(_)) => area.columns.len(),
        _ => 1,
    };
    (0..len as u32).all(|offset| {
        let (y, x) = inputs.template((r + offset, c + offset));
        table.formula(y, x).is_some_and(|s| !reserved(s))
            && table
                .formula_region(y, x)
                .is_none_or(|group| matches!(group.kind, FormulaKind::Shared { .. }))
    })
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    table: &mut Table,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<Vec<Cached>> {
    if !sheet
        .descendants()
        .filter_map(|cell| cell.attribute((TABLE, "formula")))
        .any(|raw| raw.to_ascii_uppercase().contains(FUNCTION))
    {
        return Ok(Vec::new());
    }
    let mut groups = BTreeMap::<Coord, Group>::new();
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut column = 0;
        for cell in cells(row) {
            let cols = extent(cell, COLUMN_REPEAT, &mut column, COLUMNS)?;
            let at = (rows.start, cols.start);
            let Some(spec) = inputs(cell, at) else {
                continue;
            };
            let group = groups.entry(spec.anchor).or_insert_with(|| Group {
                inputs: spec,
                bottom: 0,
                right: 0,
                members: Vec::new(),
                safe: true,
            });
            if !group.safe {
                continue;
            }
            if spec != group.inputs
                || rows.len() != 1
                || cols.len() != 1
                || matrix::present(cell)
                || table.formula_region(at.0, at.1).is_some()
                || !matrix::safe(cell, true)?
            {
                group.safe = false;
                continue;
            }
            let value = match cache::stored(cell, system) {
                Ok(value) => value,
                Err(Error::Unsupported) => {
                    group.safe = false;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let length = match &value {
                Some(CalculatedValue::Text(s) | CalculatedValue::Error(s)) => s.len(),
                _ => 0,
            };
            let overhead = if group.members.is_empty() {
                size_of::<Group>()
            } else {
                0
            };
            *remaining = remaining
                .checked_sub(overhead + size_of::<Cached>() + size_of::<CellAddress>() + length)
                .ok_or(Error::Limit)?;
            group.members.push((at, value));
            group.bottom = group.bottom.max(rows.end);
            group.right = group.right.max(cols.end);
        }
    }
    let mut regions = table.formula_regions().to_vec();
    let mut results = Vec::new();
    for group in groups.into_values() {
        let Some(region) = group.region(table) else {
            continue;
        };
        for (at, value) in group.members {
            let (r, c) = at;
            if at == group.inputs.anchor {
                let cell = table.cell(r, c).cloned().unwrap_or_default();
                table.set_typed(r, c, cell, CellValue::Formula(group.inputs.formula()))?;
            } else {
                table.set_value(r, c, CellValue::Blank)?;
            }
            if let Some(value) = value {
                results.push((at, value));
            }
        }
        regions.push(region);
    }
    table.set_formula_regions(regions)?;
    Ok(results)
}

pub(super) fn member(table: &Table, r: u32, c: u32) -> bool {
    table
        .formula_region(r, c)
        .is_some_and(|area| area.kind == FormulaKind::DataTable)
}

fn retained(area: &FormulaRegion, before: &Table, after: &Table) -> bool {
    let (r, c) = area.anchor();
    after.formula_region(r, c) == Some(area) && after.formula(r, c) == before.formula(r, c)
}

fn charge(area: &FormulaRegion, remaining: &mut usize) -> Result<()> {
    let size = area
        .rows
        .len()
        .checked_mul(area.columns.len())
        .and_then(|n| {
            n.checked_mul(size_of::<Call>() + size_of::<Coord>() + size_of::<typed::Value>())
        })
        .ok_or(Error::Limit)?;
    *remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
    Ok(())
}

pub(super) fn calls(
    table: &Table,
    source: Option<(&Model, ObjectId)>,
    old: Option<&Table>,
    remaining: &mut usize,
) -> Result<BTreeMap<Coord, Call>> {
    let mut formulas = BTreeMap::new();
    for area in table
        .formula_regions()
        .iter()
        .filter(|region| region.kind == FormulaKind::DataTable)
    {
        let (model, id) = source.ok_or(Error::Unrepresentable)?;
        let spec =
            DataTable::from_sheet(model, area.range(id)).map_err(|_| Error::Unrepresentable)?;
        let coord = |cell: CellAddress| (cell.row, cell.column);
        let inputs = Inputs {
            anchor: area.anchor(),
            row: spec.row_input.map(coord),
            column: spec.column_input.map(coord),
        };
        if !templates(table, inputs, area) {
            return Err(Error::Unrepresentable);
        }
        if old.is_some_and(|before| retained(area, table, before)) {
            continue;
        }
        charge(area, remaining)?;
        for r in area.rows.clone() {
            for c in area.columns.clone() {
                let output = (r, c);
                formulas.insert(output, Call { inputs, output });
            }
        }
    }
    Ok(formulas)
}

pub(super) fn patch(
    old: &Table,
    table: &Table,
    source: (&Model, ObjectId),
    changes: &mut Changes<'_>,
    remaining: &mut usize,
) -> Result<()> {
    for area in old
        .formula_regions()
        .iter()
        .filter(|region| region.kind == FormulaKind::DataTable)
    {
        if retained(area, old, table) {
            continue;
        }
        charge(area, remaining)?;
        for r in area.rows.clone() {
            for c in area.columns.clone() {
                changes.entry(r).or_default().entry(c).or_insert(None);
            }
        }
    }
    for ((r, c), formula) in calls(table, Some(source), Some(old), remaining)? {
        changes
            .entry(r)
            .or_default()
            .insert(c, Some(typed::Value::trial(formula, None)));
    }
    Ok(())
}
