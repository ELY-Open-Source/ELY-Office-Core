mod conditional;
pub(super) use conditional::Indexes;
mod database;
mod range;
mod statistics;

use super::{
    CellAddress, CellRange, Engine, EvalError, Grid, ModelError, Operand, Result, Shape, Value,
    scalar, start, table,
};
use crate::format::Culture;
use eoc_render::simd::Kernels;
pub(super) use statistics::ordered;
use statistics::{Moments, permut};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Function {
    Sum,
    Squares,
    Average,
    Min,
    Max,
    Count,
    CountA,
    Product,
    SampleDeviation,
    PopulationDeviation,
    SampleVariance,
    PopulationVariance,
    And,
    Or,
    Xor,
    Median,
    Mode,
    Rank(u8),
}

impl Function {
    pub(super) fn simple(name: &str) -> Option<Self> {
        use Function::*;
        [
            ("SUM", Sum),
            ("AVERAGE", Average),
            ("MIN", Min),
            ("MAX", Max),
            ("COUNT", Count),
            ("COUNTA", CountA),
            ("PRODUCT", Product),
        ]
        .into_iter()
        .find_map(|(key, function)| key.eq_ignore_ascii_case(name).then_some(function))
    }

    pub(super) fn reduce(self, values: &[Value]) -> Value {
        let mut acc = Accumulator::new(self);
        for value in values {
            if let Err(error) = acc.push(value, false) {
                return error;
            }
        }
        acc.finish()
    }

    fn numbered(code: u8) -> Self {
        use Function::*;
        match code {
            1 => Average,
            2 => Count,
            3 => CountA,
            4 => Max,
            5 => Min,
            6 => Product,
            7 => SampleDeviation,
            8 => PopulationDeviation,
            9 => Sum,
            10 => SampleVariance,
            11 => PopulationVariance,
            12 => Median,
            13 => Mode,
            _ => Rank(code),
        }
    }
}

struct Accumulator {
    function: Function,
    count: u64,
    result: f64,
    correction: f64,
    moments: Moments,
    items: Vec<f64>,
}

impl Accumulator {
    fn new(function: Function) -> Self {
        Self {
            function,
            count: 0,
            result: 0.0,
            correction: 0.0,
            moments: Moments::default(),
            items: Vec::new(),
        }
    }

    // An overflow stays in the sum, because an error in a later input takes its place.
    fn add(&mut self, n: f64) {
        let sum = self.result + n;
        // Preserve the rounding residual in source order, including cancellation.
        self.correction += if self.result.abs() >= n.abs() {
            (self.result - sum) + n
        } else {
            (n - sum) + self.result
        };
        self.result = sum;
    }

    fn push(&mut self, value: &Value, direct: bool) -> scalar::Scalar<()> {
        self.push_in(value, direct, Culture::default())
    }

    fn push_in(&mut self, value: &Value, direct: bool, culture: Culture) -> scalar::Scalar<()> {
        use Function::*;
        if self.function == CountA {
            self.count += u64::from(!matches!(value, Value::Blank));
            return Ok(());
        }
        if self.function == Count {
            if matches!(value, Value::Number(_))
                || direct && scalar::numeric(value, culture).is_ok()
            {
                self.count += 1;
            }
            return Ok(());
        }
        if matches!(self.function, And | Or | Xor) {
            if !direct && matches!(value, Value::Blank | Value::Text(_)) {
                return Ok(());
            }
            match scalar::logical(value) {
                Ok(true) => self.result += 1.0,
                Ok(false) => {}
                Err(_) if matches!(value, Value::Text(_)) => return Ok(()),
                Err(error) => return Err(error),
            }
            self.count += 1;
            return Ok(());
        }
        let n = match value {
            Value::Number(n) => *n,
            Value::Error(_) => return Err(value.clone()),
            _ if direct => scalar::numeric(value, culture)?,
            _ => return Ok(()),
        };
        match self.function {
            Min | Max | Product if self.count == 0 => self.result = n,
            Min => self.result = self.result.min(n),
            Max => self.result = self.result.max(n),
            Product => self.result = product(self.result, n),
            SampleDeviation | PopulationDeviation | SampleVariance | PopulationVariance => {
                self.moments.record(n, self.count);
            }
            Sum | Average => self.add(n),
            Squares => self.add(product(n, n)),
            Median | Mode | Rank(_) => self.items.push(n),
            _ => unreachable!(),
        }
        self.count += 1;
        Ok(())
    }

    /// Same result, first error and rounding as pushing each number in order.
    fn extend(&mut self, kernels: &Kernels, values: &[f64]) -> scalar::Scalar<()> {
        use Function::*;
        match self.function {
            Count | CountA => {
                self.count += values.len() as u64;
                return Ok(());
            }
            Sum | Average => {
                if let Some(total) = kernels.exact_sum(values, self.result) {
                    self.result = total;
                    self.count += values.len() as u64;
                    return Ok(());
                }
            }
            Min | Max => {
                if let Some((low, high)) = kernels.extremes(values) {
                    let found = if self.function == Min { low } else { high };
                    self.push(&Value::Number(found), false)?;
                    self.count += values.len() as u64 - 1;
                    return Ok(());
                }
            }
            _ => {}
        }
        for &n in values {
            self.push(&Value::Number(n), false)?;
        }
        Ok(())
    }

    fn finish(&self) -> Value {
        use Function::*;
        match self.function {
            Count | CountA => Value::Number(self.count as f64),
            Average if self.count == 0 => scalar::error("#DIV/0!"),
            And | Or | Xor if self.count == 0 => scalar::error("#VALUE!"),
            And => Value::Boolean(self.result == self.count as f64),
            Or => Value::Boolean(self.result > 0.0),
            Xor => Value::Boolean(self.result % 2.0 == 1.0),
            Average => scalar::number((self.result + self.correction) / self.count as f64),
            Sum | Squares => scalar::number(self.result + self.correction),
            Min | Max | Product => scalar::number(self.result),
            SampleDeviation | PopulationDeviation | SampleVariance | PopulationVariance => {
                self.moments.finish(self.function, self.count)
            }
            Median | Mode | Rank(_) => unreachable!(),
        }
    }
}

fn product(left: f64, right: f64) -> f64 {
    let result = left * right;
    if result.is_subnormal() { 0.0 } else { result }
}

#[derive(Clone, Copy, Default)]
struct Skip {
    filtered: bool,
    hidden: bool,
    errors: bool,
    nested: bool,
}

fn code(value: Value, culture: Culture) -> scalar::Scalar<u8> {
    let n = scalar::numeric(&value, culture)?.trunc();
    if !(0.0..=255.0).contains(&n) {
        return Err(scalar::error("#VALUE!"));
    }
    Ok(n as u8)
}

impl Engine<'_> {
    pub(super) fn subtotal(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let mut args = args.into_iter();
        let number = match code(
            self.scalar(args.next().ok_or(EvalError::Limit)?)?,
            self.culture,
        ) {
            Ok(n @ (1..=11 | 101..=111)) => n,
            Ok(_) => return Ok(Operand::error("#VALUE!")),
            Err(e) => return Ok(Operand::Scalar(e)),
        };
        let skip = Skip {
            filtered: true,
            hidden: number > 100,
            nested: true,
            errors: false,
        };
        let mut acc = Accumulator::new(Function::numbered(number % 100));
        for arg in args {
            let areas = match arg {
                Operand::Areas(areas) => areas,
                Operand::Scalar(e @ Value::Error(_)) => return Ok(Operand::Scalar(e)),
                _ => return Ok(Operand::error("#VALUE!")),
            };
            for area in areas {
                if let Some(error) = self.aggregate_area(area, &mut acc, skip)? {
                    return Ok(Operand::Scalar(error));
                }
            }
        }
        Ok(Operand::Scalar(acc.finish()))
    }

    fn nested_aggregate(&mut self, cell: CellAddress, skip: Skip) -> Result<bool> {
        let sheet = self.sheet_values(cell.table)?;
        if skip.filtered && sheet.is_filtered_out(cell.row)
            || skip.hidden && sheet.grid().is_some_and(|g| g.rows.is_hidden(cell.row))
        {
            return Ok(true);
        }
        let Some(source) = sheet.formula(cell.row, cell.column).filter(|_| skip.nested) else {
            return Ok(false);
        };
        if !source
            .as_bytes()
            .windows(8)
            .any(|s| s.eq_ignore_ascii_case(b"SUBTOTAL"))
            && !source
                .as_bytes()
                .windows(9)
                .any(|s| s.eq_ignore_ascii_case(b"AGGREGATE"))
        {
            return Ok(false);
        }
        self.steps(source.len())?;
        let tree = crate::formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
        Ok(tree.nodes().iter().any(|node| {
            matches!(&node.kind, super::Expr::Call { name, .. }
                if matches!(super::call::function(name).as_str(), "SUBTOTAL" | "AGGREGATE"))
        }))
    }

    fn aggregate_area(
        &mut self,
        area: CellRange,
        acc: &mut Accumulator,
        skip: Skip,
    ) -> Result<Option<Value>> {
        let addresses = self.aggregate_keys(area)?;
        self.reserve_ordered(acc, addresses.len())?;
        for cell in addresses {
            if (skip.filtered || skip.hidden || skip.nested) && self.nested_aggregate(cell, skip)? {
                continue;
            }
            let value = self.value(cell)?;
            if skip.errors && matches!(value, Value::Error(_)) {
                continue;
            }
            if let Err(error) = acc.push(&value, false) {
                return Ok(Some(error));
            }
        }
        Ok(None)
    }

    fn aggregate_keys(&mut self, area: CellRange) -> Result<Vec<CellAddress>> {
        if Shape::of(area).single() {
            self.dependency(area)?;
            Ok(vec![start(area)])
        } else {
            self.populated(area)
        }
    }

    fn reserve_ordered(&mut self, acc: &mut Accumulator, count: usize) -> Result<()> {
        if matches!(
            acc.function,
            Function::Median | Function::Mode | Function::Rank(_)
        ) {
            self.charge(
                count
                    .checked_mul(size_of::<f64>())
                    .ok_or(EvalError::Limit)?,
            )?;
            acc.items.try_reserve(count).map_err(|_| EvalError::Limit)?;
        }
        Ok(())
    }

    pub(super) fn aggregate(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        use Function::*;
        let mut skip = Skip::default();
        let mut k = None;
        let function = match name {
            "AND" => And,
            "OR" => Or,
            "XOR" => Xor,
            "SUMSQ" => Squares,
            "STDEV" | "STDEV.S" => SampleDeviation,
            "STDEVP" | "STDEV.P" => PopulationDeviation,
            "VAR" | "VAR.S" => SampleVariance,
            "VARP" | "VAR.P" => PopulationVariance,
            "MEDIAN" => Median,
            "LARGE" | "SMALL" | "PERCENTILE" | "PERCENTILE.INC" | "PERCENTILE.EXC" | "QUARTILE"
            | "QUARTILE.INC" | "QUARTILE.EXC" => {
                k = args.pop();
                Rank(match name {
                    "LARGE" => 14,
                    "SMALL" => 15,
                    "PERCENTILE" | "PERCENTILE.INC" => 16,
                    "QUARTILE" | "QUARTILE.INC" => 17,
                    "PERCENTILE.EXC" => 18,
                    _ => 19,
                })
            }
            "PERMUT" => {
                let culture = self.culture;
                return self.map_scalars(args, |v| permut(v, culture));
            }
            "SUMPRODUCT" => return self.sum_product(args),
            "SUMIF" | "SUMIFS" | "COUNTIF" | "COUNTIFS" | "AVERAGEIF" | "AVERAGEIFS" | "MAXIFS"
            | "MINIFS" => return self.aggregate_if(name, args),
            "DSUM" | "DAVERAGE" | "DCOUNT" | "DCOUNTA" | "DMAX" | "DMIN" | "DPRODUCT" | "DGET"
            | "DSTDEV" | "DSTDEVP" | "DVAR" | "DVARP" => return self.database(name, args),
            "AGGREGATE" => {
                let number = match code(self.scalar(args.remove(0))?, self.culture) {
                    Err(e @ Value::Error(_)) if e != scalar::error("#VALUE!") => {
                        return Ok(Operand::Scalar(e));
                    }
                    other => other.ok().filter(|n| (1..=19).contains(n)),
                };
                let options = match code(self.scalar(args.remove(0))?, self.culture) {
                    Err(e @ Value::Error(_)) if e != scalar::error("#VALUE!") => {
                        return Ok(Operand::Scalar(e));
                    }
                    other => other.ok().filter(|n| *n <= 7),
                };
                if let Some(error) = args
                    .iter()
                    .find(|arg| matches!(arg, Operand::Scalar(Value::Error(_))))
                {
                    return Ok(error.clone());
                }
                let (Some(number), Some(options)) = (number, options) else {
                    return Ok(Operand::error("#VALUE!"));
                };
                skip = Skip {
                    filtered: true,
                    hidden: options & 1 != 0,
                    errors: options & 2 != 0,
                    nested: options < 4,
                };
                if number >= 14 {
                    if args.len() != 2 {
                        return Ok(Operand::error("#VALUE!"));
                    }
                    k = args.pop();
                    // A typed value counts like the element of an array: only numbers do.
                    for arg in &mut args {
                        if let Operand::Scalar(value) = arg {
                            *arg = Operand::Array(Grid::one(value.clone()));
                        }
                    }
                } else if !args.iter().all(|arg| matches!(arg, Operand::Areas(_))) {
                    return Ok(Operand::error("#VALUE!"));
                }
                Function::numbered(number)
            }
            _ => Function::simple(name).ok_or_else(|| EvalError::Unsupported(name.into()))?,
        };
        let mut acc = Accumulator::new(function);
        let typed = matches!(args.as_slice(), [Operand::Scalar(_)]);
        let failure = self.accumulate(name, args, &mut acc, skip)?;
        if matches!(function, Median | Mode | Rank(_)) {
            // A single value that is no number fails before the position is read.
            if let (Some(error), Some(k), true) = (&failure, &k, typed) {
                return self.generate(k.shape(), |_, _| error.clone());
            }
            return ordered(self, function, acc.items, k, failure);
        }
        Ok(Operand::Scalar(failure.unwrap_or_else(|| acc.finish())))
    }

    /// The first error, which takes the place of the result. Values typed as arguments fail before ranges.
    fn accumulate(
        &mut self,
        name: &str,
        args: Vec<Operand>,
        acc: &mut Accumulator,
        skip: Skip,
    ) -> Result<Option<Value>> {
        let mut direct = Accumulator::new(acc.function);
        for arg in &args {
            if let Operand::Scalar(value) = arg
                && let Err(error) = direct.push_in(value, true, self.culture)
            {
                return Ok(Some(error));
            }
        }
        for arg in args {
            let result = match arg {
                Operand::Missing if acc.function == Function::Product => Ok(()),
                Operand::Missing => acc.push(&Value::Number(0.0), true),
                Operand::Scalar(value) => {
                    self.reserve_ordered(acc, 1)?;
                    acc.push_in(&value, true, self.culture)
                }
                Operand::Array(grid) => {
                    self.reserve_ordered(acc, grid.values.len())?;
                    let kernels = Kernels::active();
                    let mut numbers = [0.0; super::CANCEL_BATCH];
                    for chunk in grid.values.chunks(super::CANCEL_BATCH) {
                        self.checkpoint()?;
                        let mut count = 0;
                        for (slot, value) in numbers.iter_mut().zip(chunk) {
                            let Value::Number(n) = value else { break };
                            *slot = *n;
                            count += 1;
                        }
                        if count == chunk.len() {
                            if let Err(error) = acc.extend(&kernels, &numbers[..count]) {
                                return Ok(Some(error));
                            }
                            continue;
                        }
                        for value in chunk {
                            if skip.errors && matches!(value, Value::Error(_)) {
                                continue;
                            }
                            if let Err(error) = acc.push(value, false) {
                                return Ok(Some(error));
                            }
                        }
                    }
                    Ok(())
                }
                Operand::Areas(areas) => {
                    if name == "LARGE" && areas.len() != 1 {
                        return Ok(Some(scalar::error("#VALUE!")));
                    }
                    for area in areas {
                        if let Some(error) = self.aggregate_area(area, acc, skip)? {
                            return Ok(Some(error));
                        }
                    }
                    Ok(())
                }
            };
            if let Err(error) = result {
                return Ok(Some(error));
            }
        }
        Ok(None)
    }
}
