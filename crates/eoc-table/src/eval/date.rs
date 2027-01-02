//! Date and time functions on the serial numbers of the workbook's date system.
use std::collections::BTreeSet;

use super::signature::Signature;
use super::special::plain;
use super::{Engine, EvalError, Operand, Result, Value, scalar};
use crate::format::{Culture, DateSystem, text_number};
use crate::formula::Parameter::{
    Basis, Counting, Day, End, European, Holidays, Hour, Minute, Months, Second, Start, Text, Time,
    Weekend, Workdays,
};
use scalar::{Scalar, error, number, numeric};

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("DATEVALUE", &[Text], 1),
    Signature::new("DAY", &[Day], 1),
    Signature::new("DAYS", &[End, Start], 2),
    Signature::new("DAYS360", &[Start, End, European], 2),
    Signature::new("EOMONTH", &[Day, Months], 2),
    Signature::new("HOUR", &[Time], 1),
    Signature::new("ISOWEEKNUM", &[Day], 1),
    Signature::new("MINUTE", &[Time], 1),
    Signature::new("MONTH", &[Day], 1),
    Signature::new("NETWORKDAYS", &[Start, End, Holidays], 2),
    Signature::new("NETWORKDAYS.INTL", &[Start, End, Weekend, Holidays], 2),
    Signature::new("SECOND", &[Time], 1),
    Signature::new("TIME", &[Hour, Minute, Second], 3),
    Signature::new("TIMEVALUE", &[Text], 1),
    Signature::new("WEEKDAY", &[Day, Counting], 1),
    Signature::new("WEEKNUM", &[Day, Counting], 1),
    Signature::new("WORKDAY", &[Start, Workdays, Holidays], 2),
    Signature::new("WORKDAY.INTL", &[Start, Workdays, Weekend, Holidays], 2),
    Signature::new("YEAR", &[Day], 1),
    Signature::new("YEARFRAC", &[Start, End, Basis], 2),
];

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    engine.date_function(name, args)
}

const SECONDS: f64 = 86_400.0;
/// TIME takes no larger field.
const FIELD: f64 = 32_767.0;

fn out_of_range() -> Value {
    error("#NUM!")
}

/// Whether each weekday from Monday on belongs to the weekend.
/// The days between the first ones of both date systems.
const EPOCH_1904: i64 = 1462;

type FreeDays = [bool; 7];

#[derive(Clone, Copy)]
struct Days {
    system: DateSystem,
    last: i64,
}

impl Days {
    fn new(system: DateSystem) -> Scalar<Self> {
        let last = system.serial(9999, 12, 31).map_err(|_| out_of_range())?;
        Ok(Self { system, last })
    }

    /// The former Analysis ToolPak counts a text from 1900 and takes the epoch of a 1904 workbook away again.
    fn given(self, value: &Value, culture: Culture) -> Scalar<i64> {
        let day = plain(value, culture)?;
        let typed = matches!(value, Value::Text(_)) && self.system == DateSystem::Excel1904;
        self.serial(if typed { day - EPOCH_1904 as f64 } else { day })
    }

    fn serial(self, value: f64) -> Scalar<i64> {
        let first = match self.system {
            DateSystem::Odf { .. } => self.last - 3_652_058,
            _ => 0,
        };
        let day = value.floor();
        if day < first as f64 || day > self.last as f64 {
            return Err(out_of_range());
        }
        Ok(day as i64)
    }

    /// A moment less than half a second before midnight shows the next day.
    fn shown(self, value: f64) -> Scalar<i64> {
        self.serial(value)?;
        self.serial((value * SECONDS).round() / SECONDS)
    }

    fn parts(self, day: i64) -> Scalar<(i32, u8, u8)> {
        self.system.date(day).map_err(|_| out_of_range())
    }

    fn first(self, year: i32, month: u8) -> Scalar<i64> {
        self.system
            .serial(year, month, 1)
            .map_err(|_| out_of_range())
    }

    fn month_end(self, year: i32, month: u8) -> Scalar<i64> {
        if (year, month) == (9999, 12) {
            return Ok(self.last);
        }
        let (year, month) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        Ok(self.first(year, month)? - 1)
    }

    /// Monday is zero. Excel's own first days of 1900 keep the weekday that they are shown with.
    fn weekday(self, day: i64) -> Scalar<i64> {
        let monday = match self.system {
            DateSystem::Excel1900 => 2,
            system => system.serial(2000, 1, 3).map_err(|_| out_of_range())?,
        };
        Ok((day - monday).rem_euclid(7))
    }

    /// The weeks of a year start on the given weekday, and the first one holds January 1.
    fn week(self, day: i64, start: i64) -> Scalar<i64> {
        let (year, _, _) = self.parts(day)?;
        let first = self.first(year, 1)?;
        let offset = (self.weekday(first)? - start).rem_euclid(7);
        Ok((day - first + offset).div_euclid(7) + 1)
    }

    /// The ISO week holds the Thursday that decides its year.
    fn iso_week(self, day: i64) -> Scalar<i64> {
        let thursday = day - self.weekday(day)? + 3;
        if thursday < 1 {
            // 1899 ended in its week 52, and 1903 in its week 53.
            let last = if self.system == DateSystem::Excel1904 {
                53
            } else {
                52
            };
            return Ok(last);
        }
        let (year, _, _) = self.parts(thursday.min(self.last))?;
        Ok((thursday - self.first(year, 1)?) / 7 + 1)
    }

    fn february_end(self, (year, month, day): (i32, u8, u8)) -> bool {
        let leap = leap(year) || self.system == DateSystem::Excel1900 && year == 1900;
        month == 2 && day == if leap { 29 } else { 28 }
    }
}

fn leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

type Date = (i32, u8, u8);

fn months360(start: Date, end: Date) -> i64 {
    i64::from(end.0 - start.0) * 360
        + (i64::from(end.1) - i64::from(start.1)) * 30
        + i64::from(end.2)
        - i64::from(start.2)
}

fn days360(days: Days, start: i64, end: i64, european: bool) -> Scalar<i64> {
    let (mut from, mut to) = (days.parts(start)?, days.parts(end)?);
    if european {
        from.2 = from.2.min(30);
        to.2 = to.2.min(30);
    } else {
        if from.2 == 31 || days.february_end(from) {
            from.2 = 30;
        }
        // The last of a month is the first of the next one unless the start is a last day too.
        if to.2 == 31 && from.2 == 30 {
            to.2 = 30;
        }
    }
    Ok(months360(from, to))
}

/// The mean length of the years that basis 1 counts.
fn year_length(start: Date, end: Date) -> f64 {
    let within = start.0 == end.0 || start.0 + 1 == end.0 && (start.1, start.2) >= (end.1, end.2);
    if within {
        let leap = if start.0 == end.0 {
            leap(start.0)
        } else {
            leap(start.0) && (start.1, start.2) <= (2, 29)
                || leap(end.0) && (end.1, end.2) >= (2, 29)
        };
        return if leap { 366.0 } else { 365.0 };
    }
    let longer = (start.0..=end.0).filter(|&year| leap(year)).count();
    365.0 + longer as f64 / f64::from(end.0 - start.0 + 1)
}

fn year_fraction(days: Days, start: i64, end: i64, basis: f64) -> Scalar<f64> {
    let (start, end) = (start.min(end), start.max(end));
    let actual = (end - start) as f64;
    // In a 1904 workbook the calendar sees every date one day too late.
    let late = i64::from(days.system == DateSystem::Excel1904);
    let (start, end) = (start + late, (end + late).min(days.last));
    let (from, to) = (days.parts(start)?, days.parts(end)?);
    match basis as i64 {
        0 => {
            // Here 1900 is no leap year, and only the day that was given decides about the end.
            let closes =
                |(year, month, day): Date| month == 2 && day == if leap(year) { 29 } else { 28 };
            let (mut from, mut to) = (from, to);
            let first = closes(from);
            if first && closes(to) || to.2 == 31 && from.2 >= 30 {
                to.2 = 30;
            }
            if first || from.2 == 31 {
                from.2 = 30;
            }
            Ok(months360(from, to) as f64 / 360.0)
        }
        1 => Ok(actual / year_length(from, to)),
        2 => Ok(actual / 360.0),
        3 => Ok(actual / 365.0),
        _ => Ok(days360(days, start, end, true)? as f64 / 360.0),
    }
}

/// The whole seconds of the day that a serial number shows.
fn seconds(value: f64) -> i64 {
    ((value - value.floor()) * SECONDS).round() as i64 % SECONDS as i64
}

fn time(hours: f64, minutes: f64, seconds: f64) -> Scalar<f64> {
    let fields = [hours, minutes, seconds].map(f64::floor);
    if fields.iter().any(|&field| field > FIELD) {
        return Err(out_of_range());
    }
    let total = fields[0] * 3600.0 + fields[1] * 60.0 + fields[2];
    if total < 0.0 {
        return Err(out_of_range());
    }
    Ok((total % SECONDS) / SECONDS)
}

/// Whether a text is a whole number with a fraction, such as "1 1/2".
fn mixed(text: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    text.trim().split_once(' ').is_some_and(|(whole, rest)| {
        digits(whole)
            && rest
                .split_once('/')
                .is_some_and(|(over, under)| digits(over) && digits(under))
    })
}

/// The first day of the week, with Monday as zero, for the types that WEEKDAY and WEEKNUM share.
fn week_start(kind: f64) -> Option<i64> {
    match kind.trunc() as i64 {
        1 | 17 => Some(6),
        2 | 11 => Some(0),
        kind @ 12..=16 => Some(kind - 11),
        _ => None,
    }
}

fn weekday(days: Days, day: i64, kind: f64) -> Scalar<i64> {
    let weekday = days.weekday(day)?;
    if kind.trunc() == 3.0 {
        return Ok(weekday);
    }
    let start = week_start(kind).ok_or_else(out_of_range)?;
    Ok((weekday - start).rem_euclid(7) + 1)
}

fn apply(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let days = Days::new(culture.system)?;
    let value = |index: usize| numeric(&args[index], culture);
    let optional = |index: usize, default: f64| {
        args.get(index)
            .map_or(Ok(default), |value| numeric(value, culture))
    };
    let result = match name {
        "YEAR" => days.parts(days.serial(value(0)?)?)?.0.into(),
        "MONTH" => days.parts(days.serial(value(0)?)?)?.1.into(),
        "DAY" => days.parts(days.shown(value(0)?)?)?.2.into(),
        "HOUR" | "MINUTE" | "SECOND" => {
            let value = value(0)?;
            days.serial(value)?;
            let seconds = seconds(value);
            match name {
                "HOUR" => seconds / 3600,
                "MINUTE" => seconds / 60 % 60,
                _ => seconds % 60,
            }
        }
        "TIME" => return Ok(number(time(value(0)?, value(1)?, value(2)?)?)),
        "DATEVALUE" | "TIMEVALUE" => {
            let Value::Text(text) = &args[0] else {
                return Err(match &args[0] {
                    Value::Error(_) => args[0].clone(),
                    _ => error("#VALUE!"),
                });
            };
            // A plain number is neither a date nor a time.
            let moment = text_number(text, culture)
                .filter(|_| text.contains(['/', '-', ':', '.', ',', ' ', '年', '月']))
                .or_else(|| {
                    text_number(text, culture).filter(|_| text.contains(char::is_alphabetic))
                })
                .filter(|_| scalar::parse(text).is_err() && !mixed(text))
                .ok_or_else(|| error("#VALUE!"))?;
            return Ok(number(if name == "DATEVALUE" {
                moment.floor()
            } else {
                moment - moment.floor()
            }));
        }
        "DAYS" => {
            let end = days.serial(value(0)?)?;
            end - days.serial(value(1)?)?
        }
        "DAYS360" => {
            let (start, end) = (value(0)?, value(1)?);
            let european = args.get(2).map_or(Ok(false), scalar::logical)?;
            days360(days, days.shown(start)?, days.shown(end)?, european)?
        }
        "WEEKDAY" => {
            let (day, kind) = (value(0)?, optional(1, 1.0)?);
            weekday(days, days.shown(day)?, kind)?
        }
        "ISOWEEKNUM" => days.iso_week(days.serial(value(0)?)?)?,
        _ => return Err(error("#VALUE!")),
    };
    Ok(number(result as f64))
}

/// Functions of the former Analysis ToolPak, with arguments that are prepared for it.
fn analysis(name: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let days = Days::new(culture.system)?;
    let result = match name {
        "EOMONTH" => {
            let start = days.given(&args[0], culture)?;
            let months = plain(&args[1], culture)?.trunc();
            let (year, month, _) = days.parts(start)?;
            let total = f64::from(year) * 12.0 + f64::from(month) - 1.0 + months;
            if !(0.0..120_000.0).contains(&total) {
                return Err(out_of_range());
            }
            let total = total as i32;
            let (year, month) = (total / 12, (total % 12 + 1) as u8);
            if let DateSystem::Odf { .. } = culture.system {
                days.serial(days.month_end(year, month)? as f64)?
            } else {
                // Both systems count from 1900 here, without a leap day in that year. Day zero is no end.
                let calendar = Days::new(DateSystem::Excel1900)?;
                let end = match (year, month) {
                    (1900, 2) => 59,
                    _ => calendar.month_end(year, month)?,
                };
                if end < 1 {
                    return Err(out_of_range());
                }
                let epoch = if culture.system == DateSystem::Excel1904 {
                    EPOCH_1904
                } else {
                    0
                };
                end - epoch
            }
        }
        "WEEKNUM" => {
            let day = days.given(&args[0], culture)?;
            let kind = args.get(1).map_or(Ok(1.0), |kind| plain(kind, culture))?;
            if kind.trunc() == 21.0 {
                days.iso_week(day)?
            } else {
                days.week(day, week_start(kind).ok_or_else(out_of_range)?)?
            }
        }
        "YEARFRAC" => {
            let basis = args.get(2).map_or(Ok(0.0), |basis| plain(basis, culture))?;
            if !(0.0..5.0).contains(&basis) {
                return Err(out_of_range());
            }
            let start = days.given(&args[0], culture)?;
            let end = days.given(&args[1], culture)?;
            return Ok(number(year_fraction(days, start, end, basis)?));
        }
        _ => return Err(error("#VALUE!")),
    };
    Ok(number(result as f64))
}

fn weekend(value: &Value, culture: Culture) -> Scalar<FreeDays> {
    if let Value::Error(_) = value {
        return Err(out_of_range());
    }
    if let Value::Text(text) = value {
        let marks: Vec<_> = text.chars().collect();
        if marks.len() != 7 || marks.iter().any(|mark| !matches!(mark, '0' | '1')) {
            return Err(error("#VALUE!"));
        }
        return Ok(std::array::from_fn(|day| marks[day] == '1'));
    }
    let mut weekend = [false; 7];
    match numeric(value, culture)?.trunc() as i64 {
        kind @ 1..=7 => {
            weekend[(kind as usize + 4) % 7] = true;
            weekend[(kind as usize + 5) % 7] = true;
        }
        kind @ 11..=17 => weekend[(kind as usize - 5) % 7] = true,
        _ => return Err(out_of_range()),
    }
    Ok(weekend)
}

struct Work<'a> {
    days: Days,
    weekend: FreeDays,
    holidays: &'a BTreeSet<i64>,
}

impl Work<'_> {
    fn free(&self, day: i64) -> Scalar<bool> {
        Ok(self.weekend[self.days.weekday(day)? as usize])
    }

    /// Holidays between two days, both included, that are no weekend.
    fn lost(&self, first: i64, last: i64) -> Scalar<i64> {
        let mut count = 0;
        for &day in self.holidays.range(first..=last) {
            count += i64::from(!self.free(day)?);
        }
        Ok(count)
    }

    /// Excel takes a lone holiday off from Monday to Friday, whatever the weekend is.
    fn between(&self, start: i64, end: i64, lone: bool) -> Scalar<i64> {
        let (first, last) = (start.min(end), start.max(end));
        let weekly = self.weekend.iter().filter(|&&free| !free).count() as i64;
        let weeks = (last - first + 1) / 7;
        let mut count = weeks * weekly;
        for day in first + weeks * 7..=last {
            count += i64::from(!self.free(day)?);
        }
        count -= match self.holidays.first() {
            Some(&day) if lone => {
                i64::from((first..=last).contains(&day) && self.days.weekday(day)? < 5)
            }
            _ => self.lost(first, last)?,
        };
        Ok(if start > end { -count } else { count })
    }

    fn after(&self, start: i64, count: i64) -> Scalar<i64> {
        let weekly = self.weekend.iter().filter(|&&free| !free).count() as i64;
        if weekly == 0 {
            return Err(error("#VALUE!"));
        }
        let step = count.signum();
        let mut left = count.abs();
        let mut day = start;
        while left > 0 {
            let from = day;
            let weeks = (left - 1) / weekly;
            day += step * weeks * 7;
            left -= weeks * weekly;
            while left > 0 {
                day += step;
                left -= i64::from(!self.free(day)?);
            }
            self.days.serial(day as f64)?;
            // Every holiday on the way asks for one more day.
            left = if step > 0 {
                self.lost(from + 1, day)?
            } else {
                self.lost(day, from - 1)?
            };
        }
        Ok(day)
    }
}

impl Engine<'_> {
    fn date_function(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        match name {
            "EOMONTH" | "WEEKNUM" | "YEARFRAC" => {
                let mut args = args;
                // An omitted option means its default.
                let required = if name == "WEEKNUM" { 1 } else { 2 };
                while args.len() > required && matches!(args.last(), Some(Operand::Missing)) {
                    args.pop();
                }
                let inputs = self.cell_texts(args, 2)?;
                let inputs = self.walked_inputs(inputs)?;
                self.map_scalars(inputs, |values| {
                    analysis(name, values, culture).unwrap_or_else(|e| e)
                })
            }
            "WORKDAY" | "WORKDAY.INTL" | "NETWORKDAYS" | "NETWORKDAYS.INTL" => {
                self.working_days(name, args)
            }
            _ => self.map_scalars(args, |values| {
                apply(name, values, culture).unwrap_or_else(|e| e)
            }),
        }
    }

    fn working_days(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        let culture = self.culture;
        let mut args = args.into_iter();
        let inputs = vec![
            args.next().ok_or(EvalError::Limit)?,
            args.next().ok_or(EvalError::Limit)?,
        ];
        let weekends = name.ends_with(".INTL").then(|| match args.next() {
            None | Some(Operand::Missing) => Operand::Scalar(Value::Number(1.0)),
            Some(weekend) => weekend,
        });
        let inputs = self.cell_texts(inputs, 2)?;
        let mut inputs = self.walked_inputs(inputs)?;
        inputs.extend(weekends);
        let mut holidays = BTreeSet::new();
        let mut refused = None;
        let days = match Days::new(culture.system) {
            Ok(days) => days,
            Err(error) => return Ok(Operand::Scalar(error)),
        };
        let between = name.starts_with("NETWORKDAYS");
        let list = args.next().filter(|arg| !matches!(arg, Operand::Missing));
        let lone = matches!(list, Some(Operand::Scalar(_)));
        if let Some(list) = list {
            for value in self.every_value(list, false)? {
                if value == Value::Blank {
                    continue;
                }
                let day = if lone && between {
                    days.given(&value, culture)
                } else {
                    plain(&value, culture).and_then(|day| days.serial(day))
                };
                match day {
                    Ok(day) => {
                        holidays.insert(day);
                    }
                    Err(error) => {
                        refused = Some(error);
                        break;
                    }
                }
            }
        }
        self.map_scalars(inputs, |values| {
            let result = || -> Scalar<i64> {
                let free = || {
                    values.get(2).map_or(
                        Ok([false, false, false, false, false, true, true]),
                        |value| weekend(value, culture),
                    )
                };
                // WORKDAY complains about its dates first, NETWORKDAYS about its holidays.
                let usable = || refused.clone().map_or(Ok(()), Err);
                if between {
                    usable()?;
                    let weekend = free().map_err(|found| match &values[2] {
                        Value::Error(_) => error("#VALUE!"),
                        _ => found,
                    })?;
                    let start = days.given(&values[0], culture)?;
                    let end = days.given(&values[1], culture)?;
                    let holidays = &holidays;
                    return Work {
                        days,
                        weekend,
                        holidays,
                    }
                    .between(start, end, lone);
                }
                let start = days.given(&values[0], culture)?;
                let limit = 4.0 * days.last as f64;
                let count = plain(&values[1], culture)?.floor().clamp(-limit, limit) as i64;
                if count == 0 {
                    return Ok(start);
                }
                let weekend = free()?;
                let none = BTreeSet::new();
                let work = |holidays| Work {
                    days,
                    weekend,
                    holidays,
                };
                if refused.is_some() {
                    work(&none).after(start, count)?;
                }
                usable()?;
                work(&holidays).after(start, count)
            };
            result().map_or_else(|e| e, |day| number(day as f64))
        })
    }
}
