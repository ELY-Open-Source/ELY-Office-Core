use super::{Scalar, Value, error, number, numeric};
use crate::format::{Culture, DateSystem};

fn year_month(year: i32, month: i64) -> Scalar<(i32, u8)> {
    let offset = month - 1;
    let year = i64::from(year) + offset.div_euclid(12);
    let year = i32::try_from(year).map_err(|_| error("#NUM!"))?;
    Ok((year, (offset.rem_euclid(12) + 1) as u8))
}

/// EDATE reckons in the 1900 system, so a 1904 workbook may see days before its epoch.
pub(super) fn shifted(start: f64, months: i32, system: DateSystem) -> Scalar<Value> {
    let excel = !matches!(system, DateSystem::Odf { .. });
    let offset = if system == DateSystem::Excel1904 {
        EPOCH_1904
    } else {
        0
    };
    let calendar = Calendar::new(if excel { DateSystem::Excel1900 } else { system })
        .ok_or_else(|| error("#NUM!"))?;
    let day = calendar
        .day(start + offset as f64)
        .ok_or_else(|| error("#NUM!"))?;
    let moved = calendar.edate(day, months)?;
    // Day zero is no date to move to.
    if excel && months != 0 && moved < 1 {
        return Err(error("#NUM!"));
    }
    Ok(number((moved - offset) as f64))
}

const EPOCH_1904: i64 = 1462;

pub(super) fn typed(value: f64, system: DateSystem) -> f64 {
    match system {
        DateSystem::Excel1904 => value - EPOCH_1904 as f64,
        _ => value,
    }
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
        let excel = !matches!(self.system, DateSystem::Odf { .. });
        let year = match year {
            0..=1899 if excel => year + 1900,
            10_000.. => return Err(error("#NUM!")),
            _ => year,
        };
        // Excel keeps the month and the day in 16 bits. A day beyond them is the largest one.
        if excel && !(-32_767..=32_766).contains(&month) {
            return Err(error("#NUM!"));
        }
        let day = if excel && !(-32_768..=32_767).contains(&day) {
            32_767
        } else {
            day
        };
        let (mut year, month) = year_month(year, i64::from(month))?;
        // A year that only becomes positive through its months still counts from 1900.
        if excel && (0..1000).contains(&year) {
            year += 1900;
        }
        if year > 9999 {
            return Err(error("#NUM!"));
        }
        let first = self.first(year, month)?;
        if first < self.start - 1 {
            return Err(error("#NUM!"));
        }
        self.bounded(first + i64::from(day) - 1)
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

    fn components(self, serial: i64) -> Scalar<(i32, u8, u8)> {
        self.system.date(serial).map_err(|_| error("#NUM!"))
    }

    fn edate(self, start: i64, months: i32) -> Scalar<i64> {
        let (year, month, day) = self.components(start)?;
        let (y, m) = year_month(year, i64::from(month) + i64::from(months))?;
        let (next_y, next_m) = year_month(y, i64::from(m) + 1)?;
        let mut end = self.first(next_y, next_m)? - 1;
        // Month arithmetic does not know the leap day that Excel gives to 1900.
        if self.system == DateSystem::Excel1900 && (y, m) == (1900, 2) {
            end = 59;
        }
        self.bounded((self.first(y, m)? + i64::from(day) - 1).min(end))
    }

    fn difference(self, start: f64, end: f64, unit: &Value) -> Scalar<i64> {
        if let Value::Error(_) = unit {
            return Err(unit.clone());
        }
        let (Some(start), Some(end), Value::Text(unit)) = (self.day(start), self.day(end), unit)
        else {
            return Err(error("#NUM!"));
        };
        if start > end {
            return Err(error("#NUM!"));
        }
        let (sy, sm, sd) = self.components(start)?;
        let (ey, em, ed) = self.components(end)?;
        let months = i64::from(ey - sy) * 12 + i64::from(em) - i64::from(sm) - i64::from(ed < sd);
        let mut days = i64::from(ed) - i64::from(sd);
        if days < 0 {
            // The borrowed month is the one before the end, even if it is shorter than sd.
            let (_, _, previous) = self.components(self.first(ey, em)? - 1)?;
            days += i64::from(previous);
        }
        if unit.len() > 2 {
            return Err(error("#NUM!"));
        }
        match unit.to_ascii_uppercase().as_str() {
            "D" => Ok(end - start),
            "Y" => Ok(months / 12),
            "M" => Ok(months),
            "YM" => Ok(months % 12),
            "MD" => Ok(days),
            // Whole months are measured from the start, the remaining days before the end.
            "YD" => {
                let (year, month) = year_month(sy, i64::from(sm) + months % 12)?;
                Ok(self.first(year, month)? - self.first(sy, sm)? + days)
            }
            _ => Err(error("#NUM!")),
        }
    }

    pub(super) fn calculate(self, name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
        let integer = |v: &Value| numeric(v, culture).map(|n| n.floor() as i32);
        let result = match name {
            "DATE" => self.date(integer(&args[0])?, integer(&args[1])?, integer(&args[2])?)?,
            "DATEDIF" => self.difference(
                numeric(&args[0], culture)?,
                numeric(&args[1], culture)?,
                &args[2],
            )?,
            _ => return Err(error("#VALUE!")),
        };
        Ok(number(result as f64))
    }
}
