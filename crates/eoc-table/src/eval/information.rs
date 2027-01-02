//! Functions that tell what a value or a reference is.
use super::signature::Signature;
use super::special::plain;
use super::{Engine, EvalError, Operand, Result, Value, scalar, start};
use crate::format::Culture;
use crate::formula::Parameter;
use crate::formula::Parameter::{InfoType, Reference};
use scalar::{Scalar, error, error_rank, number};

mod cell;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("CELL", &[InfoType, Reference], 1)
        .lifting(1)
        .volatile(),
    Signature::new("ERROR.TYPE", &[Parameter::Value], 1),
    Signature::new("FORMULATEXT", &[Reference], 1),
    Signature::new("INFO", &[InfoType], 1).lifting(1).volatile(),
    Signature::new("ISERR", &[Parameter::Value], 1),
    Signature::new("ISERROR", &[Parameter::Value], 1),
    Signature::new("ISEVEN", &[Parameter::Value], 1),
    Signature::new("ISFORMULA", &[Reference], 1),
    Signature::new("ISLOGICAL", &[Parameter::Value], 1),
    Signature::new("ISNA", &[Parameter::Value], 1),
    Signature::new("ISNONTEXT", &[Parameter::Value], 1),
    Signature::new("ISNUMBER", &[Parameter::Value], 1),
    Signature::new("ISODD", &[Parameter::Value], 1),
    Signature::new("ISTEXT", &[Parameter::Value], 1),
    Signature::new("N", &[Parameter::Value], 1),
    Signature::new("PHONETIC", &[Reference], 1),
    Signature::new("SHEET", &[Reference], 0),
    Signature::new("SHEETS", &[Reference], 0),
    Signature::new("TYPE", &[Parameter::Value], 1),
];

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    engine.information(name, args)
}

fn even(value: &Value, culture: Culture) -> Scalar<bool> {
    Ok(plain(value, culture)?.trunc() % 2.0 == 0.0)
}

fn apply(name: &str, value: &Value, culture: Culture) -> Scalar<Value> {
    let missing = |code: &str| code == "#N/A";
    Ok(Value::Boolean(match (name, value) {
        ("ISERROR", value) => matches!(value, Value::Error(_)),
        ("ISERR", value) => matches!(value, Value::Error(code) if !missing(code)),
        ("ISNA", value) => matches!(value, Value::Error(code) if missing(code)),
        ("ISTEXT", value) => matches!(value, Value::Text(_)),
        ("ISNONTEXT", value) => !matches!(value, Value::Text(_)),
        ("ISNUMBER", value) => matches!(value, Value::Number(_)),
        ("ISLOGICAL", value) => matches!(value, Value::Boolean(_)),
        ("ISEVEN", value) => even(value, culture)?,
        ("ISODD", value) => !even(value, culture)?,
        ("ERROR.TYPE", Value::Error(code)) => {
            let kind = match code.as_str() {
                "#SPILL!" => 9,
                "#CALC!" => 14,
                code => error_rank(code).ok_or_else(|| error("#N/A"))? + 1,
            };
            return Ok(number(kind as f64));
        }
        _ => return Err(error("#N/A")),
    }))
}

impl Engine<'_> {
    fn information(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        match name {
            "ISEVEN" | "ISODD" => {
                let inputs = self.toolpak_inputs(args)?;
                self.map_scalars(inputs, |values| {
                    apply(name, &values[0], culture).unwrap_or_else(|e| e)
                })
            }
            // N looks at the first cell only of a range.
            "N" => {
                let mut arg = args.remove(0);
                if let Operand::Areas(areas) = &arg {
                    let first = Operand::area(*areas.first().ok_or(EvalError::Limit)?);
                    arg = Operand::Scalar(self.selected(&first, 0, 0)?);
                }
                self.map_scalars(vec![arg], |values| match &values[0] {
                    value @ (Value::Number(_) | Value::Error(_)) => value.clone(),
                    Value::Boolean(true) => number(1.0),
                    _ => number(0.0),
                })
            }
            "CELL" => self.cell(args),
            "INFO" => self.info(args),
            // Text without a phonetic guide has none to show. This engine keeps no guides.
            "PHONETIC" => match args.remove(0) {
                Operand::Areas(_) => Ok(Operand::error("#N/A")),
                _ => Ok(Operand::error("#VALUE!")),
            },
            "TYPE" => self.type_code(args.remove(0)),
            "ISFORMULA" => self.is_formula(args.remove(0)),
            "FORMULATEXT" => self.formula_text(args.remove(0)),
            "SHEET" => self.sheet_number(args.into_iter().next()),
            "SHEETS" => self.sheet_count(args.into_iter().next()),
            _ => self.map_scalars(args, |values| {
                apply(name, &values[0], culture).unwrap_or_else(|e| e)
            }),
        }
    }

    fn type_code(&mut self, arg: Operand) -> Result<Operand> {
        if matches!(&arg, Operand::Array(_)) || !arg.shape().single() {
            return Ok(Operand::Scalar(number(64.0)));
        }
        let code = match self.scalar(arg)? {
            Value::Number(_) | Value::Blank => 1.0,
            Value::Text(_) => 2.0,
            Value::Boolean(_) => 4.0,
            Value::Error(_) => 16.0,
        };
        Ok(Operand::Scalar(number(code)))
    }

    /// The source of the formula in each cell of a reference.
    fn sources(&mut self, arg: Operand) -> Result<Option<(super::Shape, Vec<Option<String>>)>> {
        let Operand::Areas(areas) = arg else {
            return Ok(None);
        };
        let Some(area) = areas.first() else {
            return Ok(None);
        };
        let shape = super::Shape::of(*area);
        let first = start(*area);
        self.grid(shape)?;
        let sheet = self.sheet_values(area.table)?;
        let mut sources = Vec::new();
        for row in 0..shape.rows {
            for column in 0..shape.columns {
                let source = sheet
                    .formula(first.row + row, first.column + column)
                    .map(str::to_owned);
                sources.push(source);
            }
        }
        Ok(Some((shape, sources)))
    }

    fn is_formula(&mut self, arg: Operand) -> Result<Operand> {
        if let Operand::Scalar(Value::Error(_)) = arg {
            return Ok(arg);
        }
        let Some((shape, sources)) = self.sources(arg)? else {
            return Ok(Operand::error("#VALUE!"));
        };
        self.generate(shape, |row, column| {
            Value::Boolean(sources[(row * shape.columns + column) as usize].is_some())
        })
    }

    fn formula_text(&mut self, arg: Operand) -> Result<Operand> {
        if let Operand::Scalar(Value::Error(_)) = arg {
            return Ok(arg);
        }
        let Some((shape, sources)) = self.sources(arg)? else {
            return Ok(Operand::error("#VALUE!"));
        };
        self.generate(shape, |row, column| {
            match &sources[(row * shape.columns + column) as usize] {
                Some(source) if source.encode_utf16().count() <= 8192 => {
                    Value::Text(source.clone())
                }
                _ => error("#N/A"),
            }
        })
    }

    fn sheet_position(&self, table: eoc_model::ObjectId) -> Option<usize> {
        self.model
            .order()
            .iter()
            .filter(|&&id| self.model.sheet(id).is_some())
            .position(|&id| id == table)
    }

    fn sheet_number(&mut self, arg: Option<Operand>) -> Result<Operand> {
        let table = match arg {
            None => Some(self.at.table),
            Some(Operand::Areas(areas)) => areas.first().map(|area| area.table),
            Some(Operand::Scalar(error @ Value::Error(_))) => return Ok(Operand::Scalar(error)),
            Some(Operand::Array(_)) => None,
            Some(other) => match scalar::text(&self.scalar(other)?, self.culture) {
                Ok(name) => self.model.sheet_by_name(&name),
                Err(error) => return Ok(Operand::Scalar(error)),
            },
        };
        let position = table.and_then(|table| self.sheet_position(table));
        Ok(position.map_or_else(
            || Operand::error("#N/A"),
            |at| Operand::Scalar(number(at as f64 + 1.0)),
        ))
    }

    fn sheet_count(&mut self, arg: Option<Operand>) -> Result<Operand> {
        let count = match arg {
            None => {
                let order = self.model.order();
                order
                    .iter()
                    .filter(|&&id| self.model.sheet(id).is_some())
                    .count()
            }
            Some(Operand::Areas(areas)) => {
                let tables: std::collections::BTreeSet<_> =
                    areas.iter().map(|area| area.table).collect();
                tables.len()
            }
            Some(Operand::Scalar(error @ Value::Error(_))) => return Ok(Operand::Scalar(error)),
            Some(_) => return Ok(Operand::error("#N/A")),
        };
        Ok(Operand::Scalar(number(count as f64)))
    }
}
