//! Mathematical and trigonometric functions. Limits and conversions follow Excel's own answers.
use std::f64::consts::{FRAC_PI_2, PI};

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

mod numerals;
mod rounding;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("ABS", &[Number], 1),
    Signature::new("ACOS", &[Number], 1),
    Signature::new("ACOSH", &[Number], 1),
    Signature::new("ACOT", &[Number], 1),
    Signature::new("ACOTH", &[Number], 1),
    Signature::new("ARABIC", &[Text], 1),
    Signature::new("ASIN", &[Number], 1),
    Signature::new("ASINH", &[Number], 1),
    Signature::new("ATAN", &[Number], 1),
    Signature::new("ATAN2", &[XNumber, YNumber], 2),
    Signature::new("ATANH", &[Number], 1),
    Signature::new("BASE", &[Number, Base, Length], 2),
    Signature::new("CEILING", &[Number, Multiple], 2),
    Signature::new("CEILING.MATH", &[Number, Multiple, Mode], 1),
    Signature::new("CEILING.PRECISE", &[Number, Multiple], 1),
    Signature::new("COMBIN", &[Number, Chosen], 2),
    Signature::new("COMBINA", &[Number, Chosen], 2),
    Signature::new("COS", &[Number], 1),
    Signature::new("COSH", &[Number], 1),
    Signature::new("COT", &[Number], 1),
    Signature::new("COTH", &[Number], 1),
    Signature::new("CSC", &[Number], 1),
    Signature::new("CSCH", &[Number], 1),
    Signature::new("DECIMAL", &[Text, Base], 2),
    Signature::new("DEGREES", &[Number], 1),
    Signature::new("EVEN", &[Number], 1),
    Signature::new("EXP", &[Number], 1),
    Signature::new("FACT", &[Number], 1),
    Signature::new("FACTDOUBLE", &[Number], 1),
    Signature::new("FLOOR", &[Number, Multiple], 2),
    Signature::new("FLOOR.MATH", &[Number, Multiple, Mode], 1),
    Signature::new("FLOOR.PRECISE", &[Number, Multiple], 1),
    Signature::new("GCD", &[Number], 1).repeating(1, 255),
    Signature::new("INT", &[Number], 1),
    Signature::new("ISO.CEILING", &[Number, Multiple], 1),
    Signature::new("LCM", &[Number], 1).repeating(1, 255),
    Signature::new("LN", &[Number], 1),
    Signature::new("LOG", &[Number, Base], 1),
    Signature::new("MROUND", &[Number, Multiple], 2),
    Signature::new("MULTINOMIAL", &[Number], 1).repeating(1, 255),
    Signature::new("ODD", &[Number], 1),
    Signature::new("PERCENTOF", &[Range, Range], 2),
    Signature::new("POWER", &[Number, Exponent], 2),
    Signature::new("QUOTIENT", &[Number, Divisor], 2),
    Signature::new("RADIANS", &[Number], 1),
    Signature::new("RANDARRAY", &[Rows, Columns, Lowest, Highest, Whole], 0)
        .lifting(0b1_1111)
        .volatile()
        .array(),
    Signature::new("RANDBETWEEN", &[Lowest, Highest], 2).volatile(),
    Signature::new("ROMAN", &[Number, Mode], 1),
    Signature::new("ROUNDDOWN", &[Number, Digits], 2),
    Signature::new("ROUNDUP", &[Number, Digits], 2),
    Signature::new("SEC", &[Number], 1),
    Signature::new("SECH", &[Number], 1),
    Signature::new("SERIESSUM", &[XNumber, Exponent, Step, Coefficients], 4),
    Signature::new("SIGN", &[Number], 1),
    Signature::new("SIN", &[Number], 1),
    Signature::new("SINH", &[Number], 1),
    Signature::new("SQRT", &[Number], 1),
    Signature::new("SQRTPI", &[Number], 1),
    Signature::new("SUMX2MY2", &[KnownX, KnownY], 2),
    Signature::new("SUMX2PY2", &[KnownX, KnownY], 2),
    Signature::new("SUMXMY2", &[KnownX, KnownY], 2),
    Signature::new("TAN", &[Number], 1),
    Signature::new("TANH", &[Number], 1),
    Signature::new("TRUNC", &[Number, Digits], 1),
];

/// Excel gives up on the sine of larger angles.
const MAX_ANGLE: f64 = 134_217_728.0;
/// Integers above this are not exact.
const MAX_WHOLE: f64 = 9_007_199_254_740_992.0;
const MAX_ITEMS: f64 = 2_147_483_647.0;
const MAX_FACTORIAL: f64 = 170.0;

fn invalid() -> Value {
    error("#NUM!")
}

/// Half the distance between pi and its nearest 64-bit value, with which Excel reduces angles.
const HALF_TURN_ERROR: f64 = 2.508_278_806_334_165_5e-20;

/// Sine and cosine as Excel sees them, also where the angle is close to a multiple of pi.
fn circle(x: f64) -> Scalar<(f64, f64)> {
    if x.abs() >= MAX_ANGLE {
        return Err(invalid());
    }
    let shift = (x / FRAC_PI_2).round() * HALF_TURN_ERROR;
    let (sin, cos) = x.sin_cos();
    Ok((sin - shift * cos, cos + shift * sin))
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
    let divide = |above: f64, below: f64| {
        if below == 0.0 {
            Err(error("#DIV/0!"))
        } else {
            Ok(above / below)
        }
    };
    Ok(match name {
        "ABS" => x.abs(),
        "ACOT" if x == 0.0 => FRAC_PI_2,
        "ACOT" if x < 0.0 => PI + (1.0 / x).atan(),
        "ACOT" => (1.0 / x).atan(),
        "ACOTH" if x.abs() > 1.0 => (0.5 * (2.0 / (x.abs() - 1.0)).ln_1p()).copysign(x),
        "CEILING.MATH" | "CEILING.PRECISE" | "ISO.CEILING" => rounding::next(x, 1.0, true),
        "COT" => {
            let (sin, cos) = circle(x)?;
            divide(cos, sin)?
        }
        "COTH" => divide(1.0, x.tanh())?,
        "CSC" => divide(1.0, circle(x)?.0)?,
        "CSCH" => divide(1.0, x.sinh())?,
        "FACTDOUBLE" if (-1.0..301.0).contains(&x) => {
            let mut n = x.trunc();
            let mut product = 1.0;
            while n > 1.0 {
                product *= n;
                n -= 2.0;
            }
            product
        }
        "FLOOR.MATH" | "FLOOR.PRECISE" => rounding::next(x, 1.0, false),
        "SEC" => divide(1.0, circle(x)?.1)?,
        "SECH" => 1.0 / x.cosh(),
        "SQRTPI" if x >= 0.0 => (x * PI).sqrt(),
        "ACOS" if x.abs() <= 1.0 => x.acos(),
        "ACOSH" if x >= 1.0 => (x + (x * x - 1.0).sqrt()).ln(),
        "ASIN" if x.abs() <= 1.0 => x.asin(),
        "ASINH" => (x.abs() + (x * x + 1.0).sqrt()).ln().copysign(x),
        "ATAN" => x.atan(),
        "ATANH" if x.abs() < 1.0 => x.abs().atanh().copysign(x),
        "COS" => circle(x)?.1,
        "COSH" => growth(x)?.cosh(),
        "DEGREES" => x.to_degrees(),
        "EVEN" => rounding::even(x),
        "EXP" => x.exp(),
        "FACT" if (0.0..171.0).contains(&x) => {
            (2..=x as u32).fold(1.0, |product, n| product * f64::from(n))
        }
        "INT" => rounding::whole(x),
        "LN" if x > 0.0 => x.ln(),
        "ODD" => rounding::odd(x),
        "RADIANS" => x.to_radians(),
        "SIGN" if x == 0.0 => 0.0,
        "SIGN" => x.signum(),
        "SIN" => circle(x)?.0,
        "SINH" => growth(x)?.sinh(),
        "SQRT" if x >= 0.0 => x.sqrt(),
        "TAN" => {
            let (sin, cos) = circle(x)?;
            sin / cos
        }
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
        "CEILING.MATH" | "CEILING.PRECISE" | "ISO.CEILING" => rounding::next(x, y, true),
        "COMBIN" => combinations(x, y)?,
        "COMBINA" => {
            let (n, k) = (x.trunc(), y.trunc());
            if n < 0.0 || k < 0.0 || n > MAX_ITEMS || n == 0.0 && k > 0.0 {
                return Err(invalid());
            }
            if k == 0.0 {
                1.0
            } else {
                combinations(n + k - 1.0, k)?
            }
        }
        "FLOOR" => rounding::floor(x, y)?,
        "FLOOR.MATH" | "FLOOR.PRECISE" => rounding::next(x, y, false),
        "LOG" => logarithm(x, y)?,
        "POWER" => scalar::power(x, y)?,
        "ROUNDDOWN" | "TRUNC" => rounding::places(x, y, false),
        "ROUNDUP" => rounding::places(x, y, true),
        _ => return Err(invalid()),
    })
}

fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    match name {
        "ARABIC" => return numerals::arabic(&args[0], culture),
        "BASE" => return numerals::base(args, culture),
        "DECIMAL" => return numerals::decimal(args, culture),
        "ROMAN" => return numerals::roman(args, culture),
        _ => {}
    }
    if let [x, step, mode] = args {
        let (x, step) = (numeric(x, culture)?, numeric(step, culture)?);
        let away = numeric(mode, culture)? != 0.0 && x < 0.0;
        return Ok(number(rounding::next(
            x,
            step,
            (name == "CEILING.MATH") != away,
        )));
    }
    let x = numeric(&args[0], culture)?;
    let result = match args.get(1) {
        Some(y) => two(name, x, numeric(y, culture)?),
        None if name == "LOG" => two(name, x, 10.0),
        None if name == "TRUNC" => two(name, x, 0.0),
        // Excel keeps the smallest powers, which other functions round to zero.
        None if name == "EXP" && x < 0.0 => return Ok(Value::Number(x.exp())),
        None => one(name, x),
    };
    Ok(number(result?))
}

/// A power series. A power without a real value counts as zero. Each power is checked before its factor.
fn series([x, first, step]: [f64; 3], factors: &[Value], culture: Culture) -> Scalar<f64> {
    let mut total = 0.0;
    for (i, factor) in factors.iter().enumerate() {
        let power = first + i as f64 * step;
        if x == 0.0 && power <= 0.0 {
            return Err(invalid());
        }
        let factor = plain(factor, culture)?;
        let term = x.powf(power);
        if !term.is_nan() {
            total += factor * term;
        }
    }
    Ok(total)
}

/// Text counts as a factor when it is typed or stands in a single cell, but not in a longer range.
fn factors(engine: &mut Engine<'_>, arg: Operand) -> Result<Scalar<Vec<Value>>> {
    Ok(match arg {
        Operand::Missing => Err(error("#N/A")),
        Operand::Scalar(value) => plain(&value, engine.culture).map(|n| vec![number(n)]),
        Operand::Array(grid) => Ok(grid.values),
        Operand::Areas(areas) => {
            let [area] = areas.as_slice() else {
                return Ok(Err(error("#VALUE!")));
            };
            let single = Shape::of(*area).single();
            let mut values = Vec::new();
            for cell in engine.populated(*area)? {
                engine.charge(size_of::<Value>())?;
                values.push(engine.value(cell)?);
            }
            values.retain(|value| *value != Value::Blank);
            if single && values.is_empty() {
                return Ok(Err(error("#VALUE!")));
            }
            if !single {
                for value in &mut values {
                    if matches!(value, Value::Text(_)) {
                        *value = error("#VALUE!");
                    }
                }
            }
            Ok(values)
        }
    })
}

fn power_series(engine: &mut Engine<'_>, mut args: Vec<Operand>) -> Result<Operand> {
    let last = args.pop().unwrap_or(Operand::Missing);
    let mut numbers = [0.0; 3];
    for (slot, arg) in numbers.iter_mut().zip(args) {
        let value = match arg {
            Operand::Missing => error("#N/A"),
            arg => engine.scalar(arg)?,
        };
        match plain(&value, engine.culture) {
            Ok(n) => *slot = n,
            Err(found) => return Ok(Operand::Scalar(found)),
        }
    }
    let culture = engine.culture;
    let result = factors(engine, last)?;
    let result = result.and_then(|factors| series(numbers, &factors, culture));
    Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
}

/// The number of ways to split a whole into groups of the given sizes.
fn multinomial(sizes: &[f64]) -> Scalar<f64> {
    let (mut total, mut result) = (0.0_f64, 1.0);
    for size in sizes {
        if *size < 0.0 {
            return Err(invalid());
        }
        let size = size.trunc();
        // Excel divides factorials, and 170! is the largest it can hold.
        if total + size > MAX_FACTORIAL {
            return Err(invalid());
        }
        let (small, large) = (size.min(total), size.max(total));
        for i in 1..=small as u32 {
            result *= (large + f64::from(i)) / f64::from(i);
            if result.is_infinite() {
                return Err(invalid());
            }
        }
        total += size;
    }
    Ok(result)
}

fn apply_plain(name: &str, args: &[Value], culture: Culture, chance: f64) -> Scalar<Value> {
    if let [x] = args {
        return Ok(number(one(name, plain(x, culture)?)?));
    }
    let second = plain(&args[1], culture);
    if name == "RANDBETWEEN"
        && let Err(found) = second
    {
        return Err(found);
    }
    let x = plain(&args[0], culture)?;
    let y = second?;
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
    if !values.iter().all(|n| (0.0..MAX_WHOLE).contains(n)) {
        return Err(invalid());
    }
    if name == "LCM" && values.iter().any(|&n| n < 1.0) {
        return Ok(0.0);
    }
    let mut result = u64::from(name == "LCM");
    for &n in values {
        let n = n as u64;
        result = if name == "GCD" {
            divisor(result, n)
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
        "SERIESSUM" => power_series(engine, args),
        "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2" => engine.pair_measure(name, args),
        "PERCENTOF" => engine.share(args),
        "MULTINOMIAL" => {
            let sizes = engine.plain_numbers(args)?;
            let result = sizes.and_then(|sizes| multinomial(&sizes));
            Ok(Operand::Scalar(result.map_or_else(|e| e, number)))
        }
        "GCD" | "LCM" => Ok(Operand::Scalar(match engine.plain_numbers(args)? {
            Ok(values) => whole(name, &values).map_or_else(|e| e, number),
            Err(error) => error,
        })),
        "FACTDOUBLE" | "MROUND" | "QUOTIENT" | "RANDBETWEEN" | "SQRTPI" => {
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
        _ if super::signature::find(name).is_some() => {
            let mut args = args;
            if name.contains("CEILING.") || name.contains(".CEILING") || name.starts_with("FLOOR.")
            {
                for arg in args.iter_mut().skip(1).take(1) {
                    if matches!(arg, Operand::Missing) {
                        *arg = Operand::Scalar(number(1.0));
                    }
                }
            }
            engine.map_scalars(args, |values| {
                apply(name, values, culture).unwrap_or_else(|e| e)
            })
        }
        _ => Err(EvalError::Unsupported(name.into())),
    }
}
