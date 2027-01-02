use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use perennial::OrdMap;

use super::{ChangeKind, Content, Document, Snapshot, State, Version, increment, publish};
use crate::{
    CellAddress, CellKind, CellMap, CellRange, CellSet, Cells, ChangeSet, Model, ModelError,
    Object, ObjectId,
};

#[derive(Clone, Debug, PartialEq)]
pub enum CalculatedValue {
    Number(f64),
    Text(String),
    Error(String),
    Boolean(bool),
    Blank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalculationState {
    Calculated,
    FileCache,
    Stale,
    Computing,
    Uncomputed,
    Failed,
}

// Only the live ticket keeps this set alive. Published snapshots never reference it.
pub(super) type Computing = Mutex<CellSet>;

pub struct Calculation {
    base: Snapshot,
    round: u64,
    computing: Arc<Computing>,
    spills: BTreeMap<CellAddress, CellRange>,
    withdrawn: BTreeSet<CellAddress>,
    retained: CellSet,
    pending: CellSet,
    outcomes: CellMap<CalculationState>,
    recalculate_on_load: Option<bool>,
}

/// What a formula cell showed last, on its way to another place.
#[derive(Clone, Debug)]
pub struct LastResult {
    to: CellAddress,
    value: Option<CalculatedValue>,
    stale: bool,
}

fn spilled(table: &crate::Table, at: CellAddress) -> bool {
    table
        .formula_region(at.row, at.column)
        .is_some_and(|group| group.kind == crate::FormulaKind::Dynamic)
}

impl Model {
    pub fn cached_formula_cells(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.formula_cache
            .iter()
            .filter_map(|(&at, value)| value.is_some().then_some(at))
    }

    /// Values of the file in these rows that are not blank, also those of spilled cells.
    pub fn formula_caches_in(
        &self,
        table: crate::ObjectId,
        rows: std::ops::Range<u32>,
    ) -> impl Iterator<Item = (CellAddress, &CalculatedValue)> {
        let at = |row| CellAddress {
            table,
            row,
            column: 0,
        };
        self.formula_cache
            .range(at(rows.start)..at(rows.end))
            .filter_map(|(&at, value)| Some((at, value.as_ref()?)))
            .filter(|(_, value)| **value != CalculatedValue::Blank)
    }

    pub fn formula_cache(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.formula_cache.get(&cell).and_then(Option::as_ref)
    }

    /// Stored results that `before` does not have.
    pub fn new_formula_caches<'a>(
        &'a self,
        before: &'a Self,
    ) -> impl Iterator<Item = (CellAddress, &'a CalculatedValue)> {
        let changes = before.formula_cache.diff(&self.formula_cache);
        changes.filter_map(|change| {
            let at = crate::changes::changed_key(change);
            Some((at, self.formula_cache(at)?))
        })
    }

    /// Stored results that a file of `before` does not hold with the same formula in the same place.
    pub fn placed_formula_caches<'a>(
        &'a self,
        before: &Self,
    ) -> BTreeMap<CellAddress, &'a CalculatedValue> {
        let mut found = BTreeMap::new();
        let origin = |id: ObjectId| match before.object(id) {
            Ok(_) => Some(id),
            Err(_) => self.copy_source(id),
        };
        let mut add = |at: CellAddress| {
            let Some(value) = self.formula_cache(at) else {
                return;
            };
            let held = origin(at.table).is_some_and(|id| {
                let old = CellAddress { table: id, ..at };
                before.formula_cache(old) == Some(value) && self.keeps_formula(at, before, id)
            });
            if !held {
                found.insert(at, value);
            }
        };
        for change in before.formula_cache.diff(&self.formula_cache) {
            add(crate::changes::changed_key(change));
        }
        for &id in &self.order {
            let (Ok(Object::Table(new)), Some(origin)) = (self.object(id), origin(id)) else {
                continue;
            };
            let Ok(Object::Table(old)) = before.object(origin) else {
                continue;
            };
            for (row, column) in old.cells.diff(&new.cells).map(crate::changes::changed_key) {
                add(CellAddress {
                    table: id,
                    row,
                    column,
                });
            }
            for group in new.formula_regions() {
                let (row, column) = group.anchor();
                if matches!(group.kind, crate::FormulaKind::Shared { .. })
                    || old.formula_region(row, column) == Some(group)
                        && old.formula(row, column) == new.formula(row, column)
                {
                    continue;
                }
                for row in group.rows.clone() {
                    for column in group.columns.clone() {
                        add(CellAddress {
                            table: id,
                            row,
                            column,
                        });
                    }
                }
            }
        }
        found
    }

    /// The last results of the formulas on these sheets, with the places that the cells go to. What an
    /// array spills is left out, because its size is only known after a calculation.
    pub fn last_results(
        &self,
        tables: impl IntoIterator<Item = ObjectId>,
        target: impl Fn(CellAddress) -> Option<CellAddress>,
    ) -> Vec<LastResult> {
        let mut found = Vec::new();
        for id in tables {
            let Ok(Object::Table(table)) = self.object(id) else {
                continue;
            };
            let edge = |n| CellAddress {
                table: id,
                row: n,
                column: n,
            };
            for (&at, value) in self.formula_cache.range(edge(0)..=edge(u32::MAX)) {
                if !spilled(table, at)
                    && let Some(to) = target(at)
                {
                    found.push(LastResult {
                        to,
                        value: value.clone(),
                        stale: self.stale_formula_cache(at),
                    });
                }
            }
        }
        found
    }

    pub(super) fn keep_last_results(&mut self, results: Vec<LastResult>) {
        for LastResult { to, value, stale } in results {
            let Ok(Object::Table(table)) = self.object(to.table) else {
                continue;
            };
            let holds = table.formula(to.row, to.column).is_some()
                || table.formula_region(to.row, to.column).is_some();
            if !holds || spilled(table, to) {
                continue;
            }
            if self.formula_cache.get(&to) != Some(&value) {
                self.formula_cache.insert(to, value);
            }
            if stale {
                self.stale_caches.insert(to);
            } else {
                self.stale_caches.remove(&to);
            }
        }
    }

    /// Cells whose formula stands where `before` has the same one, but without the result stored there.
    /// A writer that leaves unchanged formulas alone would keep the old result.
    pub fn replaced_formula_caches(&self, before: &Self) -> Vec<CellAddress> {
        let mut found = Vec::new();
        let mut compare = |at: CellAddress, origin: ObjectId, old: &CalculatedValue| {
            if self.formula_cache(at) != Some(old) && self.keeps_formula(at, before, origin) {
                found.push(at);
            }
        };
        for change in before.formula_cache.diff(&self.formula_cache) {
            let at = crate::changes::changed_key(change);
            if let Some(old) = before.formula_cache(at) {
                compare(at, at.table, old);
            }
        }
        for &id in self.order.iter().filter(|&&id| before.object(id).is_err()) {
            let Some(origin) = self.copy_source(id) else {
                continue;
            };
            let edge = |n| CellAddress {
                table: origin,
                row: n,
                column: n,
            };
            for (&cell, old) in before.formula_cache.range(edge(0)..=edge(u32::MAX)) {
                if let Some(old) = old {
                    compare(CellAddress { table: id, ..cell }, origin, old);
                }
            }
        }
        found
    }

    /// Whether a cell has the formula, or belongs to the array, that it has in the other model.
    fn keeps_formula(&self, at: CellAddress, before: &Self, origin: ObjectId) -> bool {
        let (Ok(Object::Table(old)), Ok(Object::Table(new))) =
            (before.object(origin), self.object(at.table))
        else {
            return false;
        };
        let (row, column) = (at.row, at.column);
        if new.formula(row, column).is_some() || old.formula(row, column).is_some() {
            return old.formula(row, column) == new.formula(row, column);
        }
        let region = new.formula_region(row, column);
        region.is_some_and(|region| {
            let (row, column) = region.anchor();
            old.formula_region(at.row, at.column) == Some(region)
                && old.formula(row, column) == new.formula(row, column)
        })
    }

    pub fn record_stale_formula_cache(&mut self, cell: CellAddress) -> Result<(), ModelError> {
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        if !self.formula_cache.contains_key(&cell) {
            if table.formula(cell.row, cell.column).is_none()
                && table.formula_region(cell.row, cell.column).is_none()
            {
                return Err(ModelError::InvalidCell(cell));
            }
            self.formula_cache.insert(cell, None);
        }
        self.stale_caches.insert(cell);
        Ok(())
    }

    /// Replaces a worksheet whose formulas only take another notation. They keep their stored results.
    pub fn restate_formulas(
        &mut self,
        id: ObjectId,
        table: crate::Table,
    ) -> Result<(), ModelError> {
        let stored = (self.formula_cache.clone(), self.stale_caches.clone());
        self.replace(id, Object::Table(table))?;
        (self.formula_cache, self.stale_caches) = stored;
        Ok(())
    }

    pub fn stale_formula_cache(&self, cell: CellAddress) -> bool {
        self.stale_caches.contains(&cell)
    }

    pub fn stale_formula_cells(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.stale_caches.iter().copied()
    }

    pub(crate) fn forget_formula_cache(&mut self, cell: CellAddress) {
        self.formula_cache.remove(&cell);
        self.stale_caches.remove(&cell);
    }

    pub(super) fn changed_cache(&self, cell: CellAddress, value: &CalculatedValue) -> bool {
        self.stale_formula_cache(cell) || self.formula_cache(cell) != Some(value)
    }
}

impl Calculation {
    fn check_formula(&self, at: CellAddress) -> Result<(), ModelError> {
        if !matches!(self.base.model().object(at.table)?, Object::Table(t) if t.formula(at.row, at.column).is_some())
        {
            return Err(ModelError::InvalidCell(at));
        }
        Ok(())
    }

    pub fn mark_computing(
        &mut self,
        inputs: impl IntoIterator<Item = CellAddress>,
    ) -> Result<(), ModelError> {
        let mut inputs = inputs.into_iter();
        let Some(first) = inputs.next() else {
            return Ok(());
        };
        self.check_formula(first)?;
        let active = || self.computing.lock().map_err(|_| ModelError::InternalError);
        let Some(second) = inputs.next() else {
            active()?.insert(first);
            return Ok(());
        };
        // An input iterator may query this document or stop with an invalid address.
        let mut staged = active()?.clone();
        staged.insert(first);
        for at in std::iter::once(second).chain(inputs) {
            self.check_formula(at)?;
            staged.insert(at);
        }
        *active()? = staged;
        Ok(())
    }

    fn check_formulas(&self, cells: &CellSet) -> Result<(), ModelError> {
        for strip in cells.strips() {
            let missing = match self.base.model().object(strip.table)? {
                Object::Table(t) => {
                    strip.rows & !t.kind_rows(CellKind::Formula, strip.first_row, strip.column)
                }
                _ => strip.rows,
            };
            if missing != 0 {
                return Err(ModelError::InvalidCell(CellAddress {
                    table: strip.table,
                    row: strip.first_row + missing.trailing_zeros(),
                    column: strip.column,
                }));
            }
        }
        Ok(())
    }

    /// The same as marking each cell, without a lookup per formula.
    pub fn mark_all_computing(&mut self, cells: &CellSet) -> Result<(), ModelError> {
        self.check_formulas(cells)?;
        let mut active = self
            .computing
            .lock()
            .map_err(|_| ModelError::InternalError)?;
        active.merge(cells);
        Ok(())
    }

    pub fn mark_all_pending(&mut self, cells: &CellSet) -> Result<(), ModelError> {
        self.check_formulas(cells)?;
        self.pending.merge(cells);
        Ok(())
    }

    pub fn mark_pending(
        &mut self,
        inputs: impl IntoIterator<Item = CellAddress>,
    ) -> Result<(), ModelError> {
        let mut pending = self.pending.clone();
        for at in inputs {
            self.check_formula(at)?;
            pending.insert(at);
        }
        self.pending = pending;
        Ok(())
    }

    /// Confirms results of the base snapshot that are still current, without copying them.
    pub fn retain_results(&mut self, cells: &CellSet) -> Result<(), ModelError> {
        for strip in cells.strips() {
            let known = self
                .base
                .results
                .strip(strip.table, strip.first_row, strip.column)
                .map_or(0, |s| s.rows);
            let missing = strip.rows & !known;
            if missing != 0 {
                return Err(ModelError::InvalidCell(CellAddress {
                    table: strip.table,
                    row: strip.first_row + missing.trailing_zeros(),
                    column: strip.column,
                }));
            }
        }
        self.retained.merge(cells);
        Ok(())
    }

    pub fn withdraw(&mut self, anchor: CellAddress) -> Result<(), ModelError> {
        self.check_formula(anchor)?;
        self.pending.insert(anchor);
        self.withdrawn.insert(anchor);
        Ok(())
    }

    pub fn mark_uncomputed(&mut self, at: CellAddress) -> Result<(), ModelError> {
        self.withdraw(at)?;
        self.outcomes.insert(at, CalculationState::Uncomputed);
        Ok(())
    }

    pub fn mark_failed(&mut self, at: CellAddress) -> Result<(), ModelError> {
        self.withdraw(at)?;
        self.outcomes.insert(at, CalculationState::Failed);
        Ok(())
    }

    pub fn set_spill(&mut self, range: CellRange) -> Result<(), ModelError> {
        let anchor = origin(range);
        let Object::Table(sheet) = self.base.model().object(anchor.table)? else {
            return Err(ModelError::InvalidCell(anchor));
        };
        if !range.fits(sheet) || sheet.formula(anchor.row, anchor.column).is_none() {
            return Err(ModelError::InvalidCell(anchor));
        }
        self.spills.insert(anchor, range);
        Ok(())
    }

    pub fn set_recalculate_on_load(&mut self, enabled: bool) {
        self.recalculate_on_load = (self.base.model().calculation_settings().full_calc_on_load
            != enabled)
            .then_some(enabled);
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.base
    }

    pub fn round(&self) -> u64 {
        self.round
    }
}

fn origin(range: CellRange) -> CellAddress {
    CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    }
}

fn members(range: CellRange) -> impl Iterator<Item = CellAddress> {
    (0..range.row_count).flat_map(move |r| {
        (0..range.column_count).map(move |c| CellAddress {
            table: range.table,
            row: range.first_row + r,
            column: range.first_column + c,
        })
    })
}

fn cells<V>(strip: Cells<'_, V>) -> impl Iterator<Item = CellAddress> {
    let mut rest = strip.rows;
    std::iter::from_fn(move || {
        let row = (rest != 0).then(|| strip.first_row + rest.trailing_zeros())?;
        rest &= rest - 1;
        Some(CellAddress {
            table: strip.table,
            row,
            column: strip.column,
        })
    })
}

impl Calculation {
    fn check_places<V>(&self, strip: Cells<'_, V>) -> Result<(), ModelError> {
        let last = strip.first_row + (u64::BITS - 1 - strip.rows.leading_zeros());
        let first = || ModelError::InvalidCell(cells(strip).next().expect("strips hold cells"));
        let Object::Table(table) = self.base.model().object(strip.table)? else {
            return Err(first());
        };
        if strip.column >= table.columns() {
            return Err(first());
        }
        if last < table.rows() && table.formula_regions().is_empty() {
            return Ok(());
        }
        for at in cells(strip) {
            if at.row >= table.rows() {
                return Err(ModelError::InvalidCell(at));
            }
            if let Some(group) = table.formula_region(at.row, at.column)
                && group.fixed()
                && self.spills.get(&origin(group.range(at.table))) != Some(&group.range(at.table))
            {
                return Err(ModelError::InvalidCell(at));
            }
        }
        Ok(())
    }

    /// Checks the values and rounds them when the workbook keeps only displayed precision.
    fn settled(
        &self,
        updates: CellMap<CalculatedValue>,
        checkpoint: impl Fn() -> Result<(), ModelError>,
    ) -> Result<CellMap<CalculatedValue>, ModelError> {
        for strip in updates.strips() {
            checkpoint()?;
            self.check_places(strip)?;
            for (at, value) in cells(strip).zip(strip.values) {
                if matches!(value, CalculatedValue::Number(x) if !x.is_finite()) {
                    return Err(ModelError::InvalidNumber(at));
                }
            }
        }
        for strip in self.retained.strips() {
            checkpoint()?;
            self.check_places(strip)?;
        }
        let model = self.base.model();
        if model.calculation_settings().full_precision {
            return Ok(updates);
        }
        updates
            .iter()
            .map(|(at, value)| {
                checkpoint()?;
                let mut value = value.clone();
                model.apply_precision(at, &mut value)?;
                Ok((at, value))
            })
            .collect()
    }
}

impl Snapshot {
    /// The rows whose value changes, with the new values.
    fn differences(&self, next: Cells<'_, CalculatedValue>) -> (u64, Vec<CalculatedValue>) {
        let old = self.results.strip(next.table, next.first_row, next.column);
        let (mut rows, mut values) = (0, Vec::new());
        for (at, value) in cells(next).zip(next.values) {
            if old.and_then(|s| s.get(at.row)) != Some(value) {
                rows |= 1 << (at.row - next.first_row);
                values.push(value.clone());
            }
        }
        (rows, values)
    }

    pub fn calculation_state(&self, cell: CellAddress) -> CalculationState {
        use CalculationState::*;
        if self.confirmed_result(cell).is_some() {
            return Calculated;
        }
        if let Some(&outcome) = self.outcomes.get(&cell) {
            return outcome;
        }
        let model = self.model();
        if self.results.contains_key(&cell) || model.stale_formula_cache(cell) {
            return Stale;
        }
        let cached = model.formula_cache(cell).is_some();
        if cached && (self.unchecked_caches || self.pending.contains(&cell)) {
            return Stale;
        }
        // Array followers have caches of their own, but only the anchor is scheduled.
        if (cached || !model.stale_caches.is_empty())
            && let Ok(Object::Table(table)) = model.object(cell.table)
            && table.formula(cell.row, cell.column).is_none()
            && let Some(group) = table.formula_region(cell.row, cell.column)
        {
            let owner = origin(group.range(cell.table));
            if model.stale_formula_cache(owner)
                || cached && (self.pending.contains(&owner) || self.confirmed.contains(&owner))
            {
                return Stale;
            }
        }
        if cached { FileCache } else { Uncomputed }
    }

    /// The result of a formula while nothing that it reads has changed, also one from its file.
    pub fn known_result(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        match self.calculation_state(cell) {
            CalculationState::Calculated => self.result(cell),
            CalculationState::FileCache => self.model().formula_cache(cell),
            _ => None,
        }
    }

    pub fn pending(&self) -> &CellSet {
        &self.pending
    }

    pub fn confirmed(&self) -> &CellSet {
        &self.confirmed
    }

    /// Results in blocks, including expired ones that are still shown.
    pub fn results(&self) -> &CellMap<CalculatedValue> {
        &self.results
    }

    pub fn pending_formulas(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.pending.iter()
    }

    pub(super) fn expire(
        &self,
        model: &Model,
        retained: &CellMap<CalculatedValue>,
        changes: Option<&ChangeSet>,
    ) -> (CellSet, CellMap<CalculationState>) {
        let mut pending = self.pending.clone();
        pending.merge(&self.confirmed);
        let mut outcomes = CellMap::new();
        let kept = |at: CellAddress| {
            let Ok(Object::Table(table)) = model.object(at.table) else {
                return None;
            };
            let formula = table.formula(at.row, at.column)?;
            // External changes discard result bytes, but a previously evaluated formula is stale.
            let stale = !retained.contains_key(&at)
                && (self.results.contains_key(&at)
                    || self.outcomes.get(&at) == Some(&CalculationState::Stale))
                && matches!(self.model().object(at.table), Ok(Object::Table(old)) if old.formula(at.row, at.column) == Some(formula));
            Some(stale)
        };
        let mut settle = |at: CellAddress, pending: &mut CellSet| match kept(at) {
            None => drop(pending.remove(&at)),
            Some(true) => drop(outcomes.insert(at, CalculationState::Stale)),
            Some(false) => {}
        };
        let Some(changes) =
            changes.filter(|changes| !retained.is_empty() && self.keeps_tables(model, changes))
        else {
            for at in pending.clone().iter() {
                settle(at, &mut pending);
            }
            return (pending, outcomes);
        };
        // Outside the changed cells every formula keeps its place and its retained result.
        let stale = self
            .outcomes
            .iter()
            .filter_map(|(at, state)| (*state == CalculationState::Stale).then_some(at));
        let followers = self.spills().flat_map(|(_, range)| members(range).skip(1));
        for at in stale.chain(followers) {
            if pending.contains(&at) {
                settle(at, &mut pending);
            }
        }
        for strip in changes.cells.strips() {
            let mut rest = strip.rows & pending.rows(strip.table, strip.first_row, strip.column);
            while rest != 0 {
                let at = CellAddress {
                    table: strip.table,
                    row: strip.first_row + rest.trailing_zeros(),
                    column: strip.column,
                };
                settle(at, &mut pending);
                rest &= rest - 1;
            }
        }
        (pending, outcomes)
    }

    fn keeps_tables(&self, model: &Model, changes: &ChangeSet) -> bool {
        changes.removed.is_empty()
            && changes
                .updated
                .iter()
                .all(|&id| match (self.model().object(id), model.object(id)) {
                    (Ok(Object::Table(a)), Ok(Object::Table(b))) => {
                        a.rows() == b.rows() && a.columns() == b.columns()
                    }
                    (Ok(Object::Table(_)), _) | (_, Ok(Object::Table(_))) => false,
                    _ => true,
                })
    }

    pub fn spills(&self) -> impl Iterator<Item = (CellAddress, CellRange)> + '_ {
        self.spills.iter().map(|(&owner, &range)| (owner, range))
    }

    pub fn spill(&self, anchor: CellAddress) -> Option<CellRange> {
        self.spills.get(&anchor).copied()
    }

    pub(super) fn retain_spills(
        &self,
        model: &Model,
        results: &mut CellMap<CalculatedValue>,
        changes: &mut ChangeSet,
    ) -> OrdMap<CellAddress, CellRange> {
        let mut spills = self.spills.clone();
        for (owner, range) in self.spills() {
            if changes.removed.contains(&owner.table)
                || !results.contains_key(&owner)
                || changes.updated.contains(&owner.table)
                    && !matches!(model.object(owner.table),
                    Ok(Object::Table(t)) if t.formula_region(owner.row,owner.column).is_none_or(|g|!g.fixed() || g.range(owner.table)==range)
                    && members(range).all(|c| results.contains_key(&c) && t.is_anchor(c.row,c.column) && t.structured_at(c.row,c.column).is_none()
                    && t.cell(c.row,c.column).is_none_or(|cell|cell.row_span==1 && cell.column_span==1)))
            {
                spills.remove(&owner);
                for cell in members(range) {
                    if results.remove(&cell).is_some() {
                        changes.cells.insert(cell);
                    }
                }
            }
        }
        spills
    }

    pub fn recalculate_on_load(&self) -> Option<bool> {
        self.recalculate_on_load
    }

    pub fn calculated_cells(&self) -> impl Iterator<Item = (CellAddress, &CalculatedValue)> {
        self.results.iter().filter_map(|(cell, value)| {
            self.model()
                .changed_cache(cell, value)
                .then_some((cell, value))
        })
    }

    pub(super) fn results_differ(&self, saved: &Model, results: &CellMap<CalculatedValue>) -> bool {
        if self.results.ptr_eq(results) {
            return false;
        }
        let previous = results
            .iter()
            .filter_map(|(cell, value)| saved.changed_cache(cell, value).then_some((cell, value)));
        !self.calculated_cells().eq(previous)
    }

    pub fn results_in(
        &self,
        table: crate::ObjectId,
        rows: std::ops::Range<u32>,
        columns: std::ops::Range<u32>,
    ) -> impl Iterator<Item = (CellAddress, &CalculatedValue)> {
        self.results.range(CellRange {
            table,
            first_row: rows.start,
            first_column: columns.start,
            row_count: rows.end.saturating_sub(rows.start),
            column_count: columns.end.saturating_sub(columns.start),
        })
    }

    pub fn result(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.results.get(&cell)
    }

    /// The result to show. One that came with the file counts until its array is calculated without this cell.
    pub fn shown_result(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.result(cell).or_else(|| {
            let stored = self.model().formula_cache(cell)?;
            (!matches!(self.checked_result(cell), Ok(None))).then_some(stored)
        })
    }

    pub fn confirmed_result(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.result(cell).filter(|_| self.confirmed.contains(&cell))
    }

    /// None means an ordinary input or an empty cell outside the current array output.
    pub fn checked_result(
        &self,
        cell: CellAddress,
    ) -> Result<Option<&CalculatedValue>, ModelError> {
        if let Some(value) = self.result(cell) {
            return self
                .confirmed
                .contains(&cell)
                .then_some(Some(value))
                .ok_or(ModelError::UnconfirmedCell(cell));
        }
        let Object::Table(table) = self.model().object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        if cell.row >= table.rows() || cell.column >= table.columns() {
            return Err(ModelError::InvalidCell(cell));
        }
        if let Some(group) = table.formula_region(cell.row, cell.column)
            && group.kind == crate::FormulaKind::Dynamic
            && self.confirmed.contains(&origin(group.range(cell.table)))
        {
            return Ok(None);
        }
        if self.model().formula_cache.contains_key(&cell)
            || table.formula_kind(cell.row, cell.column).is_some()
        {
            return Err(ModelError::UnconfirmedCell(cell));
        }
        Ok(None)
    }

    pub fn unconfirmed_arrays(
        &self,
        id: crate::ObjectId,
    ) -> Result<impl Iterator<Item = CellRange> + '_, ModelError> {
        let Object::Table(table) = self.model().object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let stored = table
            .formula_regions()
            .iter()
            .filter(|g| g.fixed() || g.kind == crate::FormulaKind::Dynamic)
            .map(move |g| g.range(id));
        let live = self
            .spills()
            .filter_map(move |(_, area)| (area.table == id).then_some(area));
        Ok(stored
            .chain(live)
            .filter(|r| !self.confirmed.contains(&origin(*r))))
    }

    pub(super) fn refreshed(&self, external: u64, content: Content, added: Option<&Model>) -> Self {
        let cells = CellSet::from(&self.results);
        let mut changes = ChangeSet::calculation(self.model(), cells);
        let results = CellMap::new();
        let (pending, outcomes) = self.expire(&content.model, &results, None);
        if let Some(chunk) = added {
            changes.inserted.extend(chunk.order.iter().copied());
            changes.invalidated.extend(chunk.order.iter().copied());
            changes.styles.extend(chunk.styles.keys().copied());
            changes.theme = chunk.theme.is_some();
            changes.external.extend(chunk.external.keys().copied());
        }
        Self {
            version: Version {
                external,
                ..self.version
            },
            previous: self.version,
            kind: ChangeKind::External,
            pending,
            outcomes,
            unchecked_caches: added.is_none() || self.unchecked_caches,
            content,
            results,
            spills: OrdMap::new(),
            confirmed: Default::default(),
            linked: if added.is_some() {
                self.linked.clone()
            } else {
                OrdMap::new()
            },
            recalculate_on_load: self.recalculate_on_load,
            changes: Arc::new(changes),
            lease: Arc::default(),
        }
    }

    pub(super) fn retained_results(
        &self,
        model: &Model,
        changes: &ChangeSet,
    ) -> CellMap<CalculatedValue> {
        let mut results = self.results.clone();
        if results.is_empty() {
            return results;
        }
        for &table in changes.removed.iter().chain(&changes.updated) {
            let Some(Object::Table(old)) =
                self.model().objects.get(&table).map(|e| e.object.as_ref())
            else {
                continue;
            };
            let current = model.objects.get(&table).map(|e| e.object.as_ref());
            if let Some(Object::Table(new)) = current
                && new.rows() == old.rows()
                && new.columns() == old.columns()
            {
                for strip in changes.cells.strips().filter(|s| s.table == table) {
                    let (first, column) = (strip.first_row, strip.column);
                    let held = self.results.strip(table, first, column);
                    let mut rest = strip.rows & held.map_or(0, |held| held.rows);
                    let mut lost = 0;
                    while rest != 0 {
                        let row = first + rest.trailing_zeros();
                        if !old.same_value(new, row, column) {
                            lost |= rest.isolate_lowest_one();
                        }
                        rest &= rest - 1;
                    }
                    results.remove_rows(table, first, column, lost);
                }
            } else {
                results.remove_table(table);
            }
        }
        results
    }
}

impl Document {
    pub fn calculation_state(
        &self,
        expected: Version,
        cell: CellAddress,
    ) -> Result<CalculationState, ModelError> {
        let state = self.checked(expected)?;
        if !matches!(state.current.model().object(cell.table)?, Object::Table(t) if cell.row < t.rows() && cell.column < t.columns())
        {
            return Err(ModelError::InvalidCell(cell));
        }
        if let Some(active) = state.computing.upgrade()
            && active
                .lock()
                .map_err(|_| ModelError::InternalError)?
                .contains(&cell)
        {
            return Ok(CalculationState::Computing);
        }
        Ok(state.current.calculation_state(cell))
    }

    pub fn begin_calculation(&self, expected: Version) -> Result<Calculation, ModelError> {
        let base = self.checked(expected)?.current.clone();
        base.model().check_complete()?;
        let computing = Arc::new(Computing::default());
        let mut state = self.checked(expected)?;
        let round = increment(state.issued_calculation)?;
        state.issued_calculation = round;
        state.computing = Arc::downgrade(&computing);
        Ok(Calculation {
            computing,
            spills: BTreeMap::new(),
            withdrawn: BTreeSet::new(),
            retained: CellSet::new(),
            pending: base.pending.clone(),
            outcomes: base.outcomes.clone(),
            recalculate_on_load: base.recalculate_on_load,
            base,
            round,
        })
    }

    fn check_round(&self, calculation: &Calculation) -> Result<MutexGuard<'_, State>, ModelError> {
        let state = self.checked(calculation.base.version)?;
        if calculation.round != state.issued_calculation {
            return Err(ModelError::StaleCalculation {
                expected: calculation.round,
                actual: state.issued_calculation,
            });
        }
        Ok(state)
    }

    pub fn publish_calculation(
        &self,
        calculation: Calculation,
        updates: impl IntoIterator<Item = (CellAddress, CalculatedValue)>,
    ) -> Result<Snapshot, ModelError> {
        self.publish_calculation_until(calculation, updates, &AtomicBool::new(false))
    }

    pub fn publish_calculation_until(
        &self,
        calculation: Calculation,
        updates: impl IntoIterator<Item = (CellAddress, CalculatedValue)>,
        cancel: &AtomicBool,
    ) -> Result<Snapshot, ModelError> {
        if cancel.load(Ordering::Acquire) {
            return Err(ModelError::Cancelled);
        }
        drop(self.check_round(&calculation)?);
        let mut results = CellMap::new();
        for (address, value) in updates {
            if cancel.load(Ordering::Acquire) {
                return Err(ModelError::Cancelled);
            }
            if results.insert(address, value).is_some() {
                return Err(ModelError::DuplicateCell(address));
            }
        }
        self.publish_results(calculation, results, cancel)
    }

    /// Publishes whole blocks. Blocks whose values did not change stay shared with the base snapshot.
    pub fn publish_results(
        &self,
        calculation: Calculation,
        updates: CellMap<CalculatedValue>,
        cancel: &AtomicBool,
    ) -> Result<Snapshot, ModelError> {
        let checkpoint = || {
            if cancel.load(Ordering::Acquire) {
                Err(ModelError::Cancelled)
            } else {
                Ok(())
            }
        };
        checkpoint()?;
        drop(self.check_round(&calculation)?);
        let base = &calculation.base;
        for address in calculation.outcomes.keys() {
            if calculation.withdrawn.contains(&address) && updates.contains_key(&address) {
                return Err(ModelError::InvalidCell(address));
            }
        }
        let updates = calculation.settled(updates, checkpoint)?;
        let mut differing = CellMap::new();
        for strip in updates.strips() {
            checkpoint()?;
            let (rows, values) = base.differences(strip);
            differing.put(strip.table, strip.first_row, strip.column, rows, values);
        }
        let mut results = base.results.clone();
        results.merge(&differing);
        let mut visited = CellSet::from(&updates);
        visited.merge(&calculation.retained);
        let mut changed = visited.clone();
        changed.subtract(&base.confirmed);
        changed.merge(&CellSet::from(&differing));
        checkpoint()?;
        let mut confirmed = base.confirmed.clone();
        let mut spills = base.spills.clone();
        let mut claimed = CellSet::new();
        for (&anchor, &region) in &calculation.spills {
            let Object::Table(sheet) = base.model().object(anchor.table)? else {
                return Err(ModelError::InvalidCell(anchor));
            };
            for cell in members(region) {
                checkpoint()?;
                if !visited.contains(&cell)
                    || !claimed.insert(cell)
                    || sheet.structured_at(cell.row, cell.column).is_some()
                    || sheet
                        .formula_region(cell.row, cell.column)
                        .is_some_and(|g| g.fixed() && g.range(cell.table) != region)
                    || (cell != anchor && sheet.cell_kind(cell.row, cell.column) != CellKind::Blank)
                    || !sheet.is_anchor(cell.row, cell.column)
                    || sheet
                        .cell(cell.row, cell.column)
                        .is_some_and(|c| c.row_span > 1 || c.column_span > 1)
                {
                    return Err(ModelError::InvalidCell(cell));
                }
            }
        }
        for (anchor, range) in base.spills() {
            let replace = calculation.withdrawn.contains(&anchor) || visited.contains(&anchor);
            if replace {
                spills.remove(&anchor);
            }
            for cell in members(range) {
                checkpoint()?;
                if replace {
                    if !visited.contains(&cell) {
                        results.remove(&cell);
                        confirmed.remove(&cell);
                        changed.insert(cell);
                    }
                } else if visited.contains(&cell) || calculation.withdrawn.contains(&cell) {
                    return Err(ModelError::InvalidCell(cell));
                }
            }
        }
        for (&owner, &range) in &calculation.spills {
            checkpoint()?;
            spills.insert(owner, range);
        }
        let mut pending = calculation.pending.clone();
        let mut outcomes = calculation.outcomes.clone();
        pending.subtract(&visited);
        outcomes.subtract(&visited);
        confirmed.merge(&visited);
        checkpoint()?;
        for (cell, state) in outcomes.iter().filter(|(cell, _)| pending.contains(cell)) {
            if base.outcomes.get(&cell) != Some(state) {
                changed.insert(cell);
            }
            if results.remove(&cell).is_some() {
                changed.insert(cell);
            }
        }
        for cell in base.outcomes.keys() {
            if pending.contains(&cell) && !outcomes.contains_key(&cell) {
                changed.insert(cell);
            }
        }
        let expired = confirmed.common(&pending);
        confirmed.subtract(&expired);
        changed.merge(&expired);
        for (_, &range) in spills.iter().filter(|(anchor, _)| pending.contains(anchor)) {
            for member in members(range).skip(1) {
                checkpoint()?;
                if confirmed.remove(&member) {
                    changed.insert(member);
                }
            }
        }
        let next = Snapshot {
            version: Version {
                calculation: calculation.round,
                ..base.version
            },
            previous: base.version,
            kind: ChangeKind::Calculation,
            content: base.content.clone(),
            results,
            spills,
            pending,
            outcomes,
            unchecked_caches: false,
            confirmed,
            linked: base.linked.clone(),
            recalculate_on_load: calculation.recalculate_on_load,
            changes: Arc::new(ChangeSet::calculation(base.model(), changed)),
            lease: Arc::default(),
        };
        checkpoint()?;
        base.model()
            .check_calculation(&next.changes)
            .inspect_err(|error| {
                eprintln!(
                    "stage=calculation_check revision={} round={} code={error:?}",
                    base.version.revision, calculation.round
                );
            })?;
        let held = &base.content.held;
        let room = held.results_room(base.results.len(), next.results.len())?;
        crate::tasks::commit(|| {
            let state = self.check_round(&calculation)?;
            checkpoint()?;
            Ok(super::publish_with(state, next, room))
        })
    }

    pub fn invalidate_external(&self, expected: Version) -> Result<Snapshot, ModelError> {
        let base = self.checked(expected)?.current.clone();
        let next = base.refreshed(increment(expected.external)?, base.content.clone(), None);
        crate::tasks::commit(|| Ok(publish(self.checked(expected)?, next)))
    }
}

#[cfg(test)]
mod tests;
