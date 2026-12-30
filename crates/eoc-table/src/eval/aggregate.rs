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
    And,
    Or,
}

struct Accumulator {
    function: Function,
    count: usize,
    result: f64,
    correction: f64,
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
        Ok(Self {
            function,
            count: 0,
            result: 0.0,
            correction: 0.0,
        })
    }

    fn push(&mut self, value: &Value, direct: bool) -> scalar::Scalar<()> {
        use Function::*;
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
            Min | Max if self.count == 0 => self.result = n,
            Min => self.result = self.result.min(n),
            Max => self.result = self.result.max(n),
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
            Count => Value::Number(self.count as f64),
            Average if self.count == 0 => scalar::error("#DIV/0!"),
            And | Or if self.count == 0 => scalar::error("#VALUE!"),
            And => Value::Boolean(self.result == self.count as f64),
            Or => Value::Boolean(self.result > 0.0),
            Average => scalar::number((self.result + self.correction) / self.count as f64),
            Sum => scalar::number(self.result + self.correction),
            Min | Max => scalar::number(self.result),
        }
    }
}

fn contains(area: CellRange, cell: CellAddress) -> bool {
    area.table == cell.table
        && (area.first_row..area.first_row + area.row_count).contains(&cell.row)
        && (area.first_column..area.first_column + area.column_count).contains(&cell.column)
}

impl Engine<'_> {
    fn aggregate_area(&mut self, area: CellRange, acc: &mut Accumulator) -> Result<Option<Value>> {
        self.dependency(area)?;
        if Shape::of(area).single() {
            return Ok(acc.push(&self.value(start(area))?, false).err());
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
            if let Err(error) = acc.push(&self.value(cell)?, false) {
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
