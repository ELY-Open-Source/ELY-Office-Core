use super::{
    Engine, EvalError, Operand, Result, Value,
    scalar::{Scalar, error, number, numeric, text},
};
use crate::format::Locale;

mod calendar;
mod finance;
mod units;

pub(super) use calendar::parse_date;

impl Engine<'_> {
    pub(super) fn special(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let locale = self.locale;
        match name {
            "NPV" | "IRR" | "XIRR" | "XNPV" => self.cash_flows(name, args),
            "DATE" | "DATEDIF" | "EDATE" => {
                let Some(calendar) =
                    calendar::Calendar::new(self.model.calculation_settings().date_system)
                else {
                    return Ok(Operand::error("#NUM!"));
                };
                self.map_scalars(args, |values| {
                    calendar
                        .calculate(name, values, locale)
                        .unwrap_or_else(|err| err)
                })
            }
            "PMT" | "CONVERT" | "DELTA" | "GESTEP" | "HEX2DEC" | "DEC2HEX" => self
                .map_scalars(args, |values| {
                    evaluate(name, values, locale).unwrap_or_else(|err| err)
                }),
            _ => Err(EvalError::Unsupported(name.into())),
        }
    }
}

fn evaluate(name: &str, args: &[Value], locale: Locale) -> Scalar<Value> {
    if let Some(err) = args.iter().find(|v| matches!(v, Value::Error(_))) {
        return Err(err.clone());
    }
    match name {
        "PMT" => finance::payment(args, locale),
        "CONVERT" => units::convert(args, locale),
        "DELTA" | "GESTEP" => {
            let left = numeric(&args[0], locale)?;
            let right = numeric(args.get(1).unwrap_or(&Value::Blank), locale)?;
            let yes = if name == "DELTA" {
                left == right
            } else {
                left >= right
            };
            Ok(number(if yes { 1.0 } else { 0.0 }))
        }
        "DEC2HEX" => decimal(args, locale),
        "HEX2DEC" => hexadecimal(&args[0]),
        _ => Err(error("#VALUE!")),
    }
}

// HEX2DEC and DEC2HEX use a signed 40-bit two's-complement representation.
const SIGN: i64 = 1 << 39;

fn hexadecimal(value: &Value) -> Scalar<Value> {
    let digits = text(value, Locale::EnUs)?;
    if digits.is_empty() || digits.len() > 10 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("#NUM!"));
    }
    let raw = i64::from_str_radix(&digits, 16).map_err(|_| error("#NUM!"))?;
    let signed = if raw >= SIGN { raw - 2 * SIGN } else { raw };
    Ok(number(signed as f64))
}

fn decimal(args: &[Value], locale: Locale) -> Scalar<Value> {
    let n = numeric(&args[0], locale)?.trunc() as i64;
    if !(-SIGN..SIGN).contains(&n) {
        return Err(error("#NUM!"));
    }
    if n < 0 {
        return Ok(Value::Text(format!("{:010X}", n + 2 * SIGN)));
    }
    let width = match args.get(1) {
        None | Some(Value::Blank) => return Ok(Value::Text(format!("{n:X}"))),
        Some(value) => numeric(value, locale)?.trunc() as usize,
    };
    if !(1..=10).contains(&width) {
        return Err(error("#NUM!"));
    }
    let digits = format!("{n:0width$X}");
    if digits.len() > width {
        return Err(error("#NUM!"));
    }
    Ok(Value::Text(digits))
}
