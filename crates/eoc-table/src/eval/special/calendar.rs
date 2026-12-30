use super::{Scalar, Value, error, number, numeric};
use crate::format::{DateSystem, Locale};

fn year_month(year: i32, month: i64) -> Scalar<(i32, u8)> {
    let offset = month - 1;
    let year = i64::from(year) + offset.div_euclid(12);
    let year = i32::try_from(year).map_err(|_| error("#NUM!"))?;
    Ok((year, (offset.rem_euclid(12) + 1) as u8))
}

pub(in crate::eval) fn parse_date(source: &str, system: DateSystem, locale: Locale) -> Option<i64> {
    let s = source.trim();
    let order = locale.short_date();
    let sep = if s.contains('/') {
        '/'
    } else if order.contains('.') && s.contains('.') {
        '.'
    } else {
        '-'
    };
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
        (1..=2, 4) if order.starts_with('d') => (c, b, a),
        (1..=2, 4) if order.starts_with('m') => (c, a, b),
        _ => return None,
    };
    let (month, day) = (m.parse().ok()?, d.parse().ok()?);
    if day == 0 {
        return None;
    }
    system
        .serial(y.parse().ok()?, month, day)
        .ok()
        .filter(|&v| v >= 0 || matches!(system, DateSystem::Odf { .. }))
}

// OpenFormula 4.3.3 permits pre-epoch dates. Excel uses its selected calendar from serial zero.
#[derive(Clone, Copy)]
pub(super) struct Calendar {
    system: DateSystem,
    start: i64,
    end: i64,
}

impl Calendar {
    pub(super) fn new(system: DateSystem) -> Option<Self> {
        let start = match system {
            DateSystem::Odf { .. } => system.serial(1, 1, 1).ok()?,
            _ => 0,
        };
        let end = system.serial(9999, 12, 31).ok()? + 1;
        Some(Self { system, start, end })
    }

    fn first(self, year: i32, month: u8) -> Scalar<i64> {
        if (year, month) == (10_000, 1) {
            return Ok(self.end);
        }
        self.system
            .serial(year, month, 1)
            .map_err(|_| error("#NUM!"))
    }

    fn date(self, year: i32, month: i32, day: i32) -> Scalar<i64> {
        let year = match year {
            0..=1899 if !matches!(self.system, DateSystem::Odf { .. }) => year + 1900,
            1..=9999 => year,
            _ => return Err(error("#NUM!")),
        };
        let (year, month) = year_month(year, i64::from(month))?;
        self.bounded(self.first(year, month)? + i64::from(day) - 1)
    }

    fn bounded(self, day: i64) -> Scalar<i64> {
        if !(self.start..self.end).contains(&day) {
            return Err(error("#NUM!"));
        }
        Ok(day)
    }

    pub(super) fn day(self, value: f64) -> Option<i64> {
        (self.start as f64..self.end as f64)
            .contains(&value)
            .then_some(value as i64)
    }

    fn serial(self, arg: &Value, locale: Locale) -> Scalar<i64> {
        if let Value::Text(s) = arg
            && let Some(day) = parse_date(s, self.system, locale)
        {
            return Ok(day);
        }
        self.day(numeric(arg, locale)?)
            .ok_or_else(|| error("#NUM!"))
    }

    fn components(self, serial: i64) -> Scalar<(i32, u8, u8)> {
        self.system.date(serial).map_err(|_| error("#NUM!"))
    }

    fn edate(self, start: i64, months: i32) -> Scalar<i64> {
        let (year, month, day) = self.components(start)?;
        let (y, m) = year_month(year, i64::from(month) + i64::from(months))?;
        let (next_y, next_m) = year_month(y, i64::from(m) + 1)?;
        let end = self.first(next_y, next_m)? - 1;
        self.bounded((self.first(y, m)? + i64::from(day) - 1).min(end))
    }

    fn difference(self, start: i64, end: i64, unit: &Value) -> Scalar<i64> {
        if start > end {
            return Err(error("#NUM!"));
        }
        let Value::Text(unit) = unit else {
            return Err(error("#NUM!"));
        };
        let (sy, sm, sd) = self.components(start)?;
        let (ey, em, ed) = self.components(end)?;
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
                let (_, _, previous) = self.components(self.first(ey, em)? - 1)?;
                Ok(days + i64::from(previous))
            }
            "MD" => Ok(days),
            "YD" => {
                let year = ey - i32::from((em, ed) < (sm, sd));
                Ok(end - self.first(year, sm)? - i64::from(sd) + 1)
            }
            _ => Err(error("#NUM!")),
        }
    }

    pub(super) fn calculate(self, name: &str, args: &[Value], locale: Locale) -> Scalar<Value> {
        if let Some(err) = args.iter().find(|v| matches!(v, Value::Error(_))) {
            return Err(err.clone());
        }
        let integer = |v: &Value| numeric(v, locale).map(|n| n as i32);
        let result = match name {
            "DATE" => self.date(integer(&args[0])?, integer(&args[1])?, integer(&args[2])?)?,
            "EDATE" => self.edate(self.serial(&args[0], locale)?, integer(&args[1])?)?,
            "DATEDIF" => self.difference(
                self.serial(&args[0], locale)?,
                self.serial(&args[1], locale)?,
                &args[2],
            )?,
            _ => return Err(error("#VALUE!")),
        };
        Ok(number(result as f64))
    }
}
