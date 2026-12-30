use std::collections::HashSet;
use std::sync::Arc;

use super::{
    Accumulator, CellAddress, CellRange, Engine, EvalError, Function, Grid, Operand, Result, Shape,
    Value, product,
};
use crate::eval::scans::{Cost, Source, payload};

// Sparse ranges retain their full shape and read a cell only after its earlier predicates match.
pub(super) enum Series {
    Cells {
        area: CellRange,
        addresses: Vec<CellAddress>,
        cache: Vec<Option<Value>>,
    },
    Indexed {
        area: CellRange,
        data: Arc<Source>,
        seen: HashSet<usize>,
    },
    Array(Grid),
}

pub(super) fn size(shape: Shape) -> u64 {
    u64::from(shape.rows) * u64::from(shape.columns)
}

pub(super) fn same(a: Shape, b: Shape) -> bool {
    a.rows == b.rows && a.columns == b.columns
}

fn offset(area: CellRange, cell: CellAddress) -> u64 {
    u64::from(cell.row - area.first_row) * u64::from(area.column_count)
        + u64::from(cell.column - area.first_column)
}

impl Series {
    pub(super) fn conditional(engine: &mut Engine<'_>, arg: Operand) -> Result<Self> {
        if let Operand::Areas(areas) = &arg
            && let [area] = areas.as_slice()
            && !Shape::of(*area).single()
            && let Some(data) = engine.source_index(*area)
        {
            engine.dependency(*area)?;
            engine.charge(
                data.cells.len() * (size_of::<CellAddress>() + size_of::<Option<Value>>()),
            )?;
            return Ok(Self::Indexed {
                area: *area,
                data,
                seen: HashSet::new(),
            });
        }
        Self::new(engine, arg)
    }

    pub(super) fn new(engine: &mut Engine<'_>, arg: Operand) -> Result<Self> {
        if let Operand::Areas(areas) = &arg
            && let [area] = areas.as_slice()
        {
            let addresses = engine.aggregate_keys(*area)?;
            engine.charge(
                addresses
                    .len()
                    .checked_mul(size_of::<Option<Value>>())
                    .ok_or(EvalError::Limit)?,
            )?;
            let mut cache = Vec::new();
            cache
                .try_reserve_exact(addresses.len())
                .map_err(|_| EvalError::Limit)?;
            cache.resize_with(addresses.len(), || None);
            return Ok(Self::Cells {
                area: *area,
                addresses,
                cache,
            });
        }
        Ok(Self::Array(engine.materialize(arg)?))
    }

    pub(super) fn shape(&self) -> Shape {
        match self {
            Self::Cells { area, .. } | Self::Indexed { area, .. } => Shape::of(*area),
            Self::Array(grid) => grid.shape,
        }
    }

    pub(super) fn value(&mut self, engine: &mut Engine<'_>, index: u64) -> Result<&Value> {
        match self {
            Self::Indexed { data, seen, .. } => {
                let Ok(slot) = data.cells.binary_search_by_key(&index, |item| item.0) else {
                    return Ok(&Value::Blank);
                };
                let value = &data.cells[slot].1;
                if seen.insert(slot) {
                    Cost {
                        reads: 1,
                        bytes: payload(value),
                        steps: 0,
                    }
                    .spend(engine)?;
                }
                Ok(value)
            }
            Self::Cells {
                area,
                addresses,
                cache,
            } => {
                let Ok(slot) = addresses.binary_search_by_key(&index, |&at| offset(*area, at))
                else {
                    return Ok(&Value::Blank);
                };
                if cache[slot].is_none() {
                    cache[slot] = Some(engine.value(addresses[slot])?);
                }
                cache[slot].as_ref().ok_or(EvalError::Limit)
            }
            Self::Array(grid) => grid.values.get(index as usize).ok_or(EvalError::Limit),
        }
    }

    // Every omitted offset is blank across all supplied inputs.
    pub(super) fn positions(engine: &mut Engine<'_>, inputs: &[Series]) -> Result<Vec<u64>> {
        let mut count = 0_usize;
        for input in inputs {
            match input {
                Self::Cells { addresses, .. } => {
                    count = count.checked_add(addresses.len()).ok_or(EvalError::Limit)?;
                }
                Self::Indexed { data, .. } => {
                    count = count
                        .checked_add(data.cells.len())
                        .ok_or(EvalError::Limit)?;
                }
                Self::Array(grid) => {
                    let count = grid.values.len();
                    engine.charge(
                        count
                            .checked_mul(size_of::<u64>())
                            .ok_or(EvalError::Limit)?,
                    )?;
                    return Ok((0..count as u64).collect());
                }
            }
        }
        engine.charge(
            count
                .checked_mul(size_of::<u64>())
                .ok_or(EvalError::Limit)?,
        )?;
        let mut keys = Vec::new();
        keys.try_reserve_exact(count)
            .map_err(|_| EvalError::Limit)?;
        for input in inputs {
            match input {
                Self::Cells {
                    area, addresses, ..
                } => keys.extend(addresses.iter().map(|&at| offset(*area, at))),
                Self::Indexed { data, .. } => keys.extend(data.cells.iter().map(|item| item.0)),
                Self::Array(_) => unreachable!(),
            }
        }
        if !keys.is_sorted() {
            keys.sort_unstable();
        }
        keys.dedup();
        Ok(keys)
    }
}

impl Engine<'_> {
    pub(super) fn sum_product(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let shape = args.first().ok_or(EvalError::Limit)?.shape();
        let mut values = Vec::new();
        for arg in args {
            if matches!(arg, Operand::Scalar(Value::Error(_))) {
                return Ok(arg);
            }
            if !same(shape, arg.shape()) || matches!(&arg, Operand::Areas(a) if a.len() != 1) {
                return Ok(Operand::error("#VALUE!"));
            }
            values.push(Series::new(self, arg)?);
        }
        let keys = Series::positions(self, &values)?;
        self.steps(
            keys.len()
                .checked_mul(values.len())
                .ok_or(EvalError::Limit)?,
        )?;
        let mut total = Accumulator::new(Function::Sum);
        for (index, i) in keys.into_iter().enumerate() {
            self.batch(index)?;
            let mut subtotal = 1.0;
            for series in &mut values {
                match series.value(self, i)? {
                    Value::Number(n) => match product(subtotal, *n) {
                        Ok(n) => subtotal = n,
                        Err(e) => return Ok(Operand::Scalar(e)),
                    },
                    e @ Value::Error(_) => return Ok(Operand::Scalar(e.clone())),
                    _ => subtotal = 0.0,
                }
            }
            if let Err(e) = total.add(subtotal) {
                return Ok(Operand::Scalar(e));
            }
        }
        Ok(Operand::Scalar(total.finish()))
    }
}
