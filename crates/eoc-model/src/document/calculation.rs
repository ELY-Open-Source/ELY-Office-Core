use std::collections::BTreeSet;
use std::sync::{Arc, MutexGuard};

use perennial::OrdMap;

use super::{ChangeKind, Content, Document, Snapshot, State, Version, increment, publish};
use crate::{CellAddress, ChangeSet, Model, ModelError, Object};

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
    recalculate_on_load: Option<bool>,
}

impl Model {
    pub fn formula_cache(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.formula_cache.get(&cell).and_then(Option::as_ref)
    }

    pub fn record_recalculate_on_load(&mut self, enabled: bool) {
        self.recalculate_on_load = Some(enabled);
    }
}

impl Calculation {
    pub fn set_recalculate_on_load(&mut self, enabled: bool) {
        self.recalculate_on_load =
            (self.base.model().recalculate_on_load != Some(enabled)).then_some(enabled);
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.base
    }

    pub fn round(&self) -> u64 {
        self.round
    }
}

impl Snapshot {
    pub fn recalculate_on_load(&self) -> Option<bool> {
        self.recalculate_on_load
    }

    pub fn calculated_cells(&self) -> impl Iterator<Item = (CellAddress, &CalculatedValue)> {
        self.results.iter().filter_map(|(cell, value)| {
            (self.model().formula_cache(*cell) != Some(value)).then_some((*cell, value))
        })
    }

    pub fn result(&self, cell: CellAddress) -> Option<&CalculatedValue> {
        self.results.get(&cell)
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
            content,
            results: OrdMap::new(),
            confirmed: Default::default(),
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
                    fn input(table: &crate::Table, cell: CellAddress) -> (&str, u32, u32) {
                        table
                            .cell(cell.row, cell.column)
                            .map_or(("", 1, 1), |c| (c.text.as_str(), c.row_span, c.column_span))
                    }
                    if input(old, *cell) != input(new, *cell) {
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
        drop(self.check_round(&calculation)?);
        let base = &calculation.base;
        let mut results = base.results.clone();
        let mut visited = BTreeSet::new();
        let mut changed = BTreeSet::new();
        for (address, value) in updates {
            if !visited.insert(address) {
                return Err(ModelError::DuplicateCell(address));
            }
            let Object::Table(table) = base.model().object(address.table)? else {
                return Err(ModelError::InvalidCell(address));
            };
            if address.row >= table.rows() || address.column >= table.columns() {
                return Err(ModelError::InvalidCell(address));
            }
            if matches!(value, CalculatedValue::Number(x) if !x.is_finite()) {
                return Err(ModelError::InvalidNumber(address));
            }
            if base.result(address) != Some(&value) || !base.confirmed.contains(&address) {
                results.insert(address, value);
                changed.insert(address);
            }
        }
        let mut confirmed = base.confirmed.clone();
        confirmed.extend(visited);
        let next = Snapshot {
            version: Version {
                calculation: calculation.round,
                ..base.version
            },
            previous: base.version,
            kind: ChangeKind::Calculation,
            content: base.content.clone(),
            results,
            confirmed,
            recalculate_on_load: calculation.recalculate_on_load,
            changes: Arc::new(ChangeSet::calculation(base.model(), changed)),
        };
        base.model()
            .check_calculation(&next.changes)
            .inspect_err(|error| {
                eprintln!(
                    "stage=calculation_check revision={} round={} code={error:?}",
                    base.version.revision, calculation.round
                );
            })?;
        Ok(publish(self.check_round(&calculation)?, next))
    }

    pub fn invalidate_external(&self, expected: Version) -> Result<Snapshot, ModelError> {
        let base = self.checked(expected)?.current.clone();
        let next = base.refreshed(increment(expected.external)?, base.content.clone(), None);
        Ok(publish(self.checked(expected)?, next))
    }
}
