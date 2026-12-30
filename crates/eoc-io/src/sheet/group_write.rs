use std::borrow::Cow;
use std::collections::BTreeSet;

use eoc_model::{CellRange, FormulaKind, FormulaRegion, Table};
use roxmltree::Node;

use super::{cells, child, root, rows, typed, update::reference};
use crate::xml::{self, Edits};
use crate::{Error, Result};

fn retained(group: &FormulaRegion, old: &Table, new: &Table) -> bool {
    let (r, c) = group.anchor();
    new.formula_region(r, c) == Some(group)
        && match &group.kind {
            FormulaKind::Shared { members, .. } => members
                .iter()
                .all(|&(r, c)| old.formula(r, c) == new.formula(r, c)),
            _ => old.formula(r, c) == new.formula(r, c),
        }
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
    let doc = xml::parse(source)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    for item in rows(data) {
        let (r, row) = item?;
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
                edits.replace(f.range(), format!(r#"<f xmlns="{ns}">{body}</f>"#));
                if group.kind == FormulaKind::Dynamic {
                    let cm = xml::unqualified(cell, "cm").ok_or(Error::Unrepresentable)?;
                    edits.replace(cm.range(), String::new());
                }
            }
            if !shared || old.formula(r, c) != new.formula(r, c) {
                clear_cache(cell, &mut edits)?;
            }
        }
    }
    edits.apply(source).map(Cow::Owned)
}

pub(super) fn clear_cache(cell: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    if let Some(value) = child(cell, "v")? {
        if !super::strings::plain_value(value) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(value.range(), String::new());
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
    pub sheet: &'a Table,
    pub system: eoc_model::DateSystem,
    pub ranges: BTreeMap<Position, CellRange>,
    pub followers: BTreeSet<Position>,
    pub clear: BTreeSet<Position>,
    pub dynamic: bool,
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
        for group in sheet.formula_regions() {
            let FormulaKind::Shared {
                master, members, ..
            } = &group.kind
            else {
                continue;
            };
            if previous.is_some_and(|old| retained(group, old, sheet)) {
                continue;
            }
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
                if sheet.structured_at(r, c).is_none()
                    && sheet
                        .cell(r, c)
                        .is_some_and(|x| x.row_span == 1 && x.column_span == 1)
                    && (previous.and_then(|old| old.formula(r, c)) != sheet.formula(r, c)
                        || snapshot.confirmed_result(cell).is_some())
                    && sheet.formula(r, c).is_some_and(|s| {
                        eoc_table::formula::parse(s).is_ok_and(|f| f.array_result())
                    })
                {
                    entry.insert(one);
                    dynamic = true;
                }
            } else {
                dynamic = true;
            }
            if let Some(CalculatedValue::Error(code)) = snapshot.confirmed_result(cell)
                && matches!(code.as_str(), "#SPILL!" | "#CALC!")
                && ranges.contains_key(&(r, c))
            {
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
        Ok(Self {
            sheet,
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
        let doc = xml::parse(source)?;
        let sheet = root(&doc, ns, "worksheet")?;
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut edits = Edits::default();
        let mut count = 0;
        for row in rows(data) {
            let (r, row) = row?;
            for item in cells(row, r) {
                let (c, cell) = item?;
                let f = child(cell, "f")?;
                if self.retired(r, c) || self.clear.contains(&(r, c)) {
                    clear_cache(cell, &mut edits)?;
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
                        format!(r#" ref="{start}:{end}">{text}</f>"#)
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
                    let spec = eoc_table::calculation::DataTable::from_sheet(model, area)
                        .map_err(|_| Error::Unrepresentable)?;
                    if f.attribute("t") == Some("dataTable") {
                        continue;
                    }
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
                            &mut edits,
                            f,
                            format!(r#" t="array" ref="{reference}""#),
                        )?;
                    }
                    if kind != &FormulaKind::Array && xml::unqualified(cell, "cm").is_none() {
                        let index = cm.ok_or(Error::Unrepresentable)?;
                        super::update::insert_attr(&mut edits, cell, format!(r#" cm="{index}""#))?;
                    }
                }
            }
        }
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
