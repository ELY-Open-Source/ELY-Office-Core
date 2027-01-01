//! Statistical functions and their older names. Limits and conversions follow Excel's own answers.
use super::{
    CellRange, Engine, EvalError, Operand, Result, Shape, Value,
    scalar::{Scalar, error, number, numeric},
    signature::Signature,
};
use crate::format::Culture;
use crate::formula::Parameter::*;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("COUNTBLANK", &[Range], 1),
    Signature::new("MODE", &[Number], 1).repeating(1, 255),
    Signature::new("MODE.SNGL", &[Number], 1).repeating(1, 255),
    Signature::new("PERCENTILE", &[Range, Percentile], 2),
    Signature::new("PERCENTILE.EXC", &[Range, Percentile], 2),
    Signature::new("PERCENTILE.INC", &[Range, Percentile], 2),
    Signature::new("QUARTILE", &[Range, Quartile], 2),
    Signature::new("QUARTILE.EXC", &[Range, Quartile], 2),
    Signature::new("QUARTILE.INC", &[Range, Quartile], 2),
    Signature::new("RANK", &[Number, Range, Order], 2),
    Signature::new("RANK.AVG", &[Number, Range, Order], 2),
    Signature::new("RANK.EQ", &[Number, Range, Order], 2),
    Signature::new("SMALL", &[Range, Rank], 2),
    Signature::new("STDEV.P", &[Number], 1).repeating(1, 255),
    Signature::new("STDEVP", &[Number], 1).repeating(1, 255),
    Signature::new("VAR", &[Number], 1).repeating(1, 255),
    Signature::new("VAR.P", &[Number], 1).repeating(1, 255),
    Signature::new("VAR.S", &[Number], 1).repeating(1, 255),
    Signature::new("VARP", &[Number], 1).repeating(1, 255),
];

/// Text never names a direction, not even when it holds a number.
fn ascending(order: Option<&Value>, culture: Culture) -> Scalar<bool> {
    match order {
        None => Ok(false),
        Some(Value::Text(_)) => Err(error("#VALUE!")),
        Some(value) => Ok(numeric(value, culture)? != 0.0),
    }
}

fn rank(name: &str, args: &[Value], items: &Scalar<Vec<f64>>, culture: Culture) -> Scalar<Value> {
    let x = numeric(&args[0], culture)?;
    let up = ascending(args.get(1), culture)?;
    let items = items.as_ref().map_err(Clone::clone)?;
    let equal = items.iter().filter(|&&n| n == x).count();
    if equal == 0 {
        return Err(error("#N/A"));
    }
    let before = items.iter().filter(|&&n| if up { n < x } else { n > x });
    let first = before.count() as f64 + 1.0;
    Ok(number(if name == "RANK.AVG" {
        first + (equal - 1) as f64 / 2.0
    } else {
        first
    }))
}

impl Engine<'_> {
    /// The numbers of some ranges in reading order, or their first error.
    fn range_numbers(&mut self, areas: Vec<CellRange>) -> Result<Scalar<Vec<f64>>> {
        let mut items = Vec::new();
        for area in areas {
            for cell in self.populated(area)? {
                match self.value(cell)? {
                    Value::Number(n) => {
                        self.charge(size_of::<f64>())?;
                        items.push(n);
                    }
                    found @ Value::Error(_) => return Ok(Err(found)),
                    _ => {}
                }
            }
        }
        Ok(Ok(items))
    }

    fn ranked(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let areas = match args.remove(1) {
            Operand::Areas(areas) => areas,
            Operand::Scalar(found @ Value::Error(_)) => return Ok(Operand::Scalar(found)),
            _ => return Ok(Operand::error("#VALUE!")),
        };
        let items = self.range_numbers(areas)?;
        let culture = self.culture;
        self.map_scalars(args, |values| {
            rank(name, values, &items, culture).unwrap_or_else(|e| e)
        })
    }

    /// Empty cells and cells that show an empty text.
    fn blanks(&mut self, arg: Operand) -> Result<Operand> {
        let area = match arg {
            Operand::Areas(areas) if areas.len() == 1 => areas[0],
            Operand::Scalar(found @ Value::Error(_)) => return Ok(Operand::Scalar(found)),
            _ => return Ok(Operand::error("#VALUE!")),
        };
        let shape = Shape::of(area);
        let mut count = f64::from(shape.rows) * f64::from(shape.columns);
        for cell in self.populated(area)? {
            match self.value(cell)? {
                Value::Blank => {}
                Value::Text(text) if text.is_empty() => {}
                _ => count -= 1.0,
            }
        }
        Ok(Operand::Scalar(number(count)))
    }
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    mut args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    match name {
        "COUNTBLANK" => engine.blanks(args.remove(0)),
        "RANK" | "RANK.AVG" | "RANK.EQ" => engine.ranked(name, args),
        _ if super::signature::find(name).is_some() => engine.aggregate(name, args),
        _ => Err(EvalError::Unsupported(name.into())),
    }
}
