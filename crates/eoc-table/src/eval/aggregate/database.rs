use std::collections::BTreeMap;

use super::{
    Accumulator, CellAddress, CellRange, Engine, EvalError, Function, ModelError, Operand, Result,
    Value, conditional::Criterion, range::Series, scalar, table,
};
use crate::formula::{Formula, parse};

fn rectangle(arg: Operand) -> scalar::Scalar<CellRange> {
    match arg {
        Operand::Areas(areas) if areas.len() == 1 && areas[0].row_count > 1 => Ok(areas[0]),
        Operand::Scalar(e @ Value::Error(_)) => Err(e),
        _ => Err(scalar::error("#VALUE!")),
    }
}

enum Test {
    Field(u32, Criterion),
    Computed(CellAddress, Formula),
    Constant(bool),
}

struct Criteria {
    alternatives: BTreeMap<u32, Vec<Test>>,
    computed: bool,
}

impl Criteria {
    fn matches(&self, engine: &mut Engine<'_>, data: &mut Series, row: u32) -> Result<bool> {
        let start = u64::from(row) * u64::from(data.shape().columns);
        'alternative: for tests in self.alternatives.values() {
            for test in tests {
                engine.steps(1)?;
                let matched = match test {
                    Test::Field(col, test) => {
                        let cell = data.value(engine, start + u64::from(*col))?;
                        test.matches(engine, cell)?
                    }
                    Test::Constant(met) => *met,
                    Test::Computed(at, formula) => engine.test_record(*at, formula, row - 1)?,
                };
                if !matched {
                    continue 'alternative;
                }
            }
            return Ok(true);
        }
        Ok(self.alternatives.is_empty())
    }
}

impl Engine<'_> {
    fn test_record(&mut self, mut at: CellAddress, formula: &Formula, delta: u32) -> Result<bool> {
        if self.evaluating_criteria {
            return Err(EvalError::Limit);
        }
        // A computed criterion is copied down relative to its first record.
        self.source = self
            .source
            .checked_sub(formula.source().len())
            .ok_or(EvalError::Limit)?;
        at.row = at.row.checked_add(delta).ok_or(EvalError::Limit)?;
        let shifted;
        let formula = if delta == 0 {
            formula
        } else {
            let text = formula
                .shifted(i64::from(delta), 0)
                .map_err(|_| ModelError::InvalidFormula)?;
            shifted = parse(&text).map_err(|_| ModelError::InvalidFormula)?;
            &shifted
        };
        let old = self.at;
        self.at = at;
        self.evaluating_criteria = true;
        let result = self.run(formula).and_then(|value| self.scalar(value));
        self.at = old;
        self.evaluating_criteria = false;
        Ok(scalar::logical(&result?) == Ok(true))
    }

    fn database_criteria(
        &mut self,
        range: CellRange,
        fields: &BTreeMap<String, u32>,
    ) -> Result<scalar::Scalar<Criteria>> {
        let mut criteria = Series::new(self, Operand::area(range))?;
        let keys = Series::positions(self, std::slice::from_ref(&criteria))?;
        let width = u64::from(range.column_count);
        let mut alternatives: BTreeMap<u32, Vec<Test>> = BTreeMap::new();
        let mut computed = false;
        for index in keys.into_iter().filter(|&i| i >= width) {
            let row = (index / width) as u32;
            let col = index % width;
            let field = match criteria.value(self, col)? {
                Value::Text(label) => fields.get(&label.to_uppercase()).copied(),
                Value::Error(code) => return Ok(Err(scalar::error(code))),
                _ => None,
            };
            let test = if let Some(field) = field {
                let value = criteria.value(self, index)?;
                if matches!(value, Value::Blank) {
                    continue;
                }
                Test::Field(field, Criterion::parse(value, true, self))
            } else {
                let at = CellAddress {
                    table: range.table,
                    row: range.first_row + row,
                    column: range.first_column + col as u32,
                };
                let Some(source) = table(self.model, at.table)?.formula(at.row, at.column) else {
                    let value = criteria.value(self, index)?;
                    if matches!(value, Value::Blank) {
                        continue;
                    }
                    let met = scalar::logical(value) == Ok(true);
                    alternatives
                        .entry(row)
                        .or_default()
                        .push(Test::Constant(met));
                    continue;
                };
                self.source = self
                    .source
                    .checked_sub(source.len())
                    .ok_or(EvalError::Limit)?;
                computed = true;
                Test::Computed(at, parse(source).map_err(|_| ModelError::InvalidFormula)?)
            };
            self.charge(size_of::<Test>() + size_of::<Vec<Test>>())?;
            alternatives.entry(row).or_default().push(test);
        }
        // One entirely empty row is an unconditional alternative.
        if alternatives.len() < (range.row_count - 1) as usize {
            alternatives.clear();
            computed = false;
        }
        Ok(Ok(Criteria {
            alternatives,
            computed,
        }))
    }

    pub(super) fn database(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let [database, field, criteria]: [Operand; 3] =
            args.try_into().map_err(|_| EvalError::Limit)?;
        for arg in [&database, &field, &criteria] {
            if let Operand::Scalar(Value::Error(_)) = arg {
                return Ok(arg.clone());
            }
        }
        let area = match rectangle(database) {
            Ok(area) => area,
            Err(e) => return Ok(Operand::Scalar(e)),
        };
        let mut data = Series::new(self, Operand::area(area))?;
        let mut fields = BTreeMap::new();
        let width = u64::from(area.column_count);
        let mut rows = Series::positions(self, std::slice::from_ref(&data))?;
        for &column in rows.iter().take_while(|&&i| i < width) {
            if let Value::Text(label) = data.value(self, column)?
                && !label.is_empty()
            {
                fields.entry(label.to_uppercase()).or_insert(column as u32);
            }
        }
        let index = if matches!(field, Operand::Missing) && matches!(name, "DCOUNT" | "DCOUNTA") {
            None
        } else {
            Some(match self.scalar(field)? {
                Value::Number(n) if n >= 1.0 && n.trunc() <= width as f64 => n as u32 - 1,
                Value::Boolean(true) => 0,
                Value::Text(label) => {
                    let Some(&col) = fields.get(&label.to_uppercase()) else {
                        return Ok(Operand::error("#VALUE!"));
                    };
                    col
                }
                error @ Value::Error(_) => return Ok(Operand::Scalar(error)),
                _ => return Ok(Operand::error("#VALUE!")),
            })
        };
        let criteria = match rectangle(criteria) {
            Ok(area) => self.database_criteria(area, &fields)?,
            Err(e) => Err(e),
        };
        let criteria = match criteria {
            Ok(criteria) => criteria,
            Err(e) => return Ok(Operand::Scalar(e)),
        };
        let mut acc = Accumulator::new(match name {
            "DSUM" => Function::Sum,
            "DAVERAGE" => Function::Average,
            "DCOUNT" => Function::Count,
            "DCOUNTA" | "DGET" => Function::CountA,
            "DMAX" => Function::Max,
            "DMIN" => Function::Min,
            "DPRODUCT" => Function::Product,
            "DSTDEV" => Function::SampleDeviation,
            "DSTDEVP" => Function::PopulationDeviation,
            "DVAR" => Function::SampleVariance,
            "DVARP" => Function::PopulationVariance,
            _ => return Err(EvalError::Unsupported(name.into())),
        });

        rows.retain(|i| *i >= width);
        for i in &mut rows {
            *i /= width;
        }
        rows.dedup();
        let records = area.row_count - 1;
        // DGET passes over blank fields.
        let mut unique = None;
        let mut blank = false;
        // Every absent record has identical blank fields unless a computed predicate reads elsewhere.
        if !criteria.computed
            && (index.is_none() || name == "DGET")
            && rows.len() < records as usize
        {
            let missing = u64::from(records) - rows.len() as u64;
            let first = rows
                .iter()
                .enumerate()
                .take_while(|(i, r)| **r == *i as u64 + 1)
                .count() as u32
                + 1;
            if criteria.matches(self, &mut data, first)? {
                if name == "DGET" {
                    blank = true;
                } else {
                    acc.count = missing;
                }
            }
        }
        let dense = if criteria.computed {
            rows.clear();
            records
        } else {
            0
        };
        for row in (1..=dense).chain(rows.into_iter().map(|r| r as u32)) {
            if !criteria.matches(self, &mut data, row)? {
                continue;
            }
            let Some(index) = index else {
                acc.count += 1;
                continue;
            };
            let cell = data.value(self, u64::from(row) * width + u64::from(index))?;
            if name == "DGET" {
                if matches!(cell, Value::Blank) {
                    blank = true;
                } else if unique.replace(cell.clone()).is_some() {
                    return Ok(Operand::error("#NUM!"));
                }
            } else if let Err(error) = acc.push(cell, false) {
                return Ok(Operand::Scalar(error));
            }
        }
        Ok(Operand::Scalar(if name == "DGET" {
            unique.unwrap_or_else(|| {
                if blank {
                    Value::Number(0.0)
                } else {
                    scalar::error("#VALUE!")
                }
            })
        } else {
            acc.finish()
        }))
    }
}
