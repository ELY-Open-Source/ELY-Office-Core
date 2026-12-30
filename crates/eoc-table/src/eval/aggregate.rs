use super::{
    CellAddress, CellRange, Engine, EvalError, ModelError, Operand, Result, Shape, Value, scalar,
    start,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Function {
    Sum,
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
}

struct Accumulator {
    function: Function,
    count: usize,
    result: f64,
    correction: f64,
    manually_hidden: Option<bool>,
}

impl Accumulator {
    fn new(name: &str) -> Result<Self> {
        use Function::*;
        let function = match name {
            "SUM" => Sum,
            "AVERAGE" => Average,
            "MIN" => Min,
            "MAX" => Max,
            "COUNT" => Count,
            "AND" => And,
            "OR" => Or,
            _ => return Err(EvalError::Unsupported(name.into())),
        };
        Ok(Self::with_function(function, None))
    }

    fn with_function(function: Function, manually_hidden: Option<bool>) -> Self {
        Self {
            function,
            count: 0,
            result: 0.0,
            correction: 0.0,
            manually_hidden,
        }
    }

    fn push(&mut self, value: &Value, direct: bool) -> scalar::Scalar<()> {
        use Function::*;
        if self.function == CountA {
            self.count += usize::from(!matches!(value, Value::Blank));
            return Ok(());
        }
        if self.function == Count {
            if matches!(value, Value::Number(_)) || direct && scalar::numeric(value).is_ok() {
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
            _ if direct => scalar::numeric(value)?,
            _ => return Ok(()),
        };
        match self.function {
            Min | Max | Product if self.count == 0 => self.result = n,
            Min => self.result = self.result.min(n),
            Max => self.result = self.result.max(n),
            Product => self.result *= n,
            SampleDeviation | PopulationDeviation | SampleVariance | PopulationVariance => {
                let delta = n - self.result;
                self.result += delta / (self.count + 1) as f64;
                self.correction += delta * (n - self.result);
            }
            Sum | Average => {
                // Accumulate the rounding residual in the same order as the source range.
                let sum = self.result + n;
                if !sum.is_finite() {
                    return Err(scalar::error("#NUM!"));
                }
                self.correction += if self.result.abs() >= n.abs() {
                    (self.result - sum) + n
                } else {
                    (n - sum) + self.result
                };
                self.result = sum;
            }
            _ => unreachable!(),
        }
        self.count += 1;
        Ok(())
    }

    fn finish(self) -> Value {
        use Function::*;
        match self.function {
            Count | CountA => Value::Number(self.count as f64),
            Average if self.count == 0 => scalar::error("#DIV/0!"),
            And | Or if self.count == 0 => scalar::error("#VALUE!"),
            And => Value::Boolean(self.result == self.count as f64),
            Or => Value::Boolean(self.result > 0.0),
            Average => scalar::number((self.result + self.correction) / self.count as f64),
            Sum => scalar::number(self.result + self.correction),
            Min | Max | Product => scalar::number(self.result),
            SampleDeviation | PopulationDeviation | SampleVariance | PopulationVariance => {
                let lost = usize::from(matches!(self.function, SampleDeviation | SampleVariance));
                if self.count <= lost {
                    return scalar::error("#DIV/0!");
                }
                let variance = self.correction / (self.count - lost) as f64;
                if matches!(self.function, SampleDeviation | PopulationDeviation) {
                    scalar::number(variance.sqrt())
                } else {
                    scalar::number(variance)
                }
            }
        }
    }
}

fn contains(area: CellRange, cell: CellAddress) -> bool {
    area.table == cell.table
        && (area.first_row..area.first_row + area.row_count).contains(&cell.row)
        && (area.first_column..area.first_column + area.column_count).contains(&cell.column)
}

impl Engine<'_> {
    pub(super) fn subtotal(&mut self, args: Vec<Operand>) -> Result<Operand> {
        use Function::*;
        let mut args = args.into_iter();
        let code = match scalar::numeric(&self.scalar(args.next().ok_or(EvalError::Limit)?)?) {
            Ok(n)
                if n.fract() == 0.0
                    && ((1.0..=11.0).contains(&n) || (101.0..=111.0).contains(&n)) =>
            {
                n as usize
            }
            Ok(_) => return Ok(Operand::error("#VALUE!")),
            Err(e) => return Ok(Operand::Scalar(e)),
        };
        let functions = [
            Average,
            Count,
            CountA,
            Max,
            Min,
            Product,
            SampleDeviation,
            PopulationDeviation,
            Sum,
            SampleVariance,
            PopulationVariance,
        ];
        let mut acc = Accumulator::with_function(functions[code % 100 - 1], Some(code > 100));
        for arg in args {
            let area = match arg {
                Operand::Areas(areas) if areas.len() == 1 => areas[0],
                Operand::Scalar(e @ Value::Error(_)) => return Ok(Operand::Scalar(e)),
                _ => return Ok(Operand::error("#VALUE!")),
            };
            if let Some(error) = self.aggregate_area(area, &mut acc)? {
                return Ok(Operand::Scalar(error));
            }
        }
        Ok(Operand::Scalar(acc.finish()))
    }

    fn aggregate_cell(
        &mut self,
        cell: CellAddress,
        acc: &mut Accumulator,
    ) -> Result<Option<Value>> {
        if let Some(hidden) = acc.manually_hidden {
            let sheet = super::table(self.model, cell.table)?;
            if sheet.is_filtered_out(cell.row)
                || hidden && sheet.grid().is_some_and(|g| g.rows.is_hidden(cell.row))
            {
                return Ok(None);
            }
            if let Some(code) = sheet.formula(cell.row, cell.column)
                && code
                    .as_bytes()
                    .windows(8)
                    .any(|s| s.eq_ignore_ascii_case(b"SUBTOTAL"))
            {
                self.steps(code.len())?;
                let parsed = crate::formula::parse(code).map_err(|_| ModelError::InvalidFormula)?;
                if parsed.nodes().iter().any(|e| matches!(&e.kind, super::Expr::Call { name, .. } if super::call::function(name) == "SUBTOTAL")) {
                    return Ok(None);
                }
            }
        }
        Ok(acc.push(&self.value(cell)?, false).err())
    }

    fn aggregate_area(&mut self, area: CellRange, acc: &mut Accumulator) -> Result<Option<Value>> {
        self.dependency(area)?;
        if Shape::of(area).single() {
            return self.aggregate_cell(start(area), acc);
        }
        let mut addresses = (self.occupied)(area)?;
        if addresses.len() > self.context.cell_limit {
            return Err(EvalError::Limit);
        }
        self.charge(
            addresses
                .len()
                .checked_mul(size_of::<CellAddress>())
                .ok_or(EvalError::Limit)?,
        )?;
        if !addresses.is_sorted() {
            addresses.sort_unstable();
        }
        addresses.dedup();
        for cell in addresses {
            if !contains(area, cell) {
                return Err(ModelError::InvalidCell(cell).into());
            }
            if let Some(error) = self.aggregate_cell(cell, acc)? {
                return Ok(Some(error));
            }
        }
        Ok(None)
    }

    pub(super) fn aggregate(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let mut acc = Accumulator::new(name)?;
        for arg in args {
            let result = match arg {
                Operand::Missing => acc.push(&Value::Number(0.0), true),
                Operand::Scalar(value) => acc.push(&value, true),
                Operand::Array(grid) => grid
                    .values
                    .iter()
                    .try_for_each(|value| acc.push(value, false)),
                Operand::Areas(areas) => {
                    for area in areas {
                        if let Some(error) = self.aggregate_area(area, &mut acc)? {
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
        Ok(Operand::Scalar(acc.finish()))
    }
}
