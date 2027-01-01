use std::cmp::Ordering;

use super::range::{Series, same, size};
use super::{
    Accumulator, Engine, EvalError, Function, Grid, Operand, Result, Shape, Value, scalar,
};
use crate::format::Culture;
use crate::formula::Binary;
use crate::organize::wildcard;
use eoc_model::collation;

mod filter;
mod index;
pub(in crate::eval) use index::Indexes;

pub(super) struct Criterion {
    culture: Culture,
    op: Binary,
    expected: Value,
    pattern: bool,
    prefix: bool,
}

impl Criterion {
    pub(super) fn parse(value: &Value, database: bool, engine: &Engine<'_>) -> Self {
        use Binary::*;
        let culture = engine.culture;
        let mut op = Equal;
        let mut pattern = false;
        let mut prefix = false;
        let expected = match value {
            Value::Blank => Value::Number(0.0),
            Value::Text(raw) => {
                let mut text = raw.as_str();
                for (start, relation) in [
                    ("<>", NotEqual),
                    ("<=", LessEqual),
                    (">=", GreaterEqual),
                    ("=", Equal),
                    ("<", Less),
                    (">", Greater),
                ] {
                    if let Some(tail) = raw.strip_prefix(start) {
                        text = tail;
                        op = relation;
                        break;
                    }
                }
                if text.is_empty() && !raw.is_empty() {
                    Value::Blank
                } else if scalar::error_rank(text).is_some() {
                    Value::Error(text.to_ascii_uppercase())
                } else if text.eq_ignore_ascii_case("TRUE") || text.eq_ignore_ascii_case("FALSE") {
                    Value::Boolean(text.eq_ignore_ascii_case("TRUE"))
                } else if let Ok(n) = scalar::parse_in(text, culture) {
                    Value::Number(n)
                } else {
                    pattern = matches!(op, Equal | NotEqual) && text.contains(['*', '?', '~']);
                    prefix = database && !pattern && text == raw;
                    Value::Text(if pattern || prefix {
                        text.to_uppercase()
                    } else {
                        collation::key(text)
                    })
                }
            }
            other => other.clone(),
        };
        Self {
            culture,
            op,
            expected,
            pattern,
            prefix,
        }
    }

    fn compare(&self, order: Ordering) -> bool {
        match self.op {
            Binary::Equal => order.is_eq(),
            Binary::NotEqual => order.is_ne(),
            Binary::Less => order.is_lt(),
            Binary::LessEqual => order.is_le(),
            Binary::Greater => order.is_gt(),
            Binary::GreaterEqual => order.is_ge(),
            _ => unreachable!(),
        }
    }

    pub(super) fn matches(&self, engine: &mut Engine<'_>, actual: &Value) -> Result<bool> {
        self.test(actual, |steps| engine.steps(steps))
    }

    fn test(&self, actual: &Value, mut charge: impl FnMut(usize) -> Result<()>) -> Result<bool> {
        use Value::*;
        let unequal = self.op == Binary::NotEqual;
        Ok(match (actual, &self.expected) {
            (Number(n), Number(target)) => self.compare(scalar::compare_numbers(*n, *target)),
            (Boolean(b), Boolean(target)) => self.compare(b.cmp(target)),
            // Numeric text equals a number, yet <> never leaves it out.
            (Text(s), Number(target)) if self.op == Binary::Equal => {
                scalar::parse_in(s, self.culture)
                    .is_ok_and(|n| scalar::compare_numbers(n, *target).is_eq())
            }
            // "=" and "<>" ask for blank cells. An empty criterion also accepts empty text.
            (value, Blank) => match self.op {
                Binary::Equal => matches!(value, Blank),
                Binary::NotEqual => !matches!(value, Blank),
                _ => false,
            },
            (Blank, Text(target)) if target.is_empty() => !self.prefix,
            (Error(s), Error(target)) => {
                self.compare(scalar::error_rank(s).cmp(&scalar::error_rank(target)))
            }
            (Text(s), Text(target)) => {
                if self.pattern {
                    let cost = s
                        .len()
                        .max(1)
                        .checked_mul(target.len())
                        .ok_or(EvalError::Limit)?;
                    charge(cost.div_ceil(64))?;
                    wildcard(&s.to_uppercase(), target) != unequal
                } else if self.prefix {
                    s.to_uppercase().starts_with(target.as_str())
                } else {
                    self.compare(collation::key(s).as_str().cmp(target))
                }
            }
            _ => unequal,
        })
    }
}

struct Conditional {
    inputs: Vec<Series>,
    tests: Vec<(usize, Grid)>,
    result: Option<usize>,
    function: Function,
}

impl Conditional {
    fn calculate(
        &mut self,
        engine: &mut Engine<'_>,
        keys: &[u64],
        row: u32,
        column: u32,
    ) -> Result<Value> {
        let mut tests = Vec::with_capacity(self.tests.len());
        for (index, values) in &self.tests {
            // A criteria array without this position asks for #N/A.
            let missing = scalar::error("#N/A");
            let value = values.get(row, column).unwrap_or(&missing);
            tests.push((*index, Criterion::parse(value, false, engine)));
        }
        let mut acc = Accumulator::new(self.function);
        if self.result.is_none() {
            // Empty positions need no reads, even for a criterion over an entire worksheet.
            let mut blanks = true;
            for (_, test) in &tests {
                if !test.matches(engine, &Value::Blank)? {
                    blanks = false;
                    break;
                }
            }
            if blanks {
                acc.count = size(self.inputs[0].shape()) - keys.len() as u64;
            }
        }
        'next: for (index, &i) in keys.iter().enumerate() {
            engine.batch(index)?;
            for (index, test) in &tests {
                let cell = self.inputs[*index].value(engine, i)?;
                if !test.matches(engine, cell)? {
                    continue 'next;
                }
            }
            if let Some(index) = self.result {
                let value = self.inputs[index].value(engine, i)?;
                if let Err(error) = acc.push(value, false) {
                    return Ok(error);
                }
            } else {
                acc.count += 1;
            }
        }
        Ok(acc.finish())
    }

    fn insert(&mut self, engine: &mut Engine<'_>, input: Operand) -> Result<usize> {
        if let Operand::Areas(areas) = &input
            && let Some(index) = self.inputs.iter().position(
                |existing| matches!(existing, Series::Cells { area, .. } | Series::Indexed { area, .. } if *area == areas[0]),
            )
        {
            return Ok(index);
        }
        let index = self.inputs.len();
        self.inputs.push(Series::conditional(engine, input)?);
        Ok(index)
    }

    fn sources(&self) -> &[Series] {
        match self.result {
            Some(index) => std::slice::from_ref(&self.inputs[index]),
            None => &self.inputs,
        }
    }
}

fn range_error(arg: &Operand) -> Option<Operand> {
    match arg {
        Operand::Array(_) => None,
        Operand::Areas(areas) if areas.len() == 1 => None,
        Operand::Scalar(e @ Value::Error(_)) => Some(Operand::Scalar(e.clone())),
        _ => Some(Operand::error("#VALUE!")),
    }
}

fn mismatch(extent: Shape, input: &Operand) -> Option<Operand> {
    (!same(extent, input.shape())).then(|| Operand::error("#VALUE!"))
}

impl Engine<'_> {
    pub(super) fn aggregate_if(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let single = matches!(name, "SUMIF" | "AVERAGEIF" | "COUNTIF");
        let count = matches!(name, "COUNTIF" | "COUNTIFS");
        let mut target = if count {
            None
        } else if single {
            if args.len() == 3 {
                args.pop().filter(|item| !matches!(item, Operand::Missing))
            } else {
                None
            }
        } else {
            Some(args.remove(0))
        };
        let mut calculation = Conditional {
            inputs: Vec::new(),
            tests: Vec::new(),
            result: None,
            function: match name {
                "MAXIFS" => Function::Max,
                "MINIFS" => Function::Min,
                "SUMIF" | "SUMIFS" => Function::Sum,
                "AVERAGEIF" | "AVERAGEIFS" => Function::Average,
                _ => Function::Count,
            },
        };
        let extent = args.first().ok_or(EvalError::Limit)?.shape();
        let mut failure = target.as_ref().filter(|_| !single).and_then(range_error);
        let mut output = Shape::ONE;
        let mut args = args.into_iter();
        while let Some(input) = args.next() {
            if failure.is_none() {
                failure = range_error(&input).or_else(|| mismatch(extent, &input));
            }
            let criterion = self.materialize(args.next().ok_or(EvalError::Limit)?)?;
            output = output.join(criterion.shape);
            if failure.is_none() {
                let index = calculation.insert(self, input)?;
                calculation.tests.push((index, criterion));
            }
        }
        if !single && failure.is_none() {
            failure = target.as_ref().and_then(|input| mismatch(extent, input));
        }
        // An unusable range still gives one error for each criterion.
        if let Some(error) = failure {
            let error = error.into_scalar();
            return self.generate(output, |_, _| error.clone());
        }
        if let Some(input) = &mut target {
            if let Some(error) = range_error(input) {
                return Ok(error);
            }
            if single && let Operand::Areas(ranges) = input {
                // SUMIF and AVERAGEIF use the top-left anchor with the test range's dimensions.
                let area = &mut ranges[0];
                area.row_count = extent.rows;
                area.column_count = extent.columns;
                if !area.fits(self.sheet_values(area.table)?) {
                    return Ok(Operand::error("#REF!"));
                }
            }
            if let Some(error) = mismatch(extent, input) {
                return Ok(error);
            }
        }
        if !count {
            calculation.result = Some(match target {
                Some(input) => calculation.insert(self, input)?,
                None => 0,
            });
        }
        if output.single()
            && let Some(value) = calculation.indexed(self)?
        {
            return Ok(Operand::Scalar(value));
        }
        let keys = Series::positions(self, calculation.sources())?;
        let mut grid = self.grid(output)?;
        let work = keys
            .len()
            .max(1)
            .checked_mul(calculation.tests.len())
            .ok_or(EvalError::Limit)?;
        for row in 0..output.rows {
            for column in 0..output.columns {
                self.steps(work)?;
                let value = calculation.calculate(self, &keys, row, column)?;
                grid.values.push(value);
            }
        }
        Ok(grid.result())
    }
}
