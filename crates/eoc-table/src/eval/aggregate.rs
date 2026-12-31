mod conditional;
pub(super) use conditional::Indexes;
mod database;
mod range;
mod statistics;

use super::{
    CellAddress, CellRange, Engine, EvalError, Grid, ModelError, Operand, Result, Shape, Value,
    scalar, start, table,
};
use crate::format::Locale;
use eoc_render::simd::Kernels;
use statistics::{Moments, ordered, permut};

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

    fn add(&mut self, n: f64) -> scalar::Scalar<()> {
        let sum = self.result + n;
        if !sum.is_finite() {
            return Err(scalar::error("#NUM!"));
        }
        // Preserve the rounding residual in source order, including cancellation.
        self.correction += if self.result.abs() >= n.abs() {
            (self.result - sum) + n
        } else {
            (n - sum) + self.result
        };
        self.result = sum;
        Ok(())
    }

    fn push(&mut self, value: &Value, direct: bool) -> scalar::Scalar<()> {
        self.push_in(value, direct, Locale::default())
    }

    fn push_in(&mut self, value: &Value, direct: bool, locale: Locale) -> scalar::Scalar<()> {
        use Function::*;
        if self.function == CountA {
            self.count += u64::from(!matches!(value, Value::Blank));
            return Ok(());
        }
        if self.function == Count {
            if matches!(value, Value::Number(_)) || direct && scalar::numeric(value, locale).is_ok()
            {
                self.count += 1;
            }
            return Ok(());
        }
        if matches!(self.function, And | Or) {
            if !direct && matches!(value, Value::Blank | Value::Text(_)) {
                return Ok(());
            }
            if scalar::logical(value)? {
                self.result += 1.0;
            }
            self.count += 1;
            return Ok(());
        }
        let n = match value {
            Value::Number(n) => *n,
            Value::Error(_) => return Err(value.clone()),
            _ if direct => scalar::numeric(value, locale)?,
            _ => return Ok(()),
        };
        match self.function {
            Min | Max | Product if self.count == 0 => self.result = n,
            Min => self.result = self.result.min(n),
            Max => self.result = self.result.max(n),
            Product => self.result = product(self.result, n)?,
            SampleDeviation | PopulationDeviation | SampleVariance | PopulationVariance => {
                self.moments.record(n, self.count);
            }
            Sum | Average => self.add(n)?,
            Squares => self.add(product(n, n)?)?,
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
            And | Or if self.count == 0 => scalar::error("#VALUE!"),
            And => Value::Boolean(self.result == self.count as f64),
            Or => Value::Boolean(self.result > 0.0),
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

fn product(left: f64, right: f64) -> scalar::Scalar<f64> {
    match scalar::number(left * right) {
        Value::Number(n) => Ok(n),
        error => Err(error),
    }
}

#[derive(Clone, Copy, Default)]
struct Skip {
    filtered: bool,
    hidden: bool,
    errors: bool,
    nested: bool,
}

fn code(value: Value, locale: Locale) -> scalar::Scalar<u8> {
    let n = scalar::numeric(&value, locale)?;
    if n.fract() != 0.0 || !(0.0..=255.0).contains(&n) {
        return Err(scalar::error("#VALUE!"));
    }
    Ok(n as u8)
}

impl Engine<'_> {
    pub(super) fn subtotal(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let mut args = args.into_iter();
        let number = match code(
            self.scalar(args.next().ok_or(EvalError::Limit)?)?,
            self.locale,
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
            let area = match arg {
                Operand::Areas(areas) if areas.len() == 1 => areas[0],
                Operand::Scalar(e @ Value::Error(_)) => return Ok(Operand::Scalar(e)),
                _ => return Ok(Operand::error("#VALUE!")),
            };
            if let Some(error) = self.aggregate_area(area, &mut acc, skip)? {
                return Ok(Operand::Scalar(error));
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
        // These functions ignore errors inside references and arrays but propagate direct errors.
        let mut skip = Skip {
            errors: matches!(name, "SUMSQ" | "STDEV" | "STDEV.S"),
            ..Skip::default()
        };
        let mut k = None;
        let function = match name {
            "AND" => And,
            "OR" => Or,
            "SUMSQ" => Squares,
            "STDEV" | "STDEV.S" => SampleDeviation,
            "MEDIAN" => Median,
            "LARGE" => {
                k = args.pop();
                Rank(14)
            }
            "PERMUT" => {
                let locale = self.locale;
                return self.map_scalars(args, |v| permut(v, locale));
            }
            "SUMPRODUCT" => return self.sum_product(args),
            "SUMIF" | "SUMIFS" | "COUNTIF" | "COUNTIFS" | "AVERAGEIF" | "AVERAGEIFS" | "MAXIFS"
            | "MINIFS" => return self.aggregate_if(name, args),
            "DSUM" | "DAVERAGE" | "DCOUNT" | "DCOUNTA" | "DMAX" | "DMIN" | "DPRODUCT" | "DGET"
            | "DSTDEV" | "DSTDEVP" | "DVAR" | "DVARP" => return self.database(name, args),
            "AGGREGATE" => {
                let number = match code(self.scalar(args.remove(0))?, self.locale) {
                    Ok(n @ 1..=19) => n,
                    Ok(_) => return Ok(Operand::error("#VALUE!")),
                    Err(e) => return Ok(Operand::Scalar(e)),
                };
                let options = match code(self.scalar(args.remove(0))?, self.locale) {
                    Ok(n @ 0..=7) => n,
                    Ok(_) => return Ok(Operand::error("#VALUE!")),
                    Err(e) => return Ok(Operand::Scalar(e)),
                };
                skip = Skip {
                    filtered: true,
                    hidden: options & 1 != 0,
                    errors: options & 2 != 0,
                    nested: options < 4,
                };
                if number >= 14 {
                    if args.len() != 2 || matches!(args.last(), Some(Operand::Missing)) {
                        return Ok(Operand::error("#VALUE!"));
                    }
                    k = args.pop();
                }
                Function::numbered(number)
            }
            _ => Function::simple(name).ok_or_else(|| EvalError::Unsupported(name.into()))?,
        };
        let mut acc = Accumulator::new(function);
        for arg in args {
            let result = match arg {
                Operand::Missing => acc.push(&Value::Number(0.0), true),
                Operand::Scalar(value) => {
                    self.reserve_ordered(&mut acc, 1)?;
                    acc.push_in(&value, true, self.locale)
                }
                Operand::Array(grid) => {
                    self.reserve_ordered(&mut acc, grid.values.len())?;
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
                                return Ok(Operand::Scalar(error));
                            }
                            continue;
                        }
                        for value in chunk {
                            if skip.errors && matches!(value, Value::Error(_)) {
                                continue;
                            }
                            if let Err(error) = acc.push(value, false) {
                                return Ok(Operand::Scalar(error));
                            }
                        }
                    }
                    Ok(())
                }
                Operand::Areas(areas) => {
                    if matches!(name, "AGGREGATE" | "LARGE") && areas.len() != 1 {
                        return Ok(Operand::error("#VALUE!"));
                    }
                    for area in areas {
                        if let Some(error) = self.aggregate_area(area, &mut acc, skip)? {
                            return Ok(Operand::Scalar(error));
                        }
                    }
                    Ok(())
                }
            };
            if let Err(error) = result {
                return Ok(Operand::Scalar(error));
            }
        }
        if matches!(function, Median | Mode | Rank(_)) {
            return ordered(self, function, acc.items, k);
        }
        Ok(Operand::Scalar(acc.finish()))
    }
}
