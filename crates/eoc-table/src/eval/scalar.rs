use std::cmp::Ordering;

use super::{Binary, Unary, Value};
use crate::format::{Culture, FormatError, Locale, number_text, parse_number, text_number};
use eoc_model::{collation, halves};

pub(super) type Scalar<T> = std::result::Result<T, Value>;

pub(super) fn error(code: &str) -> Value {
    Value::Error(code.to_owned())
}

pub(super) fn number(n: f64) -> Value {
    if !n.is_finite() {
        error("#NUM!")
    } else if n == 0.0 || n.is_subnormal() {
        Value::Number(0.0)
    } else {
        Value::Number(n)
    }
}

/// A literal of the formula, always in the invariant notation.
pub(super) fn parse(source: &str) -> Scalar<f64> {
    parse_number(source, Locale::EnUs).map_err(|kind| match kind {
        FormatError::Overflow => error("#NUM!"),
        _ => error("#VALUE!"),
    })
}

pub(super) fn parse_in(source: &str, culture: Culture) -> Scalar<f64> {
    text_number(source, culture).ok_or_else(|| error("#VALUE!"))
}

pub(super) fn numeric(value: &Value, culture: Culture) -> Scalar<f64> {
    match value {
        Value::Number(n) => Ok(*n),
        Value::Blank => Ok(0.0),
        Value::Boolean(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Text(s) => parse_in(s, culture),
        Value::Error(_) => Err(value.clone()),
    }
}

pub(super) fn logical(value: &Value) -> Scalar<bool> {
    match value {
        Value::Boolean(b) => Ok(*b),
        Value::Number(n) => Ok(*n != 0.0),
        Value::Blank => Ok(false),
        Value::Text(s) if s.eq_ignore_ascii_case("TRUE") => Ok(true),
        Value::Text(s) if s.eq_ignore_ascii_case("FALSE") => Ok(false),
        Value::Text(_) => Err(error("#VALUE!")),
        Value::Error(_) => Err(value.clone()),
    }
}

pub(super) fn text(value: &Value, culture: Culture) -> Scalar<String> {
    match value {
        Value::Boolean(true) => Ok("TRUE".into()),
        Value::Boolean(false) => Ok("FALSE".into()),
        Value::Number(n) => number_text(*n, culture.locale).map_err(|_| error("#NUM!")),
        Value::Text(s) => Ok(s.clone()),
        Value::Blank => Ok(String::new()),
        Value::Error(_) => Err(value.clone()),
    }
}

/// The order in which Excel sorts and compares error values.
pub(super) fn error_rank(code: &str) -> Option<usize> {
    [
        "#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A",
    ]
    .iter()
    .position(|known| known.eq_ignore_ascii_case(code))
}

pub(super) fn compare_numbers(left: f64, right: f64) -> Ordering {
    if left == right {
        return Ordering::Equal;
    }
    let order = left.total_cmp(&right);
    // One 15-digit rounding interval spans fewer than 128 adjacent normal f64 values.
    if left == 0.0
        || right == 0.0
        || left.is_sign_negative() != right.is_sign_negative()
        || left.to_bits().abs_diff(right.to_bits()) > 128
    {
        return order;
    }
    match (
        number_text(left, Locale::EnUs),
        number_text(right, Locale::EnUs),
    ) {
        (Ok(a), Ok(b)) if a == b => Ordering::Equal,
        _ => order,
    }
}

fn cmp(left: &Value, right: &Value) -> Ordering {
    use Value::{Blank, Boolean, Number, Text};
    match (left, right) {
        (Number(a), Number(b)) => compare_numbers(*a, *b),
        (Boolean(a), Boolean(b)) => a.cmp(b),
        (Text(a), Text(b)) => collation::compare(a, b),
        (Blank, Number(b)) => compare_numbers(0., *b),
        (Blank, Boolean(b)) => false.cmp(b),
        (Blank, Text(b)) => "".cmp(b),
        (Blank, Blank) => Ordering::Equal,
        (_, Blank) => cmp(right, left).reverse(),
        (Number(_), _) | (Text(_), Boolean(_)) => Ordering::Less,
        _ => Ordering::Greater,
    }
}

pub(super) fn unary(operator: Unary, value: &Value, culture: Culture) -> Value {
    if operator == Unary::Plus {
        return value.clone();
    }
    match numeric(value, culture) {
        Ok(n) => number(match operator {
            Unary::Minus => -n,
            Unary::Percent => n / 100.0,
            _ => return error("#VALUE!"),
        }),
        Err(e) => e,
    }
}

pub(super) fn binary(op: Binary, a: &Value, b: &Value, terminal: bool, culture: Culture) -> Value {
    if matches!(a, Value::Error(_)) {
        return a.clone();
    }
    // Arithmetic converts the left operand before it looks at the right one.
    let converts = matches!(
        op,
        Binary::Add | Binary::Subtract | Binary::Multiply | Binary::Divide | Binary::Power
    );
    if !converts && matches!(b, Value::Error(_)) {
        return b.clone();
    }
    match op {
        Binary::Equal => Value::Boolean(cmp(a, b).is_eq()),
        Binary::NotEqual => Value::Boolean(cmp(a, b).is_ne()),
        Binary::Less => Value::Boolean(cmp(a, b).is_lt()),
        Binary::LessEqual => Value::Boolean(cmp(a, b).is_le()),
        Binary::Greater => Value::Boolean(cmp(a, b).is_gt()),
        Binary::GreaterEqual => Value::Boolean(cmp(a, b).is_ge()),
        Binary::Concat => concatenate(a, b, culture).unwrap_or_else(|e| e),
        _ => arithmetic(op, a, b, terminal, culture).unwrap_or_else(|e| e),
    }
}

fn concatenate(a: &Value, b: &Value, culture: Culture) -> Scalar<Value> {
    let mut result = text(a, culture)?;
    result.push_str(&text(b, culture)?);
    if halves::count(&result, false) > 32_767 {
        return Err(error("#VALUE!"));
    }
    Ok(Value::Text(halves::join(result)))
}

pub(super) fn power(x: f64, y: f64) -> Scalar<f64> {
    if x == 0.0 && y == 0.0 {
        return Err(error("#NUM!"));
    }
    if x < 0.0 && y.fract() != 0.0 {
        // Excel takes the real root when the exponent is the reciprocal of an odd number.
        let root = (1.0 / y).round();
        if (1.0 / y - root).abs() > 1e-10 || root % 2.0 == 0.0 {
            return Err(error("#NUM!"));
        }
        return Ok(-(-x).powf(y));
    }
    if x < 0.0 && y.abs() >= f64::from(u32::MAX) {
        return Err(error("#NUM!"));
    }
    let result = x.powf(y);
    if result.is_infinite() && x.abs() < 1.0 {
        return Err(error("#DIV/0!"));
    }
    Ok(result)
}

fn arithmetic(op: Binary, a: &Value, b: &Value, terminal: bool, culture: Culture) -> Scalar<Value> {
    let x = numeric(a, culture)?;
    let y = numeric(b, culture)?;
    Ok(number(match op {
        Binary::Add | Binary::Subtract => {
            let result = if op == Binary::Add { x + y } else { x - y };
            // Excel applies the 50-bit cancellation test only at a formula root.
            if terminal && (result.abs().to_bits() >> 52) + 50 <= (x.abs().to_bits() >> 52) {
                0.0
            } else {
                result
            }
        }
        Binary::Multiply => x * y,
        Binary::Divide if y == 0.0 => return Err(error("#DIV/0!")),
        Binary::Divide => x / y,
        Binary::Power => power(x, y)?,
        _ => return Err(error("#VALUE!")),
    }))
}
