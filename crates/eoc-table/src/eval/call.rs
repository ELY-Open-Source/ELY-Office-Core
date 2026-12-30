use super::{
    CellRange, Engine, EvalError, ObjectId, Operand, Result, Shape, Value, reference::Load, scalar,
    table,
};

pub(super) fn function(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    let bare = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
    bare.strip_prefix("_XLWS.").unwrap_or(bare).to_owned()
}

pub(super) fn arity(name: &str, count: usize) -> Result<bool> {
    Ok(match name {
        "NOW" | "TODAY" | "RAND" | "TRUE" | "FALSE" => count == 0,
        "IF" => (2..=3).contains(&count),
        "IFERROR" => count == 2,
        "SUM" | "MIN" | "MAX" | "COUNT" => true,
        "SUBTOTAL" => (2..=255).contains(&count),
        "AVERAGE" | "AND" | "OR" => count > 0,
        "NOT" => count == 1,
        "OFFSET" => (3..=5).contains(&count),
        "INDIRECT" => (1..=2).contains(&count),
        "SEQUENCE" => (1..=4).contains(&count),
        _ => return Err(EvalError::Unsupported(name.to_owned())),
    })
}

// SplitMix64 finalization indexes the deterministic stream by cell and expression position.
pub(super) fn position(seed: u64, index: u64) -> u64 {
    let mut word = seed ^ index.wrapping_add(0x9e37_79b9_7f4a_7c15);
    word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    word ^ (word >> 31)
}

impl Engine<'_> {
    pub(super) fn call(
        &mut self,
        name: &str,
        args: Vec<Operand>,
        owner: ObjectId,
        site: u64,
    ) -> Result<Load> {
        let value = match name {
            "TRUE" => Operand::Scalar(Value::Boolean(true)),
            "FALSE" => Operand::Scalar(Value::Boolean(false)),
            "NOW" => Operand::Scalar(scalar::number(self.context.now)),
            "TODAY" => Operand::Scalar(scalar::number(self.context.now.floor())),
            "RAND" => {
                let index = self
                    .model
                    .order()
                    .iter()
                    .position(|&id| id == self.at.table)
                    .ok_or(EvalError::Limit)?;
                let cell = (u64::from(self.at.row) << 32) | u64::from(self.at.column);
                let bits = position(position(site, index as u64), cell) >> 11;
                Operand::Scalar(Value::Number(bits as f64 / (1_u64 << 53) as f64))
            }
            "NOT" => {
                let mut grid =
                    self.materialize(args.into_iter().next().ok_or(EvalError::Limit)?)?;
                for value in &mut grid.values {
                    *value = scalar::logical(value).map_or_else(|e| e, |b| Value::Boolean(!b));
                }
                grid.result()
            }
            "OFFSET" => self.offset(args)?,
            "INDIRECT" => {
                let mut iter = args.into_iter();
                let text = self.scalar(iter.next().ok_or(EvalError::Limit)?)?;
                let text = match scalar::text(&text) {
                    Ok(text) => text,
                    Err(e) => return Ok(Load::Done(Operand::Scalar(e))),
                };
                let a1 = match iter.next() {
                    None | Some(Operand::Missing) => true,
                    Some(item) => match scalar::logical(&self.scalar(item)?) {
                        Ok(a1) => a1,
                        Err(e) => return Ok(Load::Done(Operand::Scalar(e))),
                    },
                };
                return self.indirect(&text, a1, owner);
            }
            "SEQUENCE" => self.sequence(args)?,
            "SUBTOTAL" => self.subtotal(args)?,
            _ => self.aggregate(name, args)?,
        };
        Ok(Load::Done(value))
    }

    fn numbers(
        &mut self,
        args: impl Iterator<Item = Operand>,
        numbers: &mut [f64],
    ) -> Result<Option<Value>> {
        for (arg, slot) in args.zip(numbers) {
            if matches!(arg, Operand::Missing) {
                continue;
            }
            match scalar::numeric(&self.scalar(arg)?) {
                Ok(n) => *slot = n,
                Err(value) => return Ok(Some(value)),
            }
        }
        Ok(None)
    }

    fn offset(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let mut iter = args.into_iter();
        let original = match iter.next() {
            Some(Operand::Areas(areas)) if areas.len() == 1 => areas[0],
            Some(error @ Operand::Scalar(Value::Error(_))) => return Ok(error),
            _ => return Ok(Operand::error("#VALUE!")),
        };
        let mut numbers = [
            0.0,
            0.0,
            f64::from(original.row_count),
            f64::from(original.column_count),
        ];
        if let Some(error) = self.numbers(iter, &mut numbers)? {
            return Ok(Operand::Scalar(error));
        }
        let [rows, columns, height, width] = numbers.map(|n| n.trunc() as i64);
        let axis = |start, delta| {
            i64::from(start)
                .checked_add(delta)
                .and_then(|n| u32::try_from(n).ok())
        };
        let (Some(first_row), Some(first_column), Ok(row_count), Ok(column_count)) = (
            axis(original.first_row, rows),
            axis(original.first_column, columns),
            u32::try_from(height),
            u32::try_from(width),
        ) else {
            return Ok(Operand::error("#REF!"));
        };
        let area = CellRange {
            table: original.table,
            first_row,
            first_column,
            row_count,
            column_count,
        };
        if area.fits(table(self.model, area.table)?) {
            Ok(Operand::area(area))
        } else {
            Ok(Operand::error("#REF!"))
        }
    }

    fn sequence(&mut self, args: Vec<Operand>) -> Result<Operand> {
        let mut numbers = [1.0; 4];
        if let Some(error) = self.numbers(args.into_iter(), &mut numbers)? {
            return Ok(Operand::Scalar(error));
        }
        let [rows, columns, first, step] = numbers;
        if rows < 0.0 || columns < 0.0 {
            return Ok(Operand::error("#VALUE!"));
        }
        let shape = Shape {
            rows: rows as u32,
            columns: columns as u32,
        };
        if shape.rows == 0 || shape.columns == 0 {
            return Ok(Operand::error("#CALC!"));
        }
        self.generate(shape, |row, column| {
            let index = f64::from(row) * f64::from(shape.columns) + f64::from(column);
            scalar::number(first + step * index)
        })
    }
}
