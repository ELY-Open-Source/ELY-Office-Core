//! Functions that find values and name places.
use super::*;
use crate::eval::signature::Signature;
use crate::formula::Parameter::{
    Anchoring, Column, LookupRange, LookupValue, MatchType, Reference, ReferenceStyle, ReturnRange,
    Row, SheetName, Table,
};

pub(in crate::eval) const SIGNATURES: &[Signature] = &[
    Signature::new(
        "ADDRESS",
        &[Row, Column, Anchoring, ReferenceStyle, SheetName],
        2,
    ),
    Signature::new("AREAS", &[Reference], 1),
    Signature::new("HLOOKUP", &[LookupValue, Table, Row, MatchType], 3),
    Signature::new("LOOKUP", &[LookupValue, LookupRange, ReturnRange], 2),
];

pub(in crate::eval) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    let args = args.into_iter();
    finish(match name {
        "ADDRESS" => address(engine, args),
        "AREAS" => areas(args),
        "HLOOKUP" => search::find(engine, name, args),
        "LOOKUP" => search::lookup(engine, args),
        _ => Err(EvalError::Unsupported(name.into()).into()),
    })
}

fn areas(mut args: Args) -> Checked<Operand> {
    match next(&mut args)? {
        Operand::Areas(areas) => Ok(Operand::Scalar(Value::Number(areas.len() as f64))),
        Operand::Scalar(error @ Value::Error(_)) => Err(error.into()),
        _ => Err(invalid().into()),
    }
}

/// Excel quotes a sheet name that could be read as something else.
fn titled(name: &str) -> String {
    let simple = |text: &str| {
        text.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    };
    let (book, sheet) = name
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .unwrap_or(("", name));
    let plain = simple(book)
        && simple(sheet)
        && sheet.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && crate::formula::valid_name(sheet);
    if plain || name.is_empty() {
        name.to_owned()
    } else {
        crate::formula::quote_sheet(name)
    }
}

fn address(engine: &mut Engine<'_>, args: Args) -> Checked<Operand> {
    let culture = engine.culture;
    let mut inputs: Vec<_> = args.collect();
    if matches!(inputs.get(4), Some(Operand::Missing)) {
        inputs.pop();
    }
    for (index, input) in inputs.iter_mut().enumerate() {
        if matches!(input, Operand::Missing) {
            *input = Operand::Scalar(match index {
                2 => Value::Number(1.0),
                3 => Value::Boolean(true),
                _ => invalid(),
            });
        }
    }
    Ok(engine.map_scalars(inputs, |values| {
        let result = || -> scalar::Scalar<Value> {
            if let Some(error) = values.iter().find(|v| matches!(v, Value::Error(_))) {
                return Err(error.clone());
            }
            let row = integer(&values[0], culture)?;
            let column = integer(&values[1], culture)?;
            let anchoring = values
                .get(2)
                .map_or(Ok(1), |value| integer(value, culture))?;
            let a1 = values.get(3).map_or(Ok(true), scalar::logical)?;
            let (fixed_row, fixed_column) = (anchoring <= 2, matches!(anchoring, 1 | 3));
            // A relative part in R1C1 style is a distance, which may be zero or negative.
            let reaches = |index: i64, fixed: bool, most: u32| {
                let most = i64::from(most);
                if a1 || fixed {
                    (1..=most).contains(&index)
                } else {
                    index.abs() < most
                }
            };
            if !reaches(row, fixed_row, eoc_model::WORKSHEET_ROWS)
                || !reaches(column, fixed_column, eoc_model::WORKSHEET_COLUMNS)
                || !(1..=4).contains(&anchoring)
            {
                return Err(invalid());
            }
            let place = if a1 {
                let mut place = String::new();
                crate::formula::Endpoint {
                    row: Some(row as u32 - 1),
                    column: Some(column as u32 - 1),
                    absolute_row: fixed_row,
                    absolute_column: fixed_column,
                }
                .write(&mut place);
                place
            } else {
                let part = |letter: char, index: i64, fixed: bool| {
                    if fixed {
                        format!("{letter}{index}")
                    } else if index == 0 {
                        letter.to_string()
                    } else {
                        format!("{letter}[{index}]")
                    }
                };
                part('R', row, fixed_row) + &part('C', column, fixed_column)
            };
            Ok(Value::Text(match values.get(4) {
                None => place,
                Some(name) => {
                    let name = scalar::text(name, culture)?;
                    format!("{}!{place}", titled(&name))
                }
            }))
        };
        result().unwrap_or_else(|e| e)
    })?)
}
