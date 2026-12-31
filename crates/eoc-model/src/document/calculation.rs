use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use perennial::{OrdMap, OrdSet};

use super::{ChangeKind, Content, Document, Snapshot, State, Version, increment, publish};
use crate::{CellAddress, CellKind, CellRange, ChangeSet, Model, ModelError, Object};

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
pub(super) type Computing = Mutex<OrdSet<CellAddress>>;

pub struct Calculation {
    base: Snapshot,
    round: u64,
    computing: Arc<Computing>,
    spills: BTreeMap<CellAddress, CellRange>,
    withdrawn: BTreeSet<CellAddress>,
    pending: OrdSet<CellAddress>,
    outcomes: OrdMap<CellAddress, CalculationState>,
    recalculate_on_load: Option<bool>,
}

impl Model {
    pub fn cached_formula_cells(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.formula_cache
            .iter()
            .filter_map(|(&at, value)| value.is_some().then_some(at))
    }

    pub fn formula_cache(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.formula_cache.get(&cell).and_then(Option::as_ref)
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

impl Snapshot {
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

    pub fn pending_formulas(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.pending.iter().copied()
    }

    pub(super) fn expire(
        &self,
        model: &Model,
        retained: &OrdMap<CellAddress, CalculatedValue>,
    ) -> (OrdSet<CellAddress>, OrdMap<CellAddress, CalculationState>) {
        let mut pending = OrdSet::new();
        let mut outcomes = OrdMap::new();
        for &at in self.pending.iter().chain(&self.confirmed) {
            let Ok(Object::Table(table)) = model.object(at.table) else {
                continue;
            };
            let Some(formula) = table.formula(at.row, at.column) else {
                continue;
            };
            pending.insert(at);
            // External changes discard result bytes, but a previously evaluated formula is stale.
            if !retained.contains_key(&at)
                && (self.results.contains_key(&at)
                    || self.outcomes.get(&at) == Some(&CalculationState::Stale))
                && matches!(self.model().object(at.table), Ok(Object::Table(old)) if old.formula(at.row, at.column) == Some(formula))
            {
                outcomes.insert(at, CalculationState::Stale);
            }
        }
        (pending, outcomes)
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
        results: &mut OrdMap<CellAddress, CalculatedValue>,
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
                .changed_cache(*cell, value)
                .then_some((*cell, value))
        })
    }

    pub(super) fn results_differ(
        &self,
        saved: &Model,
        results: &OrdMap<CellAddress, CalculatedValue>,
    ) -> bool {
        if self.results.ptr_eq(results) {
            return false;
        }
        let previous = results.iter().filter_map(|(cell, value)| {
            saved.changed_cache(*cell, value).then_some((*cell, value))
        });
        !self.calculated_cells().eq(previous)
    }

    pub fn results_in(
        &self,
        table: crate::ObjectId,
        rows: std::ops::Range<u32>,
        columns: std::ops::Range<u32>,
    ) -> impl Iterator<Item = (CellAddress, &CalculatedValue)> {
        let start = CellAddress {
            table,
            row: rows.start,
            column: columns.start,
        };
        let end = CellAddress {
            table,
            row: rows.end.saturating_sub(1),
            column: columns.end.saturating_sub(1),
        };
        self.results
            .range(start..=end.max(start))
            .filter_map(move |(&at, v)| {
                (rows.contains(&at.row) && columns.contains(&at.column)).then_some((at, v))
            })
    }

    pub fn result(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.results.get(&cell)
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
        let cells = self.results.keys().copied().collect();
        let mut changes = ChangeSet::calculation(self.model(), cells);
        let results = OrdMap::new();
        let (pending, outcomes) = self.expire(&content.model, &results);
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
    ) -> OrdMap<CellAddress, CalculatedValue> {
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
            let start = CellAddress {
                table,
                row: 0,
                column: 0,
            };
            let end = CellAddress {
                table,
                row: u32::MAX,
                column: u32::MAX,
            };
            if let Some(Object::Table(new)) = current
                && new.rows() == old.rows()
                && new.columns() == old.columns()
            {
                for cell in changes.cells.range(start..=end) {
                    if !old.same_value(new, cell.row, cell.column) {
                        results.remove(cell);
                    }
                }
            } else {
                for (cell, _) in self.results.range(start..=end) {
                    results.remove(cell);
                }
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
        let mut results = base.results.clone();
        let mut visited = BTreeSet::new();
        let mut changed = BTreeSet::new();
        for (address, mut value) in updates {
            checkpoint()?;
            if !visited.insert(address) {
                return Err(ModelError::DuplicateCell(address));
            }
            if calculation.withdrawn.contains(&address)
                && calculation.outcomes.contains_key(&address)
            {
                return Err(ModelError::InvalidCell(address));
            }
            let Object::Table(table) = base.model().object(address.table)? else {
                return Err(ModelError::InvalidCell(address));
            };
            if address.row >= table.rows() || address.column >= table.columns() {
                return Err(ModelError::InvalidCell(address));
            }
            if let Some(group) = table.formula_region(address.row, address.column)
                && group.fixed()
                && calculation.spills.get(&origin(group.range(address.table)))
                    != Some(&group.range(address.table))
            {
                return Err(ModelError::InvalidCell(address));
            }
            if matches!(value, CalculatedValue::Number(x) if !x.is_finite()) {
                return Err(ModelError::InvalidNumber(address));
            }
            base.model().apply_precision(address, &mut value)?;
            if base.result(address) != Some(&value) || !base.confirmed.contains(&address) {
                results.insert(address, value);
                changed.insert(address);
            }
        }
        checkpoint()?;
        let mut confirmed = base.confirmed.clone();
        let mut spills = base.spills.clone();
        let mut claimed = BTreeSet::new();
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
        for cell in visited {
            checkpoint()?;
            pending.remove(&cell);
            outcomes.remove(&cell);
            confirmed.insert(cell);
        }
        for cell in &pending {
            checkpoint()?;
            if outcomes.get(cell) != base.outcomes.get(cell) {
                changed.insert(*cell);
            }
            if outcomes.contains_key(cell) && results.remove(cell).is_some() {
                changed.insert(*cell);
            }
            if confirmed.remove(cell).is_some() {
                changed.insert(*cell);
            }
            if let Some(&range) = spills.get(cell) {
                for member in members(range).skip(1) {
                    checkpoint()?;
                    if confirmed.remove(&member).is_some() {
                        changed.insert(member);
                    }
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
        let state = self.check_round(&calculation)?;
        checkpoint()?;
        Ok(super::publish_with(state, next, room))
    }

    pub fn invalidate_external(&self, expected: Version) -> Result<Snapshot, ModelError> {
        let base = self.checked(expected)?.current.clone();
        let next = base.refreshed(increment(expected.external)?, base.content.clone(), None);
        Ok(publish(self.checked(expected)?, next))
    }
}
