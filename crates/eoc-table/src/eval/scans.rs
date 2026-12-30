//! Read-only indexes for a single calculation round. Speculative work never spends a formula's read budget.
use std::collections::HashMap;
use std::sync::Arc;

use crate::calculation::overlaps;
use eoc_model::CellKind;

use super::{CellRange, Engine, EvalError, MAX_BYTES, Result, Value, aggregate, lookup, scalar};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub lookup_builds: usize,
    pub lookup_hits: usize,
    pub aggregate_builds: usize,
    pub aggregate_hits: usize,
    /// Physical input values read to build immutable range indexes, before reuse.
    pub cells_read: usize,
}

#[derive(Default)]
pub(crate) struct Scans {
    pub(crate) stats: ScanStats,
    sources: HashMap<CellRange, Option<Arc<Source>>>,
    pub(super) lookups: lookup::Indexes,
    pub(super) aggregates: aggregate::Indexes,
    used: usize,
}

impl Scans {
    pub(crate) fn resize(&mut self, before: Option<CellRange>, after: Option<CellRange>) {
        // A previously empty position may become a spill member later in the same round.
        if before
            .into_iter()
            .chain(after)
            .any(|span| self.sources.keys().any(|&area| overlaps(area, span)))
        {
            *self = Self {
                stats: self.stats,
                ..Self::default()
            };
        }
    }

    pub(super) fn available(&self) -> usize {
        MAX_BYTES - self.used
    }

    pub(super) fn reserve(&mut self, bytes: usize) -> bool {
        if bytes > self.available() {
            return false;
        }
        self.used += bytes;
        true
    }
}

pub(super) struct Source {
    pub cells: Vec<(u64, Value)>,
}

pub(super) fn payload(value: &Value) -> usize {
    match value {
        Value::Text(text) | Value::Error(text) => text.len(),
        _ => 0,
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Cost {
    pub reads: usize,
    pub bytes: usize,
    pub steps: usize,
}

impl Cost {
    pub fn spend(self, engine: &mut Engine<'_>) -> Result<()> {
        engine.reads = engine
            .reads
            .checked_sub(self.reads)
            .ok_or(EvalError::Limit)?;
        engine.charge(self.bytes)?;
        engine.steps(self.steps)
    }
}

impl Engine<'_> {
    pub(super) fn source_index(&mut self, area: CellRange) -> Option<Arc<Source>> {
        if self.evaluating_criteria
            || !self.probed.is_empty()
            || self.linked.contains_key(&area.table)
        {
            return None;
        }
        let scans = self.scans.as_deref_mut()?;
        if let Some(found) = scans.sources.get(&area) {
            return found.clone();
        }
        if !scans.reserve(128) {
            return None;
        }
        let limit = scans.available();
        let source = self.read_constants(area, limit);
        let scans = self.scans.as_deref_mut()?;
        let source = source.and_then(|(data, bytes)| {
            scans.stats.cells_read += data.cells.len();
            scans.reserve(bytes).then(|| Arc::new(data))
        });
        scans.sources.insert(area, source.clone());
        source
    }

    fn read_constants(&mut self, area: CellRange, limit: usize) -> Option<(Source, usize)> {
        let sheet = super::table(self.model, area.table).ok()?;
        let addresses = (self.occupied)(area).ok()?;
        let mut bytes = addresses.len().checked_mul(size_of::<(u64, Value)>())?;
        if bytes > limit || addresses.len() > self.context.cell_limit {
            return None;
        }
        // In Round::occupied a blank among occupied addresses belongs to a spill. Never read ahead through a formula.
        if addresses.iter().any(|at| {
            matches!(
                sheet.cell_kind(at.row, at.column),
                CellKind::Formula | CellKind::Blank
            )
        }) {
            return None;
        }
        let mut cells = Vec::new();
        cells.try_reserve_exact(addresses.len()).ok()?;
        for at in addresses {
            let raw = (self.read)(at).ok()?;
            let value = match raw {
                Value::Number(n) => scalar::number(n),
                other => other,
            };
            bytes = bytes.checked_add(payload(&value))?;
            if bytes > limit {
                return None;
            }
            let offset = u64::from(at.row - area.first_row) * u64::from(area.column_count)
                + u64::from(at.column - area.first_column);
            if cells.last().is_some_and(|(last, _)| *last >= offset) {
                return None;
            }
            cells.push((offset, value));
        }
        Some((Source { cells }, bytes))
    }
}
