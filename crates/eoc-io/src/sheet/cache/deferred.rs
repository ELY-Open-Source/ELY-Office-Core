use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellAddress, CellKind, FormulaKind, Model, Object, ObjectId, Snapshot, Table};
use roxmltree::Node;

use super::super::{constraints::flag, settings};
use super::{cells, child, root};
use crate::opc::{Opc, picture::set_attribute};
use crate::sheet::rows_from;
use crate::xml::blocks::{Blocks, List};
use crate::xml::{self, Edits};
use crate::{Error, Parts, Result};

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    Ok(table)
}

fn anchor(table: &Table, at: CellAddress) -> CellAddress {
    if let Some(group) = table.formula_region(at.row, at.column)
        && (group.fixed() || group.kind == FormulaKind::Dynamic)
    {
        let (row, column) = group.anchor();
        CellAddress { row, column, ..at }
    } else {
        at
    }
}

fn sheet_pending(sheet: Node<'_, '_>) -> Result<bool> {
    Ok(child(sheet, "sheetCalcPr")?
        .map(|node| flag(node, "fullCalcOnLoad"))
        .transpose()?
        .flatten()
        == Some(true))
}

pub(in crate::sheet) struct Reader {
    incomplete: bool,
    marked: BTreeSet<CellAddress>,
    whole: BTreeSet<ObjectId>,
}

impl Reader {
    pub(in crate::sheet) fn new(workbook: Node<'_, '_>) -> Result<Self> {
        Ok(Self {
            incomplete: !settings::completed(workbook)?,
            marked: BTreeSet::new(),
            whole: BTreeSet::new(),
        })
    }

    pub(in crate::sheet) fn sheet(
        &mut self,
        id: ObjectId,
        sheet: Node<'_, '_>,
        marked: Vec<CellAddress>,
    ) -> Result<()> {
        let pending = sheet_pending(sheet)?;
        // ca alone also denotes volatile formulas. It is local evidence only for an incomplete calculation.
        if pending && marked.is_empty() {
            self.whole.insert(id);
        } else if self.incomplete || pending {
            self.marked.extend(marked);
        }
        Ok(())
    }

    pub(in crate::sheet) fn finish(
        mut self,
        book: &Opc<'_>,
        paths: &[String],
        start: usize,
        loaded: &[ObjectId],
        model: &mut Model,
    ) -> Result<()> {
        if self.incomplete
            && self.marked.is_empty()
            && !other_marks(book, paths, start..start + loaded.len())?
        {
            self.whole.extend(loaded);
        }
        for id in self.whole {
            self.marked
                .extend(
                    table(model, id)?
                        .indexed_cells(CellKind::Formula)
                        .map(|(row, column)| CellAddress {
                            table: id,
                            row,
                            column,
                        }),
                );
        }
        if self.marked.is_empty() {
            return Ok(());
        }
        let mut followers = Vec::new();
        if loaded.iter().any(|&id| {
            matches!(model.object(id), Ok(Object::Table(grid))
            if !grid.formula_regions().is_empty())
        }) {
            for at in model.cached_formula_cells() {
                let grid = table(model, at.table)?;
                if grid.formula(at.row, at.column).is_none()
                    && self.marked.contains(&anchor(grid, at))
                {
                    followers.push(at);
                }
            }
        }
        for at in self.marked.into_iter().chain(followers) {
            model.record_stale_formula_cache(at)?;
        }
        Ok(())
    }
}

// Only scan outside the batch to distinguish a global flag from local flags on other sheets.
fn other_marks(book: &Opc<'_>, paths: &[String], loaded: std::ops::Range<usize>) -> Result<bool> {
    for (index, path) in paths.iter().enumerate() {
        if loaded.contains(&index) {
            continue;
        }
        crate::stream::checkpoint()?;
        let body = Blocks::split(book.xml(path)?, List::Rows)?;
        let frame = body.frame();
        let doc = body.parse(&frame)?;
        let mut found = false;
        body.visit(
            path,
            root(&doc, book.class.sheet(), "worksheet")?,
            |sheet, first, _| {
                let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
                let mut next = first;
                for row in rows_from(data, first) {
                    let (r, row) = row?;
                    next = r + 1;
                    for item in cells(row, r) {
                        if let Some(f) = child(item?.1, "f")? {
                            found |= flag(f, "ca")? == Some(true);
                        }
                    }
                }
                Ok(next)
            },
        )?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Default)]
pub(super) struct Marks {
    cells: BTreeMap<(u32, u32), bool>,
    /// Cells that stand where the file holds the result of another one.
    outdated: BTreeSet<(u32, u32)>,
    pending: bool,
}

impl Marks {
    pub(super) fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.outdated.is_empty()
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = u32> + '_ {
        self.cells.keys().chain(&self.outdated).map(|key| key.0)
    }

    /// Takes the result of another cell out. A cell keeps its own last result, also an outdated one.
    pub(super) fn withdraw(
        &mut self,
        pos: (u32, u32),
        cell: Node<'_, '_>,
        edits: &mut Edits,
    ) -> Result<()> {
        if !self.outdated.remove(&pos) {
            return Ok(());
        }
        let Some(value) = child(cell, "v")? else {
            return Ok(());
        };
        if value.parent() != Some(cell) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(value.range(), String::new());
        for name in ["t", "vm"] {
            if let Some(attr) = xml::unqualified(cell, name) {
                edits.replace(attr.range(), String::new());
            }
        }
        Ok(())
    }

    pub(super) fn postpone(&mut self, pos: (u32, u32)) {
        self.cells.insert(pos, true);
        self.pending = true;
    }

    pub(super) fn patch(
        &mut self,
        pos: (u32, u32),
        cell: Node<'_, '_>,
        formula: Option<Node<'_, '_>>,
        grouped: bool,
        edits: &mut Edits,
    ) -> Result<()> {
        if let Some(mark) = self.cells.remove(&pos) {
            let f = formula.ok_or(Error::Unrepresentable)?;
            if flag(f, "ca")?.unwrap_or(false) != mark {
                if f.parent() != Some(cell) || !grouped && !super::ordinary(cell)? {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(f, "ca", if mark { "1" } else { "0" }, edits)?;
            }
        }
        Ok(())
    }

    pub(super) fn finish(&self, sheet: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        if !self.is_empty() {
            return Err(Error::Unrepresentable);
        }
        if !self.pending && sheet_pending(sheet)? {
            let property = child(sheet, "sheetCalcPr")?.ok_or(Error::Unrepresentable)?;
            set_attribute(property, "fullCalcOnLoad", "0", edits)?;
        }
        Ok(())
    }
}

pub(super) struct Writer {
    sheets: BTreeMap<ObjectId, Marks>,
    incomplete: bool,
    completing: bool,
}

impl Writer {
    pub(super) fn new(
        before: &Model,
        snapshot: &Snapshot,
        workbook: Node<'_, '_>,
        order: &[ObjectId],
    ) -> Result<Self> {
        let model = snapshot.model();
        let mut sheets = BTreeMap::<ObjectId, Marks>::new();
        let mut outdated = model.replaced_formula_caches(before);
        outdated.retain(|&at| !model.formula_cache(at).is_some_and(super::storable));
        let mut pending = eoc_table::calculation::stale_caches(before, snapshot)?;
        pending.extend(&outdated);
        pending.extend(snapshot.pending_formulas());
        // Transient followers of a newly spilled formula have no XML element of their own.
        for (at, _) in snapshot.calculated_cells() {
            if snapshot.confirmed_result(at).is_none()
                && table(model, at.table)?.formula(at.row, at.column).is_some()
            {
                pending.insert(at);
            }
        }
        for (at, _) in model.new_formula_caches(before) {
            if snapshot.confirmed_result(at).is_none() && super::linked_only(model, at) {
                pending.remove(&at);
            }
        }
        let mut completing = false;
        for at in model.stale_formula_cells() {
            let owner = anchor(table(model, at.table)?, at);
            if at != owner {
                continue;
            }
            if snapshot.confirmed_result(at).is_some() {
                completing = true;
                sheets
                    .entry(at.table)
                    .or_default()
                    .cells
                    .insert((at.row, at.column), false);
            }
        }
        let incomplete = !settings::completed(workbook)?;
        // An untouched, pre-existing sheet or workbook flag must survive unrelated edits verbatim.
        if completing || !pending.is_empty() {
            for at in model.stale_formula_cells() {
                if snapshot.confirmed_result(at).is_none()
                    && table(model, at.table)?.formula(at.row, at.column).is_some()
                {
                    pending.insert(at);
                }
            }
        }
        if completing && incomplete && pending.is_empty() {
            // An incomplete workbook cannot be declared complete on the strength of another file cache.
            for &id in order {
                for (row, column) in table(model, id)?.indexed_cells(CellKind::Formula) {
                    let at = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    if snapshot.confirmed_result(at).is_none() {
                        pending.insert(at);
                    }
                }
            }
        }
        for at in pending {
            let sheet = table(model, at.table)?;
            let owner = anchor(sheet, at);
            if snapshot.confirmed_result(owner).is_some() {
                continue;
            }
            if sheet.formula(owner.row, owner.column).is_none() {
                return Err(Error::Unrepresentable);
            }
            sheets
                .entry(owner.table)
                .or_default()
                .postpone((owner.row, owner.column));
        }
        let confirmed = |at: CellAddress| -> Result<bool> {
            let owner = anchor(table(model, at.table)?, at);
            Ok(snapshot.confirmed_result(at).is_some()
                || snapshot.confirmed_result(owner).is_some())
        };
        for at in outdated {
            if !confirmed(at)? {
                let marks = sheets.entry(at.table).or_default();
                marks.outdated.insert((at.row, at.column));
            }
        }
        Ok(Self {
            sheets,
            incomplete,
            completing,
        })
    }

    pub(super) fn sheet(&mut self, id: ObjectId) -> &mut Marks {
        self.sheets.entry(id).or_default()
    }

    pub(super) fn finish(
        &self,
        out: &mut Parts,
        book: &Opc<'_>,
        snapshot: &Snapshot,
    ) -> Result<()> {
        if self.sheets.values().any(|sheet| !sheet.is_empty()) {
            return Err(Error::Unrepresentable);
        }
        let complete = if self.sheets.values().any(|sheet| sheet.pending) {
            Some(false)
        } else if self.completing && self.incomplete {
            Some(true)
        } else {
            None
        };
        let mut intent = snapshot.recalculate_on_load();
        if complete == Some(false) {
            intent = Some(true);
        } else if complete == Some(true) && intent.is_none() {
            intent = Some(false);
        }
        if let Some(enabled) = intent {
            let mut settings = settings::read(book)?;
            settings.full_calc_on_load = enabled;
            settings::write_cache(out, settings, complete)?;
        }
        Ok(())
    }
}
