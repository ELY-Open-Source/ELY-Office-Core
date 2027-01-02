//! Evaluates runs of filled formulas, one 64-row strip at a time, in the order of their inputs.
use std::collections::HashMap;
use std::num::NonZeroUsize;

use eoc_model::tasks::spread;
use eoc_model::{BLOCK_ROWS, CellMap, CellSet, ObjectId};

use super::formulas::{Run, Strip, bits, window};
use super::*;
use crate::eval::block::{self, Scratch};
use crate::format::Culture;

/// Threads cost more than they save on fewer strips. An explicit thread count is always used.
const STRIPS_PER_THREAD: usize = 16;

struct Unit<'a> {
    run: &'a Run,
    strip: Strip,
}

struct Output {
    values: Vec<Value>,
    /// For each input, the rows that read it. Empty when every row reads every input.
    reads: Vec<u64>,
    /// Lines of consecutive cells that were read, one per column of each input row.
    runs: usize,
    blanks: usize,
    errors: usize,
}

/// What one thread keeps between its batches.
#[derive(Default)]
struct Strand {
    cells: Vec<Value>,
    found: Vec<(usize, Vec<Output>)>,
}

type Place = (ObjectId, u32, u32);

fn place(strip: Strip) -> Place {
    (strip.table, strip.column, strip.first_row)
}

/// The strips an input of the unit reads.
fn sources(unit: &Unit<'_>, input: usize, mut visit: impl FnMut(Strip)) {
    let span = unit.strip.span();
    let first = unit.run.area(input, span.start);
    let last = unit.run.area(input, span.end - 1);
    let rows = first.first_row..last.rows().end;
    for column in first.columns() {
        for index in rows.start / BLOCK_ROWS..=(rows.end - 1) / BLOCK_ROWS {
            let first_row = index * BLOCK_ROWS;
            visit(Strip {
                table: first.table,
                column,
                first_row,
                rows: window(first_row, &rows),
            });
        }
    }
}

struct Plan<'a> {
    units: Vec<Unit<'a>>,
    waiting: Vec<u32>,
    // Finished unit and the unit that waits for it, in order.
    edges: Vec<(u32, u32)>,
    ready: Vec<u32>,
}

impl<'a> Plan<'a> {
    fn new(engine: &'a Calculator, model: &Model, todo: &CellSet, limit: usize) -> Option<Self> {
        let mut units = Vec::new();
        for strip in todo.strips() {
            let strip = Strip {
                table: strip.table,
                column: strip.column,
                first_row: strip.first_row,
                rows: strip.rows,
            };
            for run in engine.formulas.runs_in(strip) {
                let rows = strip.rows & window(strip.first_row, &run.rows);
                let cells = run
                    .inputs
                    .iter()
                    .map(|i| i.area.row_count * i.area.column_count);
                if rows != 0 && cells.sum::<u32>() as usize <= limit {
                    let strip = Strip { rows, ..strip };
                    units.push(Unit { run, strip });
                }
            }
        }
        if units.is_empty() {
            return None;
        }
        let mut index = HashMap::<Place, Vec<u32>>::with_capacity(units.len());
        for (id, unit) in units.iter().enumerate() {
            index.entry(place(unit.strip)).or_default().push(id as u32);
        }
        let mut waiting = vec![0; units.len()];
        let mut edges = Vec::new();
        let mut ready = Vec::new();
        for (id, unit) in units.iter().enumerate() {
            let first = edges.len();
            let mut possible = engine.plain_inputs(model, unit.run, unit.strip.span());
            for input in 0..unit.run.inputs.len() {
                sources(unit, input, |source| {
                    let mut blocked = source.rows
                        & engine
                            .dirty
                            .rows(source.table, source.first_row, source.column);
                    if blocked == 0 {
                        return;
                    }
                    for &other in index.get(&place(source)).into_iter().flatten() {
                        let rows = units[other as usize].strip.rows & blocked;
                        blocked &= !rows;
                        // Rows are evaluated from top to bottom, so a unit may read its own rows above.
                        let above = unit.run.inputs[input].follows
                            && unit.run.area(input, unit.run.rows.start).rows().end
                                <= unit.run.rows.start;
                        if other as usize != id {
                            if rows != 0 {
                                edges.push((other, id as u32));
                            }
                        } else if rows != 0 && !above {
                            possible = false;
                        }
                    }
                    possible &= blocked == 0;
                });
            }
            waiting[id] = (edges.len() - first) as u32;
            if !possible {
                waiting[id] = u32::MAX;
            } else if waiting[id] == 0 {
                ready.push(id as u32);
            }
        }
        edges.sort_unstable();
        Some(Self {
            units,
            waiting,
            edges,
            ready,
        })
    }

    fn finish(&mut self, done: &[u32]) {
        self.ready.clear();
        for &id in done {
            let start = self.edges.partition_point(|&(from, _)| from < id);
            for &(_, next) in self.edges[start..].iter().take_while(|e| e.0 == id) {
                let count = &mut self.waiting[next as usize];
                if *count == u32::MAX {
                    continue;
                }
                *count -= 1;
                if *count == 0 {
                    self.ready.push(next);
                }
            }
        }
    }
}

impl Calculator {
    /// Spills, arrays and data tables own cells that a strip cannot read directly.
    fn plain_inputs(&self, model: &Model, run: &Run, span: std::ops::Range<u32>) -> bool {
        let areas = || {
            (0..run.inputs.len()).map(|input| {
                let first = run.area(input, span.start);
                let last = run.area(input, span.end - 1);
                CellRange {
                    row_count: last.rows().end - first.first_row,
                    ..first
                }
            })
        };
        (self.spills.is_empty()
            || areas().all(|area| self.spills.values().all(|&spill| !overlaps(spill, area))))
            && (self.scenarios.is_empty()
                || areas().all(|area| self.scenarios.values().all(|&own| !overlaps(own, area))))
            && areas().all(|area| {
                table(model, area.table).is_ok_and(|sheet| {
                    area.fits(sheet)
                        && sheet
                            .formula_regions()
                            .iter()
                            .all(|r| !r.fixed() || !overlaps(r.range(area.table), area))
                })
            })
    }
}

struct Layer<'a> {
    engine: &'a Calculator,
    base: &'a Snapshot,
    updates: &'a CellMap<Value>,
    cancel: &'a AtomicBool,
    precise: bool,
    culture: Culture,
}

impl Layer<'_> {
    /// Values of the masked rows, whether stored, calculated before or calculated in this round.
    fn read(&self, strip: Strip, mut emit: impl FnMut(u32, Value)) -> Result<(), Error> {
        let model = self.base.model();
        let formulas = strip.rows
            & self
                .engine
                .formulas
                .cells()
                .rows(strip.table, strip.first_row, strip.column);
        if formulas != 0 {
            let new = self
                .updates
                .strip(strip.table, strip.first_row, strip.column);
            let old = self
                .base
                .results()
                .strip(strip.table, strip.first_row, strip.column);
            for bit in bits(formulas) {
                let row = strip.first_row + bit;
                let value = new
                    .and_then(|s| s.get(row))
                    .or_else(|| old.and_then(|s| s.get(row)))
                    .ok_or(ModelError::InvalidCell(Address {
                        table: strip.table,
                        row,
                        column: strip.column,
                    }))?;
                emit(row, value.clone());
            }
        }
        let sheet = table(model, strip.table)?;
        let stored = strip.rows & !formulas;
        for (row, mut value) in sheet.inputs_at(strip.first_row, strip.column, stored) {
            if !self.precise {
                let cell = Address {
                    table: strip.table,
                    row,
                    column: strip.column,
                };
                model.apply_precision(cell, &mut value)?;
            }
            emit(row, value);
        }
        Ok(())
    }

    fn evaluate(&self, unit: &Unit<'_>, cells: &mut Vec<Value>) -> Result<Output, Error> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let (run, strip) = (unit.run, unit.strip);
        let span = strip.span();
        let rows = (span.end - span.start) as usize;
        let sizes = run
            .inputs
            .iter()
            .map(|i| (i.area.row_count * i.area.column_count) as usize);
        let width: usize = sizes.sum();
        cells.clear();
        cells.resize(width * rows, Value::Blank);
        // A unit that reads its own rows takes them as soon as they are known.
        let mut own = Vec::new();
        let mut first_slot = 0;
        for (input, item) in run.inputs.iter().enumerate() {
            let area = run.area(input, span.start);
            for step in 0..item.area.row_count {
                for column in 0..item.area.column_count {
                    let slot = first_slot + (step * item.area.column_count + column) as usize;
                    let top = area.first_row + step;
                    let source = (area.table, area.first_column + column);
                    if item.follows && source == (run.table, run.column) {
                        own.push((slot, i64::from(span.start) - i64::from(top)));
                    }
                    let count = if item.follows { rows as u32 } else { 1 };
                    let lines = top..top + count;
                    for index in lines.start / BLOCK_ROWS..=(lines.end - 1) / BLOCK_ROWS {
                        let first_row = index * BLOCK_ROWS;
                        let mut wanted = window(first_row, &lines);
                        if own.last().is_some_and(|&(s, _)| s == slot)
                            && first_row == strip.first_row
                        {
                            wanted &= !strip.rows;
                        }
                        let source = Strip {
                            table: source.0,
                            column: source.1,
                            first_row,
                            rows: wanted,
                        };
                        self.read(source, |row, mut value| {
                            block::normalize(&mut value);
                            cells[(row - top) as usize * width + slot] = value;
                        })?;
                    }
                    if !item.follows {
                        for row in 1..rows {
                            cells[row * width + slot] = cells[slot].clone();
                        }
                    }
                }
            }
            first_slot += (item.area.row_count * item.area.column_count) as usize;
        }
        let mut scratch = Scratch::default();
        let mut output = Output {
            values: Vec::with_capacity(strip.rows.count_ones() as usize),
            reads: vec![0; if run.branches { run.inputs.len() } else { 0 }],
            runs: width,
            blanks: 0,
            errors: 0,
        };
        for bit in bits(strip.rows) {
            let row = strip.first_row + bit;
            let line = (row - span.start) as usize;
            for &(slot, above) in &own {
                let source_bit = i64::from(bit) - above;
                if (0..64).contains(&source_bit) && strip.rows >> source_bit & 1 == 1 {
                    let known = strip.rows & ((1 << source_bit) - 1);
                    let mut value = output.values[known.count_ones() as usize].clone();
                    block::normalize(&mut value);
                    cells[line * width + slot] = value;
                }
            }
            let inputs = &cells[line * width..][..width];
            output.blanks += inputs.iter().filter(|v| **v == Value::Blank).count();
            let (mut value, read) = scratch.apply(&run.code, inputs, self.culture);
            if !self.precise {
                let cell = Address {
                    table: run.table,
                    row,
                    column: run.column,
                };
                self.base.model().apply_precision(cell, &mut value)?;
            }
            output.errors += usize::from(matches!(value, Value::Error(_)));
            output.values.push(value);
            for (input, rows) in output.reads.iter_mut().enumerate() {
                *rows |= u64::from(read >> input & 1) << bit;
            }
        }
        Ok(output)
    }

    /// The outputs in the order of `ready`, taken in batches, and the number of threads that shared them.
    fn run(
        &self,
        units: &[Unit<'_>],
        ready: &[u32],
        threads: NonZeroUsize,
        batch: usize,
    ) -> Result<(Vec<Output>, usize), Error> {
        let mut own = Strand::default();
        let parts = ready.chunks(batch).enumerate();
        let done = spread(threads, parts, &mut own, |strand, (index, part)| {
            let outputs: Result<Vec<_>, Error> = part
                .iter()
                .map(|&id| self.evaluate(&units[id as usize], &mut strand.cells))
                .collect();
            strand.found.push((index, outputs?));
            Ok(())
        })?;
        let mut parts = own.found;
        parts.extend(done.helpers.into_iter().flat_map(|strand| strand.found));
        parts.sort_unstable_by_key(|(index, _)| *index);
        let outputs = parts.into_iter().flat_map(|(_, part)| part).collect();
        Ok((outputs, done.threads))
    }
}

impl Round<'_> {
    /// Evaluates every strip whose inputs are known or become known here. Others stay dirty.
    pub(super) fn evaluate_fills(
        &mut self,
        engine: &mut Calculator,
        roots: &CellSet,
    ) -> Result<(), Error> {
        // A few formulas are evaluated one by one.
        if roots.len() < BLOCK_ROWS as usize {
            return Ok(());
        }
        let todo = roots.common(&engine.dirty);
        let limit = self.context.cell_limit;
        let Some(mut plan) = Plan::new(engine, self.base.model(), &todo, limit) else {
            return Ok(());
        };
        let mut done = CellSet::new();
        let mut reads = Vec::new();
        while !plan.ready.is_empty() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let ready = std::mem::take(&mut plan.ready);
            let useful = match engine.parallelism {
                Some(_) => ready.len(),
                None => ready.len().div_ceil(STRIPS_PER_THREAD),
            };
            let threads = engine.threads_for(self.base, useful);
            let layer = Layer {
                engine,
                base: self.base,
                updates: &self.updates,
                cancel: self.cancel,
                precise: self.base.model().calculation_settings().full_precision,
                culture: eval::culture(self.base.model(), self.context, &engine.region),
            };
            // Other tasks get the slot between batches, so a long layer is cut into short ones.
            let batch = match engine.block_size {
                Some(n) => n.get().div_ceil(BLOCK_ROWS as usize).min(ready.len()),
                None => ready
                    .len()
                    .div_ceil(threads.get() * 4)
                    .clamp(1, STRIPS_PER_THREAD),
            };
            let taken = batch * BLOCK_ROWS as usize;
            self.blocks.max_formulas = self.blocks.max_formulas.max(taken);
            let (outputs, threads) = layer.run(&plan.units, &ready, threads, batch)?;
            self.blocks.layers += 1;
            self.blocks.blocks += ready.len();
            self.blocks.max_threads = self.blocks.max_threads.max(threads);
            for (&id, output) in ready.iter().zip(outputs) {
                let Unit { run, strip } = plan.units[id as usize];
                self.blocks.formulas += output.values.len();
                self.blocks.input_runs += output.runs;
                self.blocks.blank_inputs += output.blanks;
                self.blocks.errors += output.errors;
                if !output.reads.is_empty() {
                    reads.push((run.key(), strip, output.reads));
                }
                done.insert_rows(strip.table, strip.first_row, strip.column, strip.rows);
                self.updates.put(
                    strip.table,
                    strip.first_row,
                    strip.column,
                    strip.rows,
                    output.values,
                );
            }
            plan.finish(&ready);
            self.report(done.len());
        }
        for (key, strip, masks) in reads {
            if let Some(run) = engine.formulas.run_mut(key) {
                for (input, rows) in masks.into_iter().enumerate() {
                    run.set_live(strip.first_row, input, strip.rows, rows);
                }
            }
        }
        engine.dirty.subtract(&done);
        self.evaluated.merge(&done);
        Ok(())
    }
}
