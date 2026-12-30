use super::{Scalar, Value, error, number, numeric};
use crate::format::DateSystem;

const SYSTEM: DateSystem = DateSystem::Excel1900;
const LAST: i64 = 2_958_465;

fn year_month(year: i32, month: i64) -> Scalar<(i32, u8)> {
    let offset = month - 1;
    let year = i64::from(year) + offset.div_euclid(12);
    let year = i32::try_from(year).map_err(|_| error("#NUM!"))?;
    Ok((year, (offset.rem_euclid(12) + 1) as u8))
}

fn first(year: i32, month: u8) -> Scalar<i64> {
    if (year, month) == (10000, 1) {
        return Ok(LAST + 1);
    }
    SYSTEM.serial(year, month, 1).map_err(|_| error("#NUM!"))
}

fn date(year: i32, month: i32, day: i32) -> Scalar<i64> {
    let year = match year {
        0..=1899 => year + 1900,
        1900..=9999 => year,
        _ => return Err(error("#NUM!")),
    };
    let (year, month) = year_month(year, i64::from(month))?;
    bounded(first(year, month)? + i64::from(day) - 1)
}

fn bounded(day: i64) -> Scalar<i64> {
    if !(0..=LAST).contains(&day) {
        return Err(error("#NUM!"));
    }
    Ok(day)
}

pub(in crate::eval) fn parse_date(source: &str) -> Option<i64> {
    let s = source.trim();
    let sep = if s.contains('/') { '/' } else { '-' };
    let mut parts = s.split(sep);
    let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || ![a, b, c]
            .iter()
            .all(|x| x.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let (y, m, d) = match (a.len(), c.len()) {
        (4, 1..=2) => (a, b, c),
        (1..=2, 4) => (c, a, b),
        _ => return None,
    };
    let (month, day) = (m.parse().ok()?, d.parse().ok()?);
    if day == 0 {
        return None;
    }
    SYSTEM
        .serial(y.parse().ok()?, month, day)
        .ok()
        .filter(|v| (0..=LAST).contains(v))
}

fn serial(arg: &Value) -> Scalar<i64> {
    if let Value::Text(s) = arg
        && let Some(day) = parse_date(s)
    {
        return Ok(day);
    }
    let value = numeric(arg)?;
    if value < 0.0 {
        return Err(error("#NUM!"));
    }
    bounded(value as i64)
}

pub(super) fn payment_date(value: f64) -> Scalar<i64> {
    if !(0.0..(LAST + 1) as f64).contains(&value) {
        return Err(error("#VALUE!"));
    }
    Ok(value as i64)
}

fn components(serial: i64) -> Scalar<(i32, u8, u8)> {
    SYSTEM.date(serial).map_err(|_| error("#NUM!"))
}

fn edate(start: i64, months: i32) -> Scalar<i64> {
    let (year, month, day) = components(start)?;
    let (y, m) = year_month(year, i64::from(month) + i64::from(months))?;
    let (next_y, next_m) = year_month(y, i64::from(m) + 1)?;
    let end = first(next_y, next_m)? - 1;
    bounded((first(y, m)? + i64::from(day) - 1).min(end))
}

fn difference(start: i64, end: i64, unit: &Value) -> Scalar<i64> {
    if start > end {
        return Err(error("#NUM!"));
    }
    let Value::Text(unit) = unit else {
        return Err(error("#NUM!"));
    };
    let (sy, sm, sd) = components(start)?;
    let (ey, em, ed) = components(end)?;
    let months = i64::from(ey - sy) * 12 + i64::from(em) - i64::from(sm) - i64::from(ed < sd);
    let days = i64::from(ed) - i64::from(sd);
    if unit.len() > 2 {
        return Err(error("#NUM!"));
    }
    match unit.to_ascii_uppercase().as_str() {
        "D" => Ok(end - start),
        "Y" => Ok(months / 12),
        "M" => Ok(months),
        "YM" => Ok(months % 12),
        "MD" if days < 0 => {
            // DATEDIF borrows the actual preceding month, even if its length is less than sd.
            let (_, _, previous) = components(first(ey, em)? - 1)?;
            Ok(days + i64::from(previous))
        }
        "MD" => Ok(days),
        "YD" => {
            let year = ey - i32::from((em, ed) < (sm, sd));
            Ok(end - first(year, sm)? - i64::from(sd) + 1)
        }
        _ => Err(error("#NUM!")),
    }
}

pub(super) fn calculate(name: &str, args: &[Value]) -> Scalar<Value> {
    let integer = |v: &Value| numeric(v).map(|n| n as i32);
    let result = match name {
        "DATE" => date(integer(&args[0])?, integer(&args[1])?, integer(&args[2])?)?,
        "EDATE" => edate(serial(&args[0])?, integer(&args[1])?)?,
        "DATEDIF" => difference(serial(&args[0])?, serial(&args[1])?, &args[2])?,
        _ => return Err(error("#VALUE!")),
    };
    Ok(number(result as f64))
}
