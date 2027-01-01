//! Mathematical and trigonometric functions. Limits and conversions follow Excel's own answers.
use eoc_model::{WORKSHEET_COLUMNS, WORKSHEET_ROWS};

use super::{
    Engine, EvalError, Operand, Result, Shape, Value,
    call::fraction,
    scalar::{self, Scalar, error, number, numeric},
    signature::Signature,
    special::plain,
};
use crate::format::Culture;
use crate::formula::Parameter::*;

mod rounding;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("ABS", &[Number], 1),
    Signature::new("ACOS", &[Number], 1),
    Signature::new("ACOSH", &[Number], 1),
    Signature::new("ASIN", &[Number], 1),
    Signature::new("ASINH", &[Number], 1),
    Signature::new("ATAN", &[Number], 1),
    Signature::new("ATAN2", &[XNumber, YNumber], 2),
    Signature::new("ATANH", &[Number], 1),
    Signature::new("CEILING", &[Number, Multiple], 2),
    Signature::new("COMBIN", &[Number, Chosen], 2),
    Signature::new("COS", &[Number], 1),
    Signature::new("COSH", &[Number], 1),
    Signature::new("DEGREES", &[Number], 1),
    Signature::new("EVEN", &[Number], 1),
    Signature::new("EXP", &[Number], 1),
    Signature::new("FACT", &[Number], 1),
    Signature::new("FLOOR", &[Number, Multiple], 2),
    Signature::new("GCD", &[Number], 1).repeating(1, 255),
    Signature::new("INT", &[Number], 1),
    Signature::new("LCM", &[Number], 1).repeating(1, 255),
    Signature::new("LN", &[Number], 1),
    Signature::new("LOG", &[Number, Base], 1),
    Signature::new("MROUND", &[Number, Multiple], 2),
    Signature::new("ODD", &[Number], 1),
    Signature::new("POWER", &[Number, Exponent], 2),
    Signature::new("QUOTIENT", &[Number, Divisor], 2),
    Signature::new("RADIANS", &[Number], 1),
    Signature::new("RANDARRAY", &[Rows, Columns, Lowest, Highest, Whole], 0)
        .lifting(0b1_1111)
        .volatile()
        .array(),
    Signature::new("RANDBETWEEN", &[Lowest, Highest], 2).volatile(),
    Signature::new("ROUNDDOWN", &[Number, Digits], 2),
    Signature::new("ROUNDUP", &[Number, Digits], 2),
    Signature::new("SIGN", &[Number], 1),
    Signature::new("SIN", &[Number], 1),
    Signature::new("SINH", &[Number], 1),
    Signature::new("SQRT", &[Number], 1),
    Signature::new("TAN", &[Number], 1),
    Signature::new("TANH", &[Number], 1),
    Signature::new("TRUNC", &[Number, Digits], 1),
];

/// Excel gives up on the sine of larger angles.
const MAX_ANGLE: f64 = 134_217_728.0;
/// Integers above this are not exact.
const MAX_WHOLE: f64 = 9_007_199_254_740_992.0;
const MAX_ITEMS: f64 = 2_147_483_647.0;

fn invalid() -> Value {
    error("#NUM!")
}

fn angle(x: f64) -> Scalar<f64> {
    if x.abs() < MAX_ANGLE {
        Ok(x)
    } else {
        Err(invalid())
    }
}

/// Excel forms both hyperbolic sums from this power, so they overflow with it.
fn growth(x: f64) -> Scalar<f64> {
    let power = x.abs().exp();
    if power.is_finite() {
        Ok(x)
    } else {
        Err(invalid())
    }
}

fn one(name: &str, x: f64) -> Scalar<f64> {
    Ok(match name {
        "ABS" => x.abs(),
        "ACOS" if x.abs() <= 1.0 => x.acos(),
        "ACOSH" if x >= 1.0 => (x + (x * x - 1.0).sqrt()).ln(),
        "ASIN" if x.abs() <= 1.0 => x.asin(),
        "ASINH" => (x.abs() + (x * x + 1.0).sqrt()).ln().copysign(x),
        "ATAN" => x.atan(),
        "ATANH" if x.abs() < 1.0 => x.atanh(),
        "COS" => angle(x)?.cos(),
        "COSH" => growth(x)?.cosh(),
        "DEGREES" => x.to_degrees(),
        "EVEN" => rounding::even(x),
        "EXP" => x.exp(),
        "FACT" if (0.0..171.0).contains(&x.trunc()) => {
            (2..=x as u32).fold(1.0, |product, n| product * f64::from(n))
        }
        "INT" => rounding::whole(x),
        "LN" if x > 0.0 => x.ln(),
        "ODD" => rounding::odd(x),
        "RADIANS" => x.to_radians(),
        "SIGN" if x == 0.0 => 0.0,
        "SIGN" => x.signum(),
        "SIN" => angle(x)?.sin(),
        "SINH" => growth(x)?.sinh(),
        "SQRT" if x >= 0.0 => x.sqrt(),
        "TAN" => angle(x)?.tan(),
        "TANH" => x.tanh(),
        _ => return Err(invalid()),
    })
}

fn logarithm(x: f64, base: f64) -> Scalar<f64> {
    if x <= 0.0 || base <= 0.0 {
        return Err(invalid());
    }
    if base == 1.0 {
        return Err(error("#DIV/0!"));
    }
    Ok(x.ln() / base.ln())
}

fn combinations(items: f64, chosen: f64) -> Scalar<f64> {
    let (n, k) = (items.trunc(), chosen.trunc());
    if k < 0.0 || n < k || n >= MAX_ITEMS {
        return Err(invalid());
    }
    let mut result = 1.0_f64;
    for i in 1..=k.min(n - k) as u32 {
        let (top, i) = (n - k.min(n - k) + f64::from(i), f64::from(i));
        let product = result * top;
        result = if product.is_finite() {
            product / i
        } else {
            result * (top / i)
        };
        if result.is_infinite() {
            return Err(invalid());
        }
    }
    Ok(if result < MAX_WHOLE {
        result.round()
    } else {
        result
    })
}

fn two(name: &str, x: f64, y: f64) -> Scalar<f64> {
    Ok(match name {
        "ATAN2" if x == 0.0 && y == 0.0 => return Err(error("#DIV/0!")),
        "ATAN2" => (y + 0.0).atan2(x),
        "CEILING" => rounding::ceiling(x, y)?,
        "COMBIN" => combinations(x, y)?,
        "FLOOR" => rounding::floor(x, y)?,
        "LOG" => logarithm(x, y)?,
        "POWER" => scalar::power(x, y)?,
        "ROUNDDOWN" | "TRUNC" => rounding::places(x, y, false),
        "ROUNDUP" => rounding::places(x, y, true),
        _ => return Err(invalid()),
    })
}

fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let x = numeric(&args[0], culture)?;
    let result = match args.get(1) {
        Some(y) => two(name, x, numeric(y, culture)?),
        None if name == "LOG" => two(name, x, 10.0),
        None if name == "TRUNC" => two(name, x, 0.0),
        None => one(name, x),
    };
    Ok(number(result?))
}

/// Functions of the former Analysis ToolPak convert the second argument first.
fn apply_plain(name: &str, args: &[Value], culture: Culture, chance: f64) -> Scalar<Value> {
    let y = plain(&args[1], culture)?;
    let x = plain(&args[0], culture)?;
    Ok(number(match name {
        "MROUND" => rounding::multiple(x, y)?,
        "QUOTIENT" if y == 0.0 => return Err(error("#DIV/0!")),
        "QUOTIENT" => (x / y).trunc(),
        "RANDBETWEEN" if x <= y => {
            let low = x.ceil();
            low + (chance * (y.floor() - low + 1.0).max(1.0)).floor()
        }
        _ => return Err(invalid()),
    }))
}

fn divisor(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn whole(name: &str, values: &[f64]) -> Scalar<f64> {
    let mut result = u64::from(name == "LCM");
    for &n in values {
        let n = n.trunc();
        if !(0.0..MAX_WHOLE).contains(&n) {
            return Err(invalid());
        }
        let n = n as u64;
        result = if name == "GCD" {
            divisor(result, n)
        } else if n == 0 || result == 0 {
            0
        } else {
            (result / divisor(result, n))
                .checked_mul(n)
                .filter(|m| (*m as f64) < MAX_WHOLE)
                .ok_or_else(invalid)?
        };
    }
    Ok(result as f64)
}

fn random_array(engine: &mut Engine<'_>, args: Vec<Operand>, site: u64) -> Result<Operand> {
    let mut args = args.into_iter();
    let mut numbers = [1.0, 1.0, 0.0, 1.0];
    if let Some(found) = engine.numbers(args.by_ref().take(4), &mut numbers)? {
        return Ok(Operand::Scalar(found));
    }
    let integers = match args.next() {
        None | Some(Operand::Missing) => false,
        Some(arg) => match scalar::logical(&engine.scalar(arg)?) {
            Ok(integers) => integers,
            Err(found) => return Ok(Operand::Scalar(found)),
        },
    };
    let [rows, columns, low, high] = numbers;
    let broken = integers && (low.fract() != 0.0 || high.fract() != 0.0);
    if rows < 0.0 || columns < 0.0 || low > high || broken {
        return Ok(Operand::error("#VALUE!"));
    }
    let shape = Shape {
        rows: rows as u32,
        columns: columns as u32,
    };
    if shape.rows == 0 || shape.columns == 0 {
        return Ok(Operand::error("#CALC!"));
    }
    if shape.rows > WORKSHEET_ROWS || shape.columns > WORKSHEET_COLUMNS {
        return Ok(Operand::error("#VALUE!"));
    }
    let stream = engine.random_cell(site)?;
    engine.generate(shape, |row, column| {
        let index = u64::from(row) * u64::from(shape.columns) + u64::from(column);
        let chance = fraction(stream, index);
        number(if integers {
            low + (chance * (high - low + 1.0)).floor()
        } else {
            low + chance * (high - low)
        })
    })
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    site: u64,
) -> Result<Operand> {
    let culture = engine.culture;
    match name {
        "RANDARRAY" => random_array(engine, args, site),
        "GCD" | "LCM" => Ok(Operand::Scalar(match engine.plain_numbers(args)? {
            Ok(values) => whole(name, &values).map_or_else(|e| e, number),
            Err(error) => error,
        })),
        "MROUND" | "QUOTIENT" | "RANDBETWEEN" => {
            let inputs = engine.toolpak_inputs(args)?;
            let stream = if name == "RANDBETWEEN" {
                engine.random_cell(site)?
            } else {
                0
            };
            let mut drawn = 0;
            engine.map_scalars(inputs, |values| {
                let chance = fraction(stream, drawn);
                drawn += 1;
                apply_plain(name, values, culture, chance).unwrap_or_else(|e| e)
            })
        }
        _ if super::signature::find(name).is_some() => engine.map_scalars(args, |values| {
            apply(name, values, culture).unwrap_or_else(|e| e)
        }),
        _ => Err(EvalError::Unsupported(name.into())),
    }
}
