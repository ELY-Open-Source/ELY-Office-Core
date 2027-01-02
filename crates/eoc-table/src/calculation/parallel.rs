use std::num::NonZeroUsize;

use eoc_model::CellMap;
use eoc_model::tasks::spread;

use super::*;
use crate::eval::block::{self, Scratch};
use crate::format::Culture;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockStats {
    pub layers: usize,
    pub blocks: usize,
    pub formulas: usize,
    pub max_threads: usize,
    pub max_formulas: usize,
    pub input_runs: usize,
    pub blank_inputs: usize,
    pub errors: usize,
}

fn eligible(model: &Model, engine: &Calculator, at: Address, limit: usize) -> Result<bool, Error> {
    let Some(Ok(code)) = engine.formulas.get(at) else {
        return Ok(false);
    };
    let inputs = engine.inputs(at);
    // A run that could not be evaluated as a whole is left to the general evaluator.
    if engine.formulas.single(at).is_none()
        || block::branches(&code)
        || !block::supports(&code, &inputs, limit)
        || engine.spills.contains_key(&at)
        || engine.scenarios.contains_key(&at)
        || matches!(
            table(model, at.table)?.formula_kind(at.row, at.column),
            Some(FormulaKind::DataTable | FormulaKind::Dynamic | FormulaKind::Array)
        )
    {
        return Ok(false);
    }
    for (index, &area) in inputs.iter().enumerate() {
        let reference = code.bound_reference(index);
        if reference.workbook.is_some()
            || reference.end_sheet.is_some()
            || reference.range(area.table) != Some(area)
            || reference
                .sheet
                .as_ref()
                .map_or(Some(at.table), |name| model.sheet_by_name(name))
                != Some(area.table)
        {
            return Ok(false);
        }
        let sheet = table(model, area.table)?;
        if !area.fits(sheet)
            || members(area).any(|cell| {
                engine.owners.contains_key(&cell)
                    || sheet
                        .formula_region(cell.row, cell.column)
                        .is_some_and(|g| g.fixed())
                    || engine.scenarios.values().any(|span| contains(*span, cell))
            })
        {
            return Ok(false);
        }
    }
    Ok(true)
}

struct Waiting {
    at: Address,
    count: usize,
}

impl Round<'_> {
    pub(super) fn evaluate_blocks(&mut self, engine: &mut Calculator) -> Result<(), Error> {
        if self.todo.len() < WIDTH {
            return Ok(());
        }
        let mut waiting = Vec::new();
        let mut edges = Vec::new();
        let mut ready = Vec::new();
        for (step, at) in self.todo.iter().enumerate() {
            pause(self.cancel, step)?;
            if !eligible(self.base.model(), engine, at, self.context.cell_limit)? {
                continue;
            }
            let start = edges.len();
            for input in engine.inputs(at).iter().copied().flat_map(members) {
                if engine.dirty.contains(&input) {
                    edges.push((input, waiting.len()));
                }
            }
            if start == edges.len() {
                ready.push(at);
            } else {
                waiting.push(Waiting {
                    at,
                    count: edges.len() - start,
                });
            }
        }
        if ready.is_empty() {
            return Ok(());
        }
        edges.sort_unstable();
        let mut next = Vec::new();
        let mut outputs = Vec::new();
        let mut scratch = Buffer::default();
        while !ready.is_empty() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            ready.sort_unstable_by_key(|at| (at.table, at.column, at.row));
            outputs.resize(ready.len(), Value::Blank);
            let layer = Layer {
                engine,
                base: self.base,
                culture: eval::culture(self.base.model(), self.context, &engine.region),
                updates: &self.updates,
                cancel: self.cancel,
            };
            layer.run(
                &ready,
                &mut outputs,
                engine.threads(self.base),
                &mut scratch,
                &mut self.blocks,
            )?;
            for (&at, value) in ready.iter().zip(outputs.drain(..)) {
                engine.dirty.remove(&at);
                self.evaluated.insert(at);
                self.updates.insert(at, value);
                let start = edges.partition_point(|&(input, _)| input < at);
                for &(_, i) in edges[start..].iter().take_while(|&&(input, _)| input == at) {
                    let item = &mut waiting[i];
                    item.count -= 1;
                    if item.count == 0 {
                        next.push(item.at);
                    }
                }
            }
            self.report(self.evaluated.len());
            ready.clear();
            std::mem::swap(&mut ready, &mut next);
        }
        Ok(())
    }
}

struct Layer<'a> {
    engine: &'a Calculator,
    base: &'a Snapshot,
    culture: Culture,
    updates: &'a CellMap<Value>,
    cancel: &'a AtomicBool,
}

#[derive(Default)]
struct Buffer {
    reads: Vec<(Address, usize)>,
    inputs: Vec<Value>,
    runs: usize,
    blanks: usize,
    errors: usize,
}

impl BlockStats {
    fn add(&mut self, buffer: &mut Buffer) {
        self.input_runs += std::mem::take(&mut buffer.runs);
        self.blank_inputs += std::mem::take(&mut buffer.blanks);
        self.errors += std::mem::take(&mut buffer.errors);
    }
}

impl Layer<'_> {
    fn run(
        &self,
        ready: &[Address],
        output: &mut [Value],
        threads: NonZeroUsize,
        work: &mut Buffer,
        stats: &mut BlockStats,
    ) -> Result<(), Error> {
        let width = self.engine.block_size.map_or(WIDTH, NonZeroUsize::get);
        let blocks = ready.chunks(width).zip(output.chunks_mut(width));
        stats.max_formulas = stats.max_formulas.max(width.min(ready.len()));
        stats.layers += 1;
        stats.formulas += ready.len();
        stats.blocks += blocks.len();
        let done = spread(threads, blocks, work, |buffer, (cells, results)| {
            self.evaluate(cells, results, buffer)
        })?;
        stats.max_threads = stats.max_threads.max(done.threads);
        stats.add(work);
        for mut buffer in done.helpers {
            stats.add(&mut buffer);
        }
        Ok(())
    }

    fn evaluate(
        &self,
        batch: &[Address],
        results: &mut [Value],
        work: &mut Buffer,
    ) -> Result<(), Error> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let mut scratch = Scratch::default();
        let mut offsets = vec![0; batch.len() + 1];
        work.reads.clear();
        for (i, &at) in batch.iter().enumerate() {
            for input in self.engine.inputs(at).iter().copied().flat_map(members) {
                work.reads.push((input, work.reads.len()));
            }
            offsets[i + 1] = work.reads.len();
        }
        self.gather(work)?;
        for (i, (&at, target)) in batch.iter().zip(results).enumerate() {
            let code = self.engine.formulas.single(at);
            let code = code
                .and_then(|f| f.as_ref().ok())
                .ok_or(ModelError::InvalidCell(at))?;
            let inputs = &work.inputs[offsets[i]..offsets[i + 1]];
            (*target, _) = scratch.apply(code, inputs, self.culture);
            self.base.model().apply_precision(at, target)?;
            work.errors += usize::from(matches!(target, Value::Error(_)));
        }
        Ok(())
    }

    fn gather(&self, work: &mut Buffer) -> Result<(), Error> {
        work.inputs.clear();
        work.inputs.resize(work.reads.len(), Value::Blank);
        let vertical = work
            .reads
            .first()
            .zip(work.reads.last())
            .is_some_and(|(a, b)| a.0.row != b.0.row);
        let key = |at: Address| {
            if vertical {
                (at.table, at.column, at.row)
            } else {
                (at.table, at.row, at.column)
            }
        };
        work.reads.sort_unstable_by_key(|&(at, _)| key(at));
        let mut remaining = work.reads.as_slice();
        while let Some(&(first, _)) = remaining.first() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let mut last = first;
            let mut past = 1;
            while let Some(&(at, _)) = remaining.get(past) {
                let (sheet, outer, pos) = key(at);
                let (_, line, prev) = key(last);
                if sheet != first.table || line != outer || pos > prev + 1 {
                    break;
                }
                last = at;
                past += 1;
            }
            let (mut run, tail) = remaining.split_at(past);
            remaining = tail;
            let sheet = table(self.base.model(), first.table)?;
            let mut data = sheet
                .inputs_in(first.row..last.row + 1, first.column..last.column + 1)
                .peekable();
            work.runs += 1;
            while let Some(&(cell, _)) = run.first() {
                let mut value = if self.engine.formulas.contains(cell) {
                    self.updates
                        .get(&cell)
                        .or_else(|| self.base.result(cell))
                        .cloned()
                        .ok_or(ModelError::InvalidCell(cell))?
                } else if let Some((_, mut value)) =
                    data.next_if(|(k, _)| *k == (cell.row, cell.column))
                {
                    self.base.model().apply_precision(cell, &mut value)?;
                    value
                } else {
                    Value::Blank
                };
                block::normalize(&mut value);
                let len = run.partition_point(|&(at, _)| at == cell);
                work.blanks += usize::from(value == Value::Blank) * len;
                for &(_, slot) in &run[..len - 1] {
                    work.inputs[slot] = value.clone();
                }
                work.inputs[run[len - 1].1] = value;
                run = &run[len..];
            }
        }
        Ok(())
    }
}
