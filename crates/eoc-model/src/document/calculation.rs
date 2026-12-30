use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard};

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

pub struct Calculation {
    base: Snapshot,
    round: u64,
    spills: BTreeMap<CellAddress, CellRange>,
    withdrawn: BTreeSet<CellAddress>,
    pending: OrdSet<CellAddress>,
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
}

impl Calculation {
    pub fn mark_pending(
        &mut self,
        inputs: impl IntoIterator<Item = CellAddress>,
    ) -> Result<(), ModelError> {
        let mut pending = self.pending.clone();
        for at in inputs {
            if !matches!(self.base.model().object(at.table)?,Object::Table(t) if t.formula(at.row,at.column).is_some())
            {
                return Err(ModelError::InvalidCell(at));
            }
            pending.insert(at);
        }
        self.pending = pending;
        Ok(())
    }

    pub fn withdraw(&mut self, anchor: CellAddress) -> Result<(), ModelError> {
        self.mark_pending([anchor])?;
        self.withdrawn.insert(anchor);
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
    pub fn pending_formulas(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.pending.iter().copied()
    }

    pub(super) fn expired_formulas(&self, model: &Model) -> OrdSet<CellAddress> {
        self.pending.iter().chain(self.confirmed.iter()).copied().filter(|at| matches!(model.object(at.table),Ok(Object::Table(t)) if t.formula(at.row,at.column).is_some())).collect()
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
            (self.model().formula_cache(*cell) != Some(value)).then_some((*cell, value))
        })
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

    pub(super) fn refreshed(&self, external: u64, content: Content, added: Option<&Model>) -> Self {
        let cells = self.results.keys().copied().collect();
        let mut changes = ChangeSet::calculation(self.model(), cells);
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
            pending: self.expired_formulas(&content.model),
            content,
            results: OrdMap::new(),
            spills: OrdMap::new(),
            confirmed: Default::default(),
            linked: if added.is_some() {
                self.linked.clone()
            } else {
                OrdMap::new()
            },
            recalculate_on_load: self.recalculate_on_load,
            changes: Arc::new(changes),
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
    pub fn begin_calculation(&self, expected: Version) -> Result<Calculation, ModelError> {
        let base = self.checked(expected)?.current.clone();
        base.model().check_complete()?;
        let mut state = self.checked(expected)?;
        let round = increment(state.issued_calculation)?;
        state.issued_calculation = round;
        Ok(Calculation {
            spills: BTreeMap::new(),
            withdrawn: BTreeSet::new(),
            pending: base.pending.clone(),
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
        for cell in visited {
            checkpoint()?;
            pending.remove(&cell);
            confirmed.insert(cell);
        }
        for cell in &pending {
            checkpoint()?;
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
            confirmed,
            linked: base.linked.clone(),
            recalculate_on_load: calculation.recalculate_on_load,
            changes: Arc::new(ChangeSet::calculation(base.model(), changed)),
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
        let state = self.check_round(&calculation)?;
        checkpoint()?;
        Ok(publish(state, next))
    }

    pub fn invalidate_external(&self, expected: Version) -> Result<Snapshot, ModelError> {
        let base = self.checked(expected)?.current.clone();
        let next = base.refreshed(increment(expected.external)?, base.content.clone(), None);
        Ok(publish(self.checked(expected)?, next))
    }
}
