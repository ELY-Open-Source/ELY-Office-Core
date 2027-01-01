//! Roman numerals and number bases.
use super::{Culture, MAX_WHOLE, Scalar, Value, error, invalid, number, numeric};
use crate::eval::scalar::text;

const SYMBOLS: [(u32, char); 7] = [
    (1000, 'M'),
    (500, 'D'),
    (100, 'C'),
    (50, 'L'),
    (10, 'X'),
    (5, 'V'),
    (1, 'I'),
];

/// A higher form lets a symbol be taken from symbols further above it.
pub(super) fn roman(args: &[Value], culture: Culture) -> Scalar<Value> {
    let n = numeric(&args[0], culture)?.trunc();
    let form = match args.get(1) {
        None | Some(Value::Boolean(true)) => 0.0,
        Some(Value::Boolean(false)) => 4.0,
        Some(form) => numeric(form, culture)?.trunc(),
    };
    if !(0.0..4000.0).contains(&n) || !(0.0..=4.0).contains(&form) {
        return Err(error("#VALUE!"));
    }
    let form = form as usize;
    let mut parts: Vec<(u32, String)> = SYMBOLS.map(|(n, c)| (n, c.to_string())).into();
    for (i, &(large, high)) in SYMBOLS.iter().enumerate() {
        let reach = form + if i % 2 == 1 { 1 } else { 2 };
        for (j, &(small, low)) in SYMBOLS.iter().enumerate().skip(i + 1) {
            if j - i <= reach && (j % 2 == 0 || form > 0) {
                parts.push((large - small, format!("{low}{high}")));
            }
        }
    }
    // The stable sort keeps the shorter form of an equal value first.
    parts.sort_by_key(|part| std::cmp::Reverse(part.0));
    let mut left = n as u32;
    let mut result = String::new();
    for (value, symbols) in parts {
        while left >= value {
            result.push_str(&symbols);
            left -= value;
        }
    }
    Ok(Value::Text(result))
}

pub(super) fn arabic(value: &Value, culture: Culture) -> Scalar<Value> {
    let source = text(value, culture)?;
    let source = source.trim_matches(' ').to_ascii_uppercase();
    if source.encode_utf16().count() > 255 {
        return Err(error("#VALUE!"));
    }
    let digits = source.strip_prefix('-');
    if digits == Some("") {
        return Err(invalid());
    }
    let (mut top, mut total) = (0, 0_i64);
    for c in digits.unwrap_or(&source).chars().rev() {
        let found = SYMBOLS.iter().find(|(_, symbol)| *symbol == c);
        let value = i64::from(found.ok_or_else(|| error("#VALUE!"))?.0);
        top = top.max(value);
        total += if value < top { -value } else { value };
    }
    Ok(number(if digits.is_some() { -total } else { total } as f64))
}

pub(super) fn base(args: &[Value], culture: Culture) -> Scalar<Value> {
    let n = numeric(&args[0], culture)?.trunc();
    let radix = numeric(&args[1], culture)?.trunc();
    let width = args
        .get(2)
        .map_or(Ok(1.0), |v| numeric(v, culture))?
        .trunc();
    if !(0.0..MAX_WHOLE).contains(&n)
        || !(2.0..=36.0).contains(&radix)
        || !(0.0..=255.0).contains(&width)
    {
        return Err(invalid());
    }
    let (mut n, radix) = (n as u64, radix as u64);
    let mut digits = Vec::new();
    while n > 0 {
        digits.extend(char::from_digit((n % radix) as u32, radix as u32));
        n /= radix;
    }
    while digits.len() < width as usize {
        digits.push('0');
    }
    let result: String = digits.iter().rev().map(char::to_ascii_uppercase).collect();
    Ok(Value::Text(result))
}

pub(super) fn decimal(args: &[Value], culture: Culture) -> Scalar<Value> {
    let source = text(&args[0], culture)?;
    let radix = numeric(&args[1], culture)?.trunc();
    if !(2.0..=36.0).contains(&radix) {
        return Err(invalid());
    }
    if source.encode_utf16().count() > 255 {
        return Err(error("#VALUE!"));
    }
    let radix = radix as u32;
    let source = source.trim_start_matches(' ').to_ascii_uppercase();
    let mut digits = source.as_str();
    if radix == 16 {
        digits = digits
            .strip_prefix("0X")
            .or_else(|| digits.strip_prefix('X'))
            .unwrap_or(digits);
        if let Some(rest) = digits.strip_suffix('H') {
            if rest.is_empty() {
                return Err(invalid());
            }
            digits = rest;
        }
    } else if radix == 2 {
        digits = digits.strip_suffix('B').unwrap_or(digits);
    }
    let mut total = 0.0;
    for c in digits.chars() {
        let digit = c.to_digit(radix).ok_or_else(invalid)?;
        total = total * f64::from(radix) + f64::from(digit);
    }
    Ok(number(total))
}
