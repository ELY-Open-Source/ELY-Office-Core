use std::cmp::Ordering;

use super::{Binary, Unary, Value};
use crate::format::{FormatError, Locale, general, parse_number};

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

pub(super) fn parse(source: &str) -> Scalar<f64> {
    parse_in(source, Locale::EnUs)
}

pub(super) fn parse_in(source: &str, locale: Locale) -> Scalar<f64> {
    parse_number(source.trim(), locale).map_err(|kind| match kind {
        FormatError::Overflow => error("#NUM!"),
        _ => error("#VALUE!"),
    })
}

pub(super) fn numeric(value: &Value, locale: Locale) -> Scalar<f64> {
    match value {
        Value::Number(n) => Ok(*n),
        Value::Blank => Ok(0.0),
        Value::Boolean(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Text(s) => parse_in(s, locale),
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

pub(super) fn text(value: &Value, locale: Locale) -> Scalar<String> {
    match value {
        Value::Boolean(true) => Ok("TRUE".into()),
        Value::Boolean(false) => Ok("FALSE".into()),
        Value::Number(n) => general(*n, locale).map_err(|_| error("#NUM!")),
        Value::Text(s) => Ok(s.clone()),
        Value::Blank => Ok(String::new()),
        Value::Error(_) => Err(value.clone()),
    }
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
    match (general(left, Locale::EnUs), general(right, Locale::EnUs)) {
        (Ok(a), Ok(b)) if a == b => Ordering::Equal,
        _ => order,
    }
}

fn cmp(left: &Value, right: &Value) -> Ordering {
    use Value::{Blank, Boolean, Number, Text};
    match (left, right) {
        (Number(a), Number(b)) => compare_numbers(*a, *b),
        (Boolean(a), Boolean(b)) => a.cmp(b),
        (Text(a), Text(b)) => a.to_uppercase().cmp(&b.to_uppercase()),
        (Blank, Number(b)) => compare_numbers(0., *b),
        (Blank, Boolean(b)) => false.cmp(b),
        (Blank, Text(b)) => "".cmp(b),
        (Blank, Blank) => Ordering::Equal,
        (_, Blank) => cmp(right, left).reverse(),
        (Number(_), _) | (Text(_), Boolean(_)) => Ordering::Less,
        _ => Ordering::Greater,
    }
}

pub(super) fn unary(operator: Unary, value: &Value, locale: Locale) -> Value {
    match numeric(value, locale) {
        Ok(n) => number(match operator {
            Unary::Minus => -n,
            Unary::Percent => n / 100.0,
            Unary::Plus => n,
            _ => return error("#VALUE!"),
        }),
        Err(e) => e,
    }
}

pub(super) fn binary(op: Binary, a: &Value, b: &Value, terminal: bool, locale: Locale) -> Value {
    if matches!(a, Value::Error(_)) {
        return a.clone();
    }
    if matches!(b, Value::Error(_)) {
        return b.clone();
    }
    match op {
        Binary::Equal => Value::Boolean(cmp(a, b).is_eq()),
        Binary::NotEqual => Value::Boolean(cmp(a, b).is_ne()),
        Binary::Less => Value::Boolean(cmp(a, b).is_lt()),
        Binary::LessEqual => Value::Boolean(cmp(a, b).is_le()),
        Binary::Greater => Value::Boolean(cmp(a, b).is_gt()),
        Binary::GreaterEqual => Value::Boolean(cmp(a, b).is_ge()),
        Binary::Concat => concatenate(a, b, locale).unwrap_or_else(|e| e),
        _ => arithmetic(op, a, b, terminal, locale).unwrap_or_else(|e| e),
    }
}

fn concatenate(a: &Value, b: &Value, locale: Locale) -> Scalar<Value> {
    let mut result = text(a, locale)?;
    result.push_str(&text(b, locale)?);
    if result.encode_utf16().take(32_768).count() > 32_767 {
        return Err(error("#VALUE!"));
    }
    Ok(Value::Text(result))
}

fn arithmetic(op: Binary, a: &Value, b: &Value, terminal: bool, locale: Locale) -> Scalar<Value> {
    let x = numeric(a, locale)?;
    let y = numeric(b, locale)?;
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
        Binary::Power if x == 0.0 && y == 0.0 => return Err(error("#NUM!")),
        Binary::Power if x == 0.0 && y < 0.0 => return Err(error("#DIV/0!")),
        Binary::Power => x.powf(y),
        _ => return Err(error("#VALUE!")),
    }))
}
