//! Reads formulas in blocks and joins consecutive rows that repeat one formula.
use std::thread;

use super::formulas::{LEAST, Run, Segment};
use super::*;
use eoc_model::{ObjectId, Table};

/// Reading fewer strips on one thread is faster than starting another.
const STRIPS_PER_THREAD: usize = 32;

fn strips(id: ObjectId, sheet: &Table, only: Option<&CellSet>) -> Vec<Strip> {
    let mut found = Vec::new();
    match only {
        None => {
            for first_row in sheet.block_rows() {
                let columns = sheet.kind_columns(CellKind::Formula, first_row);
                found.extend(columns.map(|(column, rows)| Strip {
                    table: id,
                    column,
                    first_row,
                    rows,
                }));
            }
        }
        Some(cells) => found.extend(cells.strips().filter(|s| s.table == id).map(|s| Strip {
            table: id,
            column: s.column,
            first_row: s.first_row,
            rows: s.rows & sheet.kind_rows(CellKind::Formula, s.first_row, s.column),
        })),
    }
    found.sort_unstable_by_key(|s| (s.column, s.first_row));
    found
}

impl Calculator {
    /// Installs all formulas, or only those in the given cells. None of them may be installed yet.
    pub(super) fn load(
        &mut self,
        snapshot: &Snapshot,
        only: Option<&CellSet>,
        cancel: &AtomicBool,
    ) -> Result<(), Error> {
        let model = snapshot.model();
        for &id in model
            .order()
            .iter()
            .filter(|&&id| model.sheet(id).is_some())
        {
            let sheet = table(model, id)?;
            let strips = strips(id, sheet, only);
            let segments = self.segments(snapshot, sheet, &strips, cancel)?;
            for segment in segments {
                let read = usize::from(!segment.shared);
                self.reused += segment.rows.len() - read;
                self.parsed += read;
                let long = segment.rows.end - segment.rows.start >= LEAST;
                let place = (segment.table, segment.column);
                if long
                    && let Ok(code) = &segment.code
                    && let Some(run) = Run::new(model, place, segment.rows.clone(), code.clone())
                    && self.unnamed(model, &run)
                {
                    self.trees += run.code.own_bytes();
                    for s in run.strips() {
                        self.dirty
                            .insert_rows(s.table, s.first_row, s.column, s.rows);
                    }
                    self.formulas.insert_run(run);
                    self.settle(snapshot)?;
                    continue;
                }
                for row in segment.rows.clone() {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    let cell = Address {
                        table: segment.table,
                        row,
                        column: segment.column,
                    };
                    self.install_parsed(model, cell, segment.formula(row));
                    self.settle_block(snapshot)?;
                }
            }
        }
        Ok(())
    }

    /// A defined name may hide a function, which only the general evaluator resolves.
    pub(super) fn unnamed(&self, model: &Model, run: &Run) -> bool {
        let at = Address {
            table: run.table,
            row: run.rows.start,
            column: run.column,
        };
        let binding = dependencies::Binding::read(model, at, &run.code);
        binding.areas.iter().eq(run.inputs.iter().map(|i| &i.area)) && binding.is_direct()
    }

    fn segments(
        &self,
        snapshot: &Snapshot,
        sheet: &Table,
        strips: &[Strip],
        cancel: &AtomicBool,
    ) -> Result<Vec<Segment>, Error> {
        let pause = || {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            Ok(())
        };
        let wanted = strips.len().div_ceil(STRIPS_PER_THREAD);
        let threads = self.threads(snapshot)?.min(wanted);
        if threads <= 1 {
            return Segment::read(sheet, strips, pause);
        }
        let parts = thread::scope(|scope| {
            let mut handles = Vec::with_capacity(threads);
            for part in strips.chunks(strips.len().div_ceil(threads)) {
                let handle = thread::Builder::new()
                    .spawn_scoped(scope, move || Segment::read(sheet, part, pause))
                    .map_err(|error| Error::Thread(error.kind()))?;
                handles.push(handle);
            }
            handles
                .into_iter()
                .map(|handle| handle.join().map_err(|_| Error::ThreadPanicked)?)
                .collect::<Result<Vec<_>, Error>>()
        })?;
        Ok(Segment::join(parts, sheet))
    }

    pub(super) fn threads(&self, snapshot: &Snapshot) -> Result<usize, Error> {
        let threads = match self.parallelism {
            Some(n) => n.get(),
            None => thread::available_parallelism()
                .map_err(|e| Error::Thread(e.kind()))?
                .get(),
        };
        Ok(match snapshot.scope() {
            Some(scope) => scope.ledger().batch(threads),
            None => threads,
        })
    }
}
