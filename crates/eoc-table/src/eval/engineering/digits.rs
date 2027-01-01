//! Number systems of ten digits, and operations on the bits of whole numbers.
use super::{Scalar, Value, error, invalid, number, numeric, plain};
use crate::eval::scalar::text;
use crate::format::Culture;

const WIDTH: u32 = 10;
/// Whole numbers of the bit functions have 48 bits.
const BITS: f64 = 281_474_976_710_656.0;
const MOST_SHIFT: f64 = 53.0;

fn base(name: &str) -> Option<u32> {
    match name {
        "BIN" => Some(2),
        "OCT" => Some(8),
        "HEX" => Some(16),
        _ => None,
    }
}

/// Ten digits hold a negative number as the complement to this.
fn span(base: u32) -> i64 {
    i64::from(base).pow(WIDTH)
}

fn read(value: &Value, base: u32, culture: Culture) -> Scalar<i64> {
    if matches!(value, Value::Boolean(_)) {
        return Err(error("#VALUE!"));
    }
    let digits = text(value, culture)?;
    if digits.is_empty() {
        return Ok(0);
    }
    if digits.len() > WIDTH as usize || !digits.chars().all(|c| c.is_digit(base)) {
        return Err(invalid());
    }
    let raw = i64::from_str_radix(&digits, base).map_err(|_| invalid())?;
    Ok(if raw >= span(base) / 2 {
        raw - span(base)
    } else {
        raw
    })
}

fn write(mut value: i64, base: u32, places: Option<usize>) -> Scalar<Value> {
    let limit = span(base);
    if !(-limit / 2..limit / 2).contains(&value) {
        return Err(invalid());
    }
    let negative = value < 0;
    if negative {
        value += limit;
    }
    let mut digits = Vec::new();
    while value > 0 || digits.is_empty() {
        let digit = (value % i64::from(base)) as u32;
        digits.extend(char::from_digit(digit, base).map(|c| c.to_ascii_uppercase()));
        value /= i64::from(base);
    }
    if let Some(places) = places.filter(|_| !negative) {
        if digits.len() > places {
            return Err(invalid());
        }
        digits.resize(places, '0');
    }
    Ok(Value::Text(digits.into_iter().rev().collect()))
}

/// DEC2BIN, HEX2OCT and the like. The number of places is checked before the number.
pub(super) fn convert(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let (from, to) = name.split_once('2').ok_or_else(|| error("#VALUE!"))?;
    let places = match args.get(1) {
        Some(value) => match plain(value, culture)?.trunc() {
            places if (1.0..=f64::from(WIDTH)).contains(&places) => Some(places as usize),
            _ => return Err(invalid()),
        },
        None => None,
    };
    let value = match base(from) {
        Some(base) => read(&args[0], base, culture)?,
        None => plain(&args[0], culture)?.trunc() as i64,
    };
    match base(to) {
        Some(base) => write(value, base, places),
        None => Ok(number(value as f64)),
    }
}

/// BITAND, BITOR, BITXOR, BITLSHIFT and BITRSHIFT.
pub(super) fn bits(name: &str, args: &[Value], culture: Culture) -> Scalar<f64> {
    let (first, second) = (numeric(&args[0], culture)?, numeric(&args[1], culture)?);
    let whole = |value: f64| {
        if (0.0..BITS).contains(&value) && value == value.trunc() {
            Ok(value as u64)
        } else {
            Err(invalid())
        }
    };
    let value = whole(first)?;
    let shift = match name {
        "BITLSHIFT" => second.trunc(),
        "BITRSHIFT" => -second.trunc(),
        _ => {
            let other = whole(second)?;
            return Ok(match name {
                "BITAND" => value & other,
                "BITOR" => value | other,
                _ => value ^ other,
            } as f64);
        }
    };
    if value == 0 {
        return Ok(0.0);
    }
    if shift.abs() > MOST_SHIFT {
        return Err(invalid());
    }
    // Excel loses every bit in a shift by 53.
    if shift.abs() == MOST_SHIFT {
        return Ok(0.0);
    }
    let moved = (first * 2_f64.powi(shift as i32)).floor();
    if moved >= BITS {
        return Err(invalid());
    }
    Ok(moved)
}
