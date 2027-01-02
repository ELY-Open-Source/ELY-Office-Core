use eoc_model::WORKSHEET_ROWS;

use super::{
    CellRange, Engine, EvalError, ObjectId, Operand, Result, Shape, Value, array::sized,
    reference::Load, scalar, signature,
};

pub(crate) fn function(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    let bare = upper.strip_prefix("_XLFN.").unwrap_or(&upper);
    let bare = bare.strip_prefix("_XLWS.").unwrap_or(bare);
    let bare = bare
        .strip_prefix("COM.MICROSOFT.")
        .filter(|n| crate::formula::microsoft_extension(n))
        .or_else(|| {
            let extended = bare.starts_with("COM.MICROSOFT.") || bare.starts_with("LEGACY.");
            crate::formula::names::from_open(bare).filter(|_| extended)
        })
        .unwrap_or(bare);
    bare.to_owned()
}

pub(super) fn arity(name: &str, count: usize) -> Result<bool> {
    Ok(match name {
        "NOW" | "TODAY" | "RAND" | "TRUE" | "FALSE" | "PI" | "NA" => count == 0,
        "IF" | "FILTER" | "TAKE" | "MATCH" | "SUMIF" | "AVERAGEIF" | "XIRR" => {
            (2..=3).contains(&count)
        }
        "IFERROR" | "IFNA" | "ROUND" | "MOD" | "TEXT" | "COUNTIF" | "PERMUT" | "LARGE"
        | "EDATE" | "MMULT" => count == 2,
        "SUM" | "MIN" | "MAX" | "COUNT" | "COUNTA" => count <= 255,
        "SUBTOTAL" | "CHOOSE" | "NPV" | "SORTBY" => (2..=255).contains(&count),
        "AVERAGE" | "AND" | "OR" | "XOR" | "PRODUCT" | "SUMSQ" | "SUMPRODUCT" | "MEDIAN"
        | "STDEV" | "STDEV.S" => (1..=255).contains(&count),
        "NOT" | "ISBLANK" | "ISREF" | "LOG10" | "LEN" | "HEX2DEC" | "ROWS" | "COLUMNS"
        | "TRANSPOSE" | "MDETERM" | "MINVERSE" | "MUNIT" => count == 1,
        "OFFSET" | "PMT" => (3..=5).contains(&count),
        "INDIRECT" | "LEFT" | "HYPERLINK" | "IRR" | "DELTA" | "GESTEP" | "DEC2HEX" => {
            (1..=2).contains(&count)
        }
        "SEQUENCE" | "SORT" => (1..=4).contains(&count),
        "UNIQUE" => (1..=3).contains(&count),
        "CONCAT" => (1..=254).contains(&count),
        "IFS" | "COUNTIFS" => (2..=254).contains(&count) && count.is_multiple_of(2),
        "SWITCH" => (3..=254).contains(&count),
        "LET" => (3..=253).contains(&count) && !count.is_multiple_of(2),
        "LAMBDA" => (1..=254).contains(&count),
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => {
            (3..=255).contains(&count) && !count.is_multiple_of(2)
        }
        "AGGREGATE" => (3..=255).contains(&count),
        "DATE" | "DATEDIF" | "CONVERT" | "XNPV" | "DSUM" | "DAVERAGE" | "DCOUNT" | "DCOUNTA"
        | "DMAX" | "DMIN" | "DPRODUCT" | "DGET" | "DSTDEV" | "DSTDEVP" | "DVAR" | "DVARP" => {
            count == 3
        }
        "INDEX" | "XMATCH" => (2..=4).contains(&count),
        "VLOOKUP" => (3..=4).contains(&count),
        "XLOOKUP" => (3..=6).contains(&count),
        "ROW" | "COLUMN" => count <= 1,
        _ => match signature::find(name) {
            Some(row) => row.accepts(count),
            None => return Err(EvalError::Unsupported(name.to_owned())),
        },
    })
}

// SplitMix64 finalization indexes the deterministic stream by cell and expression position.
pub(super) fn position(seed: u64, index: u64) -> u64 {
    let mut word = seed ^ index.wrapping_add(0x9e37_79b9_7f4a_7c15);
    word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    word ^ (word >> 31)
}

/// A number from 0 up to but not including 1, drawn from a stream.
pub(super) fn fraction(stream: u64, index: u64) -> f64 {
    let word = if index == 0 {
        stream
    } else {
        position(stream, index)
    };
    (word >> 11) as f64 / (1_u64 << 53) as f64
}

/// Whether a function calculates each value of an array at this argument.
fn takes_one(name: &str, index: usize) -> bool {
    match name {
        "SEQUENCE" => true,
        "SUBTOTAL" | "MUNIT" => index == 0,
        "AGGREGATE" | "INDIRECT" => index < 2,
        "OFFSET" => index > 0,
        "TAKE" | "UNIQUE" => index == 1 || index == 2,
        "SORT" => index == 3,
        "SORTBY" => index > 0 && index.is_multiple_of(2),
        _ => signature::find(name).is_some_and(|row| row.lifts(index)),
    }
}

/// Whether a function gives an array even where a single value is left.
fn builds(name: &str) -> bool {
    matches!(
        name,
        "CHOOSECOLS"
            | "CHOOSEROWS"
            | "DROP"
            | "EXPAND"
            | "FILTER"
            | "HSTACK"
            | "MINVERSE"
            | "MMULT"
            | "MODE.MULT"
            | "MUNIT"
            | "RANDARRAY"
            | "SEQUENCE"
            | "SORT"
            | "SORTBY"
            | "TAKE"
            | "TEXTSPLIT"
            | "TOCOL"
            | "TOROW"
            | "TRANSPOSE"
            | "TRIMRANGE"
            | "UNIQUE"
            | "VSTACK"
            | "WRAPCOLS"
            | "WRAPROWS"
    )
}

impl Engine<'_> {
    pub(super) fn call(
        &mut self,
        name: &str,
        args: Vec<Operand>,
        owner: ObjectId,
        site: u64,
    ) -> Result<Load> {
        if let Some(grid) = self.lifted(name, &args, owner, site)? {
            return Ok(Load::Done(grid));
        }
        let one_by_one = |(index, arg): (usize, &Operand)| {
            let searched =
                matches!(name, "MATCH" | "NOT" | "VLOOKUP" | "XLOOKUP" | "XMATCH") && index == 0;
            matches!(arg, Operand::Array(_)) && (searched || takes_one(name, index))
        };
        // A row of an array is an array, even in a single column.
        let row = |arg: &Operand| matches!(arg, Operand::Array(grid) if grid.shape.rows > 1 && grid.shape.columns == 1);
        let whole = match (name, args.as_slice()) {
            ("INDEX", [from, _]) => row(from),
            ("REGEXEXTRACT", [_, _, Operand::Scalar(Value::Number(mode)), ..]) => *mode == 1.0,
            _ => false,
        };
        let array = whole || builds(name) || args.iter().enumerate().any(one_by_one);
        let value = match name {
            "TRUE" => Operand::Scalar(Value::Boolean(true)),
            "FALSE" => Operand::Scalar(Value::Boolean(false)),
            "NOW" => Operand::Scalar(scalar::number(self.context.now)),
            "TODAY" => Operand::Scalar(scalar::number(self.context.now.floor())),
            "RAND" => Operand::Scalar(Value::Number(fraction(self.random_cell(site)?, 0))),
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
                let text = match scalar::text(&text, self.culture) {
                    Ok(text) => text,
                    Err(e) => return Ok(Load::Done(Operand::Scalar(e))),
                };
                let a1 = match iter.next() {
                    None => true,
                    Some(item) => match scalar::logical(&self.scalar(item)?) {
                        Ok(a1) => a1,
                        Err(e) => return Ok(Load::Done(Operand::Scalar(e))),
                    },
                };
                return self.indirect(&text, a1, owner);
            }
            "SEQUENCE" => self.sequence(args)?,
            "SUBTOTAL" => self.subtotal(args)?,
            "PI" | "NA" | "ROUND" | "MOD" | "LOG10" | "ISBLANK" | "LEN" | "LEFT" | "TEXT"
            | "CONCAT" | "HYPERLINK" => self.ordinary(name, args)?,
            "NPV" | "IRR" | "XIRR" | "XNPV" | "PMT" | "DATE" | "DATEDIF" | "EDATE" | "CONVERT"
            | "DELTA" | "GESTEP" | "HEX2DEC" | "DEC2HEX" => self.special(name, args)?,
            "INDEX" | "MATCH" | "VLOOKUP" | "XLOOKUP" | "XMATCH" | "ROW" | "COLUMN" | "ROWS"
            | "COLUMNS" | "ISREF" | "FILTER" | "SORT" | "SORTBY" | "UNIQUE" | "TAKE"
            | "TRANSPOSE" | "MMULT" | "MDETERM" | "MINVERSE" | "MUNIT" => {
                self.lookup(name, args)?
            }
            _ => match signature::evaluator(name) {
                Some(evaluate) => evaluate(self, name, args, site)?,
                None => self.aggregate(name, args)?,
            },
        };
        Ok(Load::Done(match value {
            failure @ Operand::Scalar(Value::Error(_)) if builds(name) => failure,
            value => sized(value, array),
        }))
    }

    /// The random stream of one call. It depends on the sheet, the cell and the place in the formula.
    pub(super) fn random_cell(&self, site: u64) -> Result<u64> {
        let sheet = if let Some(sheet) = self.model.sheet(self.at.table) {
            sheet.name.bytes().fold(position(site, 0), |state, byte| {
                position(state, u64::from(byte))
            })
        } else {
            let order = self
                .model
                .order()
                .iter()
                .position(|&id| id == self.at.table)
                .ok_or(EvalError::Limit)?;
            position(position(site, 1), order as u64)
        };
        let cell = (u64::from(self.at.row) << 32) | u64::from(self.at.column);
        Ok(position(sheet, cell))
    }

    /// An array where a function takes one value gives one result for each element.
    fn lifted(
        &mut self,
        name: &str,
        args: &[Operand],
        owner: ObjectId,
        site: u64,
    ) -> Result<Option<Operand>> {
        let takes_one = |index: usize| takes_one(name, index);
        let mut shape = Shape::ONE;
        for (index, arg) in args.iter().enumerate() {
            if takes_one(index) {
                shape = shape.join(arg.shape());
            }
        }
        if shape.single() {
            return Ok(None);
        }
        let mut grids = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            grids.push(match arg {
                Operand::Array(_) | Operand::Areas(_) if takes_one(index) => {
                    Some(self.materialize(arg.clone())?)
                }
                _ => None,
            });
        }
        let mut output = self.grid(shape)?;
        let mut sorted = false;
        for row in 0..shape.rows {
            for column in 0..shape.columns {
                self.steps(1)?;
                // Excel sorts for the first valid order only.
                if sorted {
                    output.values.push(if args.len() == 3 {
                        Value::Number(0.0)
                    } else {
                        scalar::error("#VALUE!")
                    });
                    continue;
                }
                let mut one = Vec::with_capacity(args.len());
                for (arg, grid) in args.iter().zip(&grids) {
                    one.push(match grid {
                        Some(grid) => Operand::Scalar(
                            grid.get(row, column)
                                .cloned()
                                .unwrap_or_else(|| scalar::error("#N/A")),
                        ),
                        None => arg.clone(),
                    });
                }
                let value = match self.call(name, one, owner, site)? {
                    // An array cannot hold references.
                    Load::Done(Operand::Areas(_)) => scalar::error("#VALUE!"),
                    Load::Done(result) => {
                        sorted =
                            name == "SORTBY" && !matches!(result, Operand::Scalar(Value::Error(_)));
                        self.selected(&result, 0, 0)?
                    }
                    Load::Name { .. } => scalar::error("#VALUE!"),
                };
                if let Value::Text(text) | Value::Error(text) = &value {
                    self.charge(text.len())?;
                }
                output.values.push(value);
            }
        }
        Ok(Some(output.result()))
    }

    pub(super) fn numbers(
        &mut self,
        args: impl Iterator<Item = Operand>,
        numbers: &mut [f64],
    ) -> Result<Option<Value>> {
        for (arg, slot) in args.zip(numbers) {
            if matches!(arg, Operand::Missing) {
                continue;
            }
            match scalar::numeric(&self.scalar(arg)?, self.culture) {
                Ok(n) => *slot = n,
                Err(value) => return Ok(Some(value)),
            }
        }
        Ok(None)
    }

    fn offset(&mut self, args: Vec<Operand>) -> Result<Operand> {
        if let Some(error) = args
            .iter()
            .find(|arg| matches!(arg, Operand::Scalar(Value::Error(_))))
        {
            return Ok(error.clone());
        }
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
        // A negative size counts back from the moved corner.
        let axis = |start, delta: i64, size: i64| {
            i64::from(start)
                .checked_add(delta)?
                .checked_add(if size < 0 { size + 1 } else { 0 })
                .and_then(|n| u32::try_from(n).ok())
        };
        let (Some(first_row), Some(first_column), Ok(row_count), Ok(column_count)) = (
            axis(original.first_row, rows, height),
            axis(original.first_column, columns, width),
            u32::try_from(height.unsigned_abs()),
            u32::try_from(width.unsigned_abs()),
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
        if area.fits(self.sheet_values(area.table)?) {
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
        if rows < 0.0 || columns < 0.0 || rows >= f64::from(WORKSHEET_ROWS) + 1.0 {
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
