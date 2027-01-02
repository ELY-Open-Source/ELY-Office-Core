use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{CellRange, FormulaKind, FormulaRegion, Table};
use roxmltree::Node;

use super::{cells, child, root, rows_from, typed, update::reference};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{self, Edits};
use crate::{Error, Result};

fn retained(group: &FormulaRegion, old: &Table, new: &Table) -> bool {
    let (r, c) = group.anchor();
    old.formula_region(r, c) == Some(group)
        && new.formula_region(r, c) == Some(group)
        && match &group.kind {
            FormulaKind::Shared { members, .. } => members
                .iter()
                .all(|&(r, c)| old.formula(r, c) == new.formula(r, c)),
            _ => old.formula(r, c) == new.formula(r, c),
        }
}

/// The sheet without the marks of volatile arrays. Excel writes them again after its own calculation.
pub(super) fn unmarked<'a>(source: &'a str, ns: &str, table: &Table) -> Result<Cow<'a, str>> {
    let groups = table
        .formula_regions()
        .iter()
        .filter(|g| matches!(g.kind, FormulaKind::Array | FormulaKind::Dynamic))
        .map(|g| g.rows.clone())
        .collect::<Vec<_>>();
    if groups.is_empty() || !source.contains("ca=") {
        return Ok(Cow::Borrowed(source));
    }
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let mut edits = Edits::default();
    body.edit(sheet, &mut edits, crosses(&groups), |block, edits| {
        let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut next = block.first;
        for item in rows_from(data, block.first) {
            let (r, row) = item?;
            next = r + 1;
            for item in cells(row, r) {
                let (_, cell) = item?;
                if let Some(mark) = child(cell, "f")?.filter(|f| super::spill_mark(*f)) {
                    edits.replace(mark.range(), String::new());
                }
            }
        }
        Ok(next)
    })?;
    edits.apply(source).map(Cow::Owned)
}

pub(super) fn dissolve<'a>(
    source: &'a str,
    ns: &str,
    old: &Table,
    new: &Table,
) -> Result<Cow<'a, str>> {
    let removed = old
        .formula_regions()
        .iter()
        .filter(|g| !retained(g, old, new))
        .map(FormulaRegion::anchor)
        .collect::<BTreeSet<_>>();
    if removed.is_empty() {
        return Ok(Cow::Borrowed(source));
    }
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let mut edits = Edits::default();
    let groups = old
        .formula_regions()
        .iter()
        .filter(|g| removed.contains(&g.anchor()))
        .map(|g| g.rows.clone())
        .collect::<Vec<_>>();
    body.edit(sheet, &mut edits, crosses(&groups), |block, edits| {
        let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut next = block.first;
        for item in rows_from(data, block.first) {
            let (r, row) = item?;
            next = r + 1;
            for item in cells(row, r) {
                let (c, cell) = item?;
                let Some(group) = old.formula_region(r, c) else {
                    continue;
                };
                if !removed.contains(&group.anchor()) {
                    continue;
                }
                let shared = matches!(group.kind, FormulaKind::Shared { .. });
                if let Some(f) = child(cell, "f")? {
                    let source = old.formula(r, c).ok_or(Error::Unrepresentable)?;
                    let body = typed::formula_xml(source)?;
                    let space = xml::space(&body);
                    edits.replace(f.range(), format!(r#"<f xmlns="{ns}"{space}>{body}</f>"#));
                    if group.kind == FormulaKind::Dynamic {
                        let cm = xml::unqualified(cell, "cm").ok_or(Error::Unrepresentable)?;
                        edits.replace(cm.range(), String::new());
                    }
                }
                if !shared || old.formula(r, c) != new.formula(r, c) {
                    clear_cache(cell, edits)?;
                }
            }
        }
        Ok(next)
    })?;
    edits.apply(source).map(Cow::Owned)
}

fn crosses(groups: &[Range<u32>]) -> impl Fn(Range<u32>) -> bool + '_ {
    move |block| {
        groups
            .iter()
            .any(|rows| rows.start < block.end && block.start < rows.end)
    }
}

pub(super) fn clear_cache(cell: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    if let Some(value) = child(cell, "v")? {
        if !super::strings::plain_value(value) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(value.range(), String::new());
    }
    if let Some(rich) = xml::unqualified(cell, "vm") {
        edits.replace(rich.range(), String::new());
    }
    if let Some(t) = xml::unqualified(cell, "t")
        && t.value() != "n"
    {
        edits.replace(t.range_value(), "n".into());
    }
    Ok(())
}

pub(super) fn matches_group(table: &Table, r: u32, c: u32, formula: Node<'_, '_>) -> bool {
    let Some(group) = table.formula_region(r, c) else {
        return false;
    };
    match &group.kind {
        FormulaKind::Shared { index, master, .. } if *master != (r, c) => {
            formula.attribute("t") == Some("shared")
                && formula.attribute("si").and_then(|s| s.parse::<u32>().ok()) == Some(*index)
        }
        FormulaKind::DataTable => {
            formula.attribute("t") == Some("dataTable") && group.anchor() == (r, c)
        }
        _ => false,
    }
}

pub(super) fn range_text(range: CellRange) -> String {
    let first = reference(range.first_row, range.first_column);
    if range.row_count == 1 && range.column_count == 1 {
        return first;
    }
    let last = reference(
        range.first_row + range.row_count - 1,
        range.first_column + range.column_count - 1,
    );
    format!("{first}:{last}")
}

use eoc_model::{CalculatedValue, CellAddress, CellKind, Model, ObjectId, Snapshot};
use std::collections::BTreeMap;

type Position = (u32, u32);

pub(super) struct Layout<'a> {
    /// As the file holds it, without the signs that a reader sets.
    pub sheet: Cow<'a, Table>,
    pub system: eoc_model::DateSystem,
    pub ranges: BTreeMap<Position, CellRange>,
    pub followers: BTreeSet<Position>,
    pub clear: BTreeSet<Position>,
    pub dynamic: bool,
    /// Rows whose formula markup can differ from the source.
    pub changed: Vec<Range<u32>>,
}

impl<'a> Layout<'a> {
    pub fn plan(
        before: &Model,
        snapshot: &'a Snapshot,
        id: ObjectId,
        mut ranges: BTreeMap<Position, CellRange>,
    ) -> Result<Self> {
        let model = snapshot.model();
        let sheet = eoc_table::workbook::table(model, id)?;
        let previous = if before.order().contains(&id) {
            Some(eoc_table::workbook::table(before, id)?)
        } else {
            None
        };
        let mut clear = BTreeSet::new();
        let mut followers = BTreeSet::new();
        let mut dynamic = false;
        let mut changed = Vec::new();
        for group in sheet.formula_regions() {
            if group.kind == FormulaKind::Dynamic {
                changed.push(group.rows.clone());
            }
            let FormulaKind::Shared {
                master, members, ..
            } = &group.kind
            else {
                continue;
            };
            if previous.is_some_and(|old| retained(group, old, sheet)) {
                continue;
            }
            changed.push(group.rows.clone());
            let source = sheet
                .formula(master.0, master.1)
                .ok_or(Error::Unrepresentable)?;
            let parsed = eoc_table::formula::parse(source).map_err(|_| Error::Unrepresentable)?;
            for &(r, c) in members {
                if (r, c) == *master {
                    continue;
                }
                let shifted = parsed
                    .shifted(
                        i64::from(r) - i64::from(master.0),
                        i64::from(c) - i64::from(master.1),
                    )
                    .map_err(|_| Error::Unrepresentable)?;
                if sheet.formula(r, c) != Some(shifted.as_str()) {
                    return Err(Error::Unrepresentable);
                }
            }
        }
        for (r, c) in sheet.indexed_cells(CellKind::Formula) {
            let cell = CellAddress {
                table: id,
                row: r,
                column: c,
            };
            let one = CellRange {
                table: id,
                first_row: r,
                first_column: c,
                row_count: 1,
                column_count: 1,
            };
            if let Some(group) = sheet.formula_region(r, c) {
                match group.kind {
                    FormulaKind::Dynamic => {
                        dynamic = true;
                        let expected = if snapshot.confirmed_result(cell).is_some() {
                            one
                        } else {
                            group.range(id)
                        };
                        ranges.entry((r, c)).or_insert(expected);
                    }
                    FormulaKind::Array | FormulaKind::DataTable => {
                        let expected = group.range(id);
                        if *ranges.entry((r, c)).or_insert(expected) != expected {
                            return Err(Error::Unrepresentable);
                        }
                    }
                    FormulaKind::Shared { .. } => {
                        if ranges.remove(&(r, c)).is_some_and(|range| range != one) {
                            return Err(Error::Unrepresentable);
                        }
                    }
                    _ => return Err(Error::Unrepresentable),
                }
            } else if let std::collections::btree_map::Entry::Vacant(entry) = ranges.entry((r, c)) {
                let source = sheet.formula(r, c);
                let parsed = source.and_then(|s| eoc_table::formula::parse(s).ok());
                // What Excel would read as a plain formula of an older file stays one until somebody changes it.
                let array = if previous.and_then(|old| old.formula(r, c)) != source {
                    parsed.is_some_and(|formula| formula.stores_array(model, cell))
                } else {
                    snapshot.confirmed_result(cell).is_some()
                        && sheet.structured_at(r, c).is_none()
                        && sheet.cell(r, c).is_some_and(|x| !x.is_merged())
                        && parsed.is_some_and(|formula| formula.array_result())
                };
                if array {
                    entry.insert(one);
                    dynamic = true;
                }
            } else {
                dynamic = true;
            }
            if let Some(CalculatedValue::Error(code)) = snapshot.confirmed_result(cell)
                && matches!(code.as_str(), "#SPILL!" | "#CALC!")
            {
                // A plain cell has no stored form for these. Any formula can inherit one from its inputs.
                clear.insert((r, c));
            }
        }
        for (&(r, c), area) in &ranges {
            let anchor = CellAddress {
                table: id,
                row: r,
                column: c,
            };
            if snapshot.spill(anchor) == Some(*area) && snapshot.confirmed_result(anchor).is_some()
            {
                for row in r..r + area.row_count {
                    for column in c..c + area.column_count {
                        if (row, column) != (r, c) {
                            followers.insert((row, column));
                        }
                    }
                }
            }
        }
        changed.extend(ranges.keys().chain(&clear).map(|&(r, _)| r..r + 1));
        Ok(Self {
            changed,
            sheet: super::signs::lowered(model, id, sheet)?,
            ranges,
            followers,
            clear,
            dynamic,
            system: model.calculation_settings().date_system,
        })
    }

    fn retired(&self, r: u32, c: u32) -> bool {
        let Some(group) = self.sheet.formula_region(r, c) else {
            return false;
        };
        if group.kind != FormulaKind::Dynamic || self.followers.contains(&(r, c)) {
            return false;
        }
        self.ranges.get(&group.anchor()).is_some_and(|area| {
            r >= area.first_row + area.row_count || c >= area.first_column + area.column_count
        })
    }

    pub fn markup(&self, source: &str, ns: &str, model: &Model, cm: Option<u32>) -> Result<String> {
        if self.changed.is_empty() {
            return Ok(source.to_owned());
        }
        let body = Blocks::split(source, List::Rows)?;
        let frame = body.frame();
        let doc = body.parse(&frame)?;
        let sheet = root(&doc, ns, "worksheet")?;
        let mut edits = Edits::default();
        let mut count = 0;
        body.edit(sheet, &mut edits, crosses(&self.changed), |block, edits| {
            let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            let mut next = block.first;
            for row in rows_from(data, block.first) {
                let (r, row) = row?;
                next = r + 1;
                for item in cells(row, r) {
                    let (c, cell) = item?;
                    let f = child(cell, "f")?;
                    if self.retired(r, c) || self.clear.contains(&(r, c)) {
                        clear_cache(cell, edits)?;
                    }
                    if let Some(group) = self.sheet.formula_region(r, c)
                        && let FormulaKind::Shared { index, master, .. } = group.kind
                    {
                        let f = f.ok_or(Error::Unrepresentable)?;
                        if f.attribute("t") == Some("shared") {
                            continue;
                        }
                        if !super::cache::ordinary(cell)? {
                            return Err(Error::Unrepresentable);
                        }
                        let body = if (r, c) == master {
                            let start = reference(group.rows.start, group.columns.start);
                            let end = reference(group.rows.end - 1, group.columns.end - 1);
                            let text = typed::formula_xml(
                                self.sheet.formula(r, c).ok_or(Error::Unrepresentable)?,
                            )?;
                            let space = xml::space(&text);
                            format!(r#" ref="{start}:{end}"{space}>{text}</f>"#)
                        } else {
                            "/>".into()
                        };
                        edits.replace(
                            f.range(),
                            format!(r#"<f xmlns="{ns}" t="shared" si="{index}"{body}"#),
                        );
                        continue;
                    }
                    let Some(&area) = self.ranges.get(&(r, c)) else {
                        continue;
                    };
                    count += 1;
                    let f = f.ok_or(Error::Unrepresentable)?;
                    let reference = range_text(area);
                    let kind = self
                        .sheet
                        .formula_kind(r, c)
                        .ok_or(Error::Unrepresentable)?;
                    if kind == &FormulaKind::DataTable {
                        if f.attribute("t") == Some("dataTable") {
                            continue;
                        }
                        let spec = eoc_table::calculation::DataTable::from_sheet(model, area)
                            .map_err(|_| Error::Unrepresentable)?;
                        if !super::cache::ordinary(cell)? {
                            return Err(Error::Unrepresentable);
                        }
                        let attrs = table_inputs(&spec)?;
                        edits.replace(
                            f.range(),
                            format!(r#"<f xmlns="{ns}" t="dataTable" ref="{reference}" {attrs}/>"#),
                        );
                    } else {
                        if f.attribute("t") == Some("array") {
                            let attr = xml::unqualified(f, "ref").ok_or(Error::Unrepresentable)?;
                            let (rows, columns) = super::area(attr.value())?;
                            if super::region(area.table, rows, columns) != area {
                                edits.replace(attr.range_value(), reference);
                            }
                        } else {
                            if !super::cache::ordinary(cell)? {
                                return Err(Error::Unrepresentable);
                            }
                            if let Some(t) = xml::unqualified(f, "t") {
                                edits.replace(t.range(), String::new());
                            }
                            super::update::insert_attr(
                                edits,
                                f,
                                format!(r#" t="array" ref="{reference}""#),
                            )?;
                        }
                        if kind != &FormulaKind::Array && xml::unqualified(cell, "cm").is_none() {
                            let index = cm.ok_or(Error::Unrepresentable)?;
                            super::update::insert_attr(edits, cell, format!(r#" cm="{index}""#))?;
                        }
                    }
                }
            }
            Ok(next)
        })?;
        if count != self.ranges.len() {
            return Err(Error::Unrepresentable);
        }
        edits.apply(source)
    }
}

fn table_inputs(spec: &eoc_table::calculation::DataTable) -> Result<String> {
    let absolute = |input: CellAddress| {
        let label = reference(input.row, input.column);
        let col = label.trim_end_matches(|ch: char| ch.is_ascii_digit());
        format!("${}${}", col, input.row + 1)
    };
    Ok(match (spec.row_input, spec.column_input) {
        (Some(a), Some(b)) => format!(r#"dt2D="1" r1="{}" r2="{}""#, absolute(a), absolute(b)),
        (Some(a), None) => format!(r#"dtr="1" r1="{}""#, absolute(a)),
        (None, Some(b)) => format!(r#"r1="{}""#, absolute(b)),
        _ => return Err(Error::Unrepresentable),
    })
}
