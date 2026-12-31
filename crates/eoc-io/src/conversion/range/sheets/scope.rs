use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, FormulaKind, Model, Object, ObjectId, RuleKind,
    SheetRule, Snapshot, StructuredTable, Table, TableTotal,
};
use eoc_table::calculation::DataTable;
use eoc_table::formula::{ExpressionKind, Formula, Reference, Target, parse, shift};

use super::SheetDependencyKind::{self as Kind, *};
use crate::{Error, Result};

const MAX_AREAS: usize = 4096;

type Key = (ObjectId, u32, u32, u32, u32);

pub(super) fn rows(range: CellRange) -> Range<u32> {
    range.first_row..range.first_row + range.row_count
}

pub(super) fn columns(range: CellRange) -> Range<u32> {
    range.first_column..range.first_column + range.column_count
}

pub(super) fn area(table: ObjectId, rows: Range<u32>, columns: Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

pub(super) fn single(at: CellAddress) -> CellRange {
    area(at.table, at.row..at.row + 1, at.column..at.column + 1)
}

pub(super) fn overlap(a: &Range<u32>, b: &Range<u32>) -> Option<Range<u32>> {
    let both = a.start.max(b.start)..a.end.min(b.end);
    (!both.is_empty()).then_some(both)
}

pub(super) fn common(a: CellRange, b: CellRange) -> Option<CellRange> {
    if a.table != b.table {
        return None;
    }
    let r = overlap(&rows(a), &rows(b))?;
    Some(area(a.table, r, overlap(&columns(a), &columns(b))?))
}

fn subtract(from: CellRange, hole: CellRange, out: &mut Vec<CellRange>) {
    let Some(cut) = common(from, hole) else {
        out.push(from);
        return;
    };
    let (r, c, cr, cc) = (rows(from), columns(from), rows(cut), columns(cut));
    for (rs, cs) in [
        (r.start..cr.start, c.clone()),
        (cr.end..r.end, c.clone()),
        (cr.clone(), c.start..cc.start),
        (cr, cc.end..c.end),
    ] {
        if !rs.is_empty() && !cs.is_empty() {
            out.push(area(from.table, rs, cs));
        }
    }
}

pub(super) fn sheet(model: &Model, id: ObjectId) -> Result<&Table> {
    match model.object(id)? {
        Object::Table(table) if model.sheet(id).is_some() => Ok(table),
        _ => Err(Error::InvalidRange),
    }
}

pub(super) fn clip(model: &Model, range: CellRange) -> Result<Option<CellRange>> {
    let table = sheet(model, range.table)?;
    Ok(common(
        range,
        area(range.table, 0..table.rows(), 0..table.columns()),
    ))
}

pub(super) struct Scope<'a> {
    pub snapshot: &'a Snapshot,
    pub model: &'a Model,
    pub areas: Vec<CellRange>,
    pub hidden: bool,
    pub widened: bool,
    pub open: bool,
    pub stale: &'a BTreeSet<CellAddress>,
    names: Vec<(ObjectId, &'a str)>,
    checked: RefCell<BTreeMap<Key, bool>>,
}

impl<'a> Scope<'a> {
    pub fn new(
        snapshot: &'a Snapshot,
        stale: &'a BTreeSet<CellAddress>,
        open: bool,
        hidden: bool,
        widened: bool,
    ) -> Self {
        let model = snapshot.model();
        Self {
            snapshot,
            model,
            areas: Vec::new(),
            hidden,
            widened,
            open,
            stale,
            names: model
                .order()
                .iter()
                .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
                .collect(),
            checked: RefCell::default(),
        }
    }

    pub fn outside(&self, range: CellRange) -> Vec<CellRange> {
        let mut left = vec![range];
        for &hole in self.areas.iter().filter(|a| a.table == range.table) {
            let mut next = Vec::new();
            for piece in left {
                subtract(piece, hole, &mut next);
            }
            left = next;
            if left.is_empty() {
                break;
            }
        }
        left
    }

    pub fn add(&mut self, range: CellRange) -> Result<Vec<CellRange>> {
        let added = self.outside(range);
        for &piece in &added {
            let joined = self.areas.iter_mut().find(|a| {
                a.table == piece.table
                    && (columns(**a) == columns(piece)
                        && (rows(**a).end == piece.first_row || rows(piece).end == a.first_row)
                        || rows(**a) == rows(piece)
                            && (columns(**a).end == piece.first_column
                                || columns(piece).end == a.first_column))
            });
            if let Some(a) = joined {
                let r = a.first_row.min(piece.first_row)..rows(*a).end.max(rows(piece).end);
                let c =
                    a.first_column.min(piece.first_column)..columns(*a).end.max(columns(piece).end);
                *a = area(piece.table, r, c);
            } else {
                if self.areas.len() == MAX_AREAS {
                    return Err(Error::Limit);
                }
                self.areas.push(piece);
            }
        }
        if !added.is_empty() {
            self.checked.borrow_mut().clear();
        }
        Ok(added)
    }

    pub fn includes(&self, id: ObjectId) -> bool {
        self.areas.iter().any(|a| a.table == id)
    }

    pub fn dropped(&self, table: &Table, row: u32, column: u32) -> bool {
        !self.hidden
            && table
                .grid()
                .is_some_and(|g| g.rows.is_hidden(row) || g.columns.is_hidden(column))
    }

    pub fn keeps(&self, at: CellAddress) -> Result<bool> {
        let table = sheet(self.model, at.table)?;
        Ok(self.areas.iter().any(|&a| common(a, single(at)).is_some())
            && !self.dropped(table, at.row, at.column))
    }

    /// True when every value the range can read is written to the copy.
    pub fn holds(&self, range: CellRange) -> Result<bool> {
        if !self.includes(range.table) {
            return Ok(false);
        }
        let Some(range) = clip(self.model, range)? else {
            return Ok(false);
        };
        let key = (
            range.table,
            range.first_row,
            range.first_column,
            range.row_count,
            range.column_count,
        );
        if let Some(&known) = self.checked.borrow().get(&key) {
            return Ok(known);
        }
        let table = sheet(self.model, range.table)?;
        let missing = self.outside(range);
        let mut held = missing.iter().all(|&p| {
            table.occupied(rows(p), columns(p)).next().is_none()
                && self.snapshot.spills().all(|(_, s)| common(s, p).is_none())
        });
        if held && !self.hidden && table.grid().is_some_and(hides) {
            held = table
                .occupied(rows(range), columns(range))
                .all(|(r, c)| !self.dropped(table, r, c));
        }
        self.checked.borrow_mut().insert(key, held);
        Ok(held)
    }

    /// True when the range itself, including blank cells, is part of the copy.
    pub fn whole(&self, range: CellRange) -> Result<bool> {
        Ok(self.outside(range).is_empty() && self.holds(range)?)
    }

    pub fn shown(&self, at: CellAddress) -> Option<&'a CalculatedValue> {
        if let Some(value) = self.snapshot.confirmed_result(at) {
            return Some(value);
        }
        if self.stale.contains(&at) || self.snapshot.result(at).is_some() {
            return None;
        }
        self.model.formula_cache(at)
    }

    pub fn accepts(&self, kind: &Kind) -> Result<bool> {
        Ok(self.widened
            && match kind {
                DefinedName(_) | MaskedValue => true,
                PivotCache(source) => self.whole(*source)?,
                _ => false,
            })
    }

    fn need(&self, range: CellRange, out: &mut Vec<Kind>) -> Result<()> {
        if !self.holds(range)? {
            out.push(Input(range));
        }
        Ok(())
    }

    fn name(
        &self,
        at: CellAddress,
        reference: &Reference,
        name: &str,
        used: &mut BTreeSet<(Option<ObjectId>, String)>,
        out: &mut Vec<Kind>,
    ) -> Result<()> {
        let owner = match &reference.sheet {
            Some(title) => match self.model.sheet_by_name(title) {
                Some(id) => id,
                None => {
                    out.push(Unresolved);
                    return Ok(());
                }
            },
            None => at.table,
        };
        // An unknown name is a LET or LAMBDA parameter, or already evaluates to #NAME?.
        let Some(entry) = self.model.resolve_name(owner, name)? else {
            return Ok(());
        };
        if entry.sheet.is_some_and(|id| !self.includes(id)) {
            out.push(Unresolved);
        }
        if !used.insert((entry.sheet, entry.name.to_uppercase())) {
            return Ok(());
        }
        if !parse(&entry.formula).is_ok_and(|f| plain(&f)) {
            out.push(DefinedName(entry.name.clone()));
        }
        let site = CellAddress {
            table: entry.sheet.unwrap_or(at.table),
            ..at
        };
        self.formula(site, &entry.formula, (1, 1), used, out)
    }

    /// Reach is the size of a range that applies the formula at each of its cells.
    pub fn formula(
        &self,
        at: CellAddress,
        source: &str,
        reach: (u32, u32),
        used: &mut BTreeSet<(Option<ObjectId>, String)>,
        out: &mut Vec<Kind>,
    ) -> Result<()> {
        let Ok(formula) = parse(source) else {
            out.push(Unresolved);
            return Ok(());
        };
        if formula.nodes().iter().any(|node| {
            matches!(&node.kind, ExpressionKind::Call { name, .. }
                if matches!(name.rsplit('.').next().unwrap_or(name).to_ascii_uppercase().as_str(),
                    "INDIRECT" | "OFFSET" | "GETPIVOTDATA" | "RTD" | "DDE" | "WEBSERVICE"))
        }) {
            out.push(Unresolved);
        }
        for reference in formula.references() {
            if let Some(book) = &reference.workbook {
                out.push(ExternalWorkbook(book.clone()));
                continue;
            }
            match &reference.target {
                Target::Cells { first, last } => {
                    let Ok(ranges) = reference.jump(at.table, &self.names) else {
                        out.push(Unresolved);
                        continue;
                    };
                    let last = last.unwrap_or(*first);
                    for mut range in ranges {
                        if !(first.absolute_row && last.absolute_row) {
                            range.row_count = range.row_count.saturating_add(reach.0 - 1);
                        }
                        if !(first.absolute_column && last.absolute_column) {
                            range.column_count = range.column_count.saturating_add(reach.1 - 1);
                        }
                        range.row_count = range.row_count.min(u32::MAX - range.first_row);
                        range.column_count = range.column_count.min(u32::MAX - range.first_column);
                        self.need(range, out)?;
                    }
                }
                target => {
                    if let Some(range) = reference.structured_range(self.model, at) {
                        self.need(range, out)?;
                        let owner = sheet(self.model, range.table)?
                            .structured_at(range.first_row, range.first_column)
                            .ok_or(Error::InvalidRange)?
                            .range(range.table);
                        if !self.whole(owner)? {
                            out.push(Input(owner));
                        } else if self.open {
                            out.push(StructuredArea);
                        }
                    } else if let Target::Name(name) = target {
                        self.name(at, reference, name, used, out)?;
                    } else {
                        out.push(Unresolved);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn blocked(&self, kinds: &[Kind]) -> Result<bool> {
        for kind in kinds {
            if !self.accepts(kind)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn region(&self, range: CellRange, kind: &FormulaKind, out: &mut Vec<Kind>) -> Result<()> {
        if !self.whole(range)? {
            out.push(FormulaRegion);
        }
        if *kind == FormulaKind::DataTable {
            let data =
                DataTable::from_sheet(self.model, range).map_err(|_| Error::Unrepresentable)?;
            for input in [data.row_input, data.column_input].into_iter().flatten() {
                self.need(single(input), out)?;
            }
            let r = rows(range);
            let c = columns(range);
            self.need(
                area(range.table, r.start - 1..r.end, c.start - 1..c.end),
                out,
            )?;
        }
        Ok(())
    }

    pub fn structured(&self, id: ObjectId, table: &StructuredTable) -> Result<Vec<Kind>> {
        let mut out = Vec::new();
        if self.open || !self.whole(table.range(id))? {
            out.push(StructuredArea);
        }
        let mut used = BTreeSet::new();
        for (column, spec) in table.column_range().zip(&table.columns) {
            let total = match &spec.total {
                TableTotal::Formula(source) => Some((table.rows.end - 1, source)),
                _ => None,
            };
            let first = spec
                .calculated
                .as_ref()
                .map(|s| (table.data_rows().start, s));
            for (row, source) in first.into_iter().chain(total) {
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                self.formula(at, source, (1, 1), &mut used, &mut out)?;
            }
        }
        Ok(out)
    }

    /// The selected part of a rule, with formulas moved to its own top-left cell.
    pub fn rule(&self, rule: &SheetRule, part: CellRange) -> Result<(Vec<String>, Vec<Kind>)> {
        let mut out = Vec::new();
        if rule.kind == RuleKind::ConditionalFormat && !self.whole(rule.range)? {
            out.push(Rule(rule.kind));
        }
        let mut formulas = Vec::new();
        let at = CellAddress {
            table: part.table,
            row: part.first_row,
            column: part.first_column,
        };
        for source in &rule.formulas {
            let moved = shift(
                source,
                i64::from(part.first_row - rule.range.first_row),
                i64::from(part.first_column - rule.range.first_column),
            )
            .map_err(|_| Error::Unrepresentable)?;
            self.formula(
                at,
                &moved,
                (part.row_count, part.column_count),
                &mut BTreeSet::new(),
                &mut out,
            )?;
            formulas.push(moved);
        }
        if !out.is_empty() && !out.contains(&Rule(rule.kind)) {
            out.push(Rule(rule.kind));
        }
        Ok((formulas, out))
    }
}

fn hides(grid: &eoc_model::WorksheetGrid) -> bool {
    [&grid.rows, &grid.columns].into_iter().any(|t| {
        t.hidden().next().is_some()
            || t.filtered().next().is_some()
            || t.groups().any(|(_, collapsed)| collapsed)
    })
}

// Only a fixed area adds nothing beyond the cells it points at.
fn plain(formula: &Formula) -> bool {
    let mut root = formula.root();
    while let ExpressionKind::Group(inner) = formula.nodes()[root].kind {
        root = inner;
    }
    matches!(formula.nodes()[root].kind, ExpressionKind::Reference(index)
    if matches!(formula.references()[index].target, Target::Cells { first, last }
        if [first, last.unwrap_or(first)].iter().all(|p| {
            (p.row.is_none() || p.absolute_row) && (p.column.is_none() || p.absolute_column)
        })))
}
