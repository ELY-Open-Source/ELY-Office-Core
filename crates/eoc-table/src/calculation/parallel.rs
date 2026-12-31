use std::thread;

use super::*;
use crate::eval::block::{self, Scratch};

const WIDTH: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockStats {
    pub layers: usize,
    pub blocks: usize,
    pub formulas: usize,
    pub max_threads: usize,
    pub input_runs: usize,
    pub blank_inputs: usize,
    pub errors: usize,
}

fn eligible(model: &Model, engine: &Calculator, at: Address, limit: usize) -> Result<bool, Error> {
    let Some(Ok(code)) = engine.formulas.get(&at) else {
        return Ok(false);
    };
    let inputs = engine.index.inputs(at);
    if !block::supports(code, inputs, limit)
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
    pub(super) fn evaluate_blocks(
        &mut self,
        engine: &mut Calculator,
        roots: &BTreeSet<Address>,
    ) -> Result<(), Error> {
        if roots.len() < WIDTH {
            return Ok(());
        }
        let mut waiting = Vec::new();
        let mut edges = Vec::new();
        let mut ready = Vec::new();
        for &at in roots {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if !engine.dirty.contains(&at)
                || !eligible(self.base.model(), engine, at, self.context.cell_limit)?
            {
                continue;
            }
            let start = edges.len();
            for input in engine.index.inputs(at).iter().copied().flat_map(members) {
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
        let threads = match engine.parallelism {
            Some(n) => n.get(),
            None => thread::available_parallelism()
                .map_err(|e| Error::Thread(e.kind()))?
                .get(),
        };
        let threads = match self.base.scope() {
            Some(scope) => scope.ledger().batch(threads),
            None => threads,
        };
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
                updates: &self.updates,
                cancel: self.cancel,
            };
            layer.run(
                &ready,
                &mut outputs,
                threads,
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
            ready.clear();
            std::mem::swap(&mut ready, &mut next);
        }
        Ok(())
    }
}

struct Layer<'a> {
    engine: &'a Calculator,
    base: &'a Snapshot,
    updates: &'a BTreeMap<Address, Value>,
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
        threads: usize,
        work: &mut Buffer,
        stats: &mut BlockStats,
    ) -> Result<(), Error> {
        let blocks = ready.len().div_ceil(WIDTH);
        let workers = threads.min(blocks);
        stats.layers += 1;
        stats.formulas += ready.len();
        stats.blocks += blocks;
        stats.max_threads = stats.max_threads.max(workers);
        if workers == 1 {
            self.partition(ready, output, work)?;
            stats.add(work);
            return Ok(());
        }
        thread::scope(|scope| {
            let mut handles = Vec::with_capacity(workers - 1);
            let mut rest = output;
            let mut first = 0;
            for index in 0..workers - 1 {
                let len = (blocks / workers + usize::from(index < blocks % workers)) * WIDTH;
                let (target, tail) = rest.split_at_mut(len);
                rest = tail;
                let cells = &ready[first..first + len];
                first += len;
                let handle = thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        let mut buffer = Buffer::default();
                        self.partition(cells, target, &mut buffer)?;
                        Ok::<_, Error>(buffer)
                    })
                    .map_err(|error| Error::Thread(error.kind()))?;
                handles.push(handle);
            }
            let last = self.partition(&ready[first..], rest, work);
            for handle in handles {
                let mut buffer = handle.join().map_err(|_| Error::ThreadPanicked)??;
                stats.add(&mut buffer);
            }
            last?;
            stats.add(work);
            Ok(())
        })
    }
}

impl Layer<'_> {
    fn partition(
        &self,
        cells: &[Address],
        output: &mut [Value],
        work: &mut Buffer,
    ) -> Result<(), Error> {
        let mut scratch = Scratch::default();
        let locale = self.engine.locale;
        let mut offsets = [0; WIDTH + 1];
        for (batch, results) in cells.chunks(WIDTH).zip(output.chunks_mut(WIDTH)) {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            work.reads.clear();
            for (i, &at) in batch.iter().enumerate() {
                for input in self
                    .engine
                    .index
                    .inputs(at)
                    .iter()
                    .copied()
                    .flat_map(members)
                {
                    work.reads.push((input, work.reads.len()));
                }
                offsets[i + 1] = work.reads.len();
            }
            self.gather(work)?;
            for (i, (&at, target)) in batch.iter().zip(results).enumerate() {
                let code = self.engine.formulas[&at]
                    .as_ref()
                    .map_err(|_| ModelError::InvalidCell(at))?;
                *target = scratch.apply(code, &work.inputs[offsets[i]..offsets[i + 1]], locale);
                self.base.model().apply_precision(at, target)?;
                work.errors += usize::from(matches!(target, Value::Error(_)));
            }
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
                let mut value = if self.engine.formulas.contains_key(&cell) {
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
