//! MS-XLS §2.5.65 DateAsNum and ODF 1.4 Part 3 §§9.4.2, 19.618.
use std::fmt::Write;

use super::decimal::Decimal;
use super::parse::Token;
use super::{FormatError, Formatted, Locale, Result};

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DateSystem {
    #[default]
    Excel1900,
    Excel1904,
    Odf {
        year: i32,
        month: u8,
        day: u8,
    },
}

fn month_days(year: i32, month: u8) -> u8 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

// One-based Gregorian ordinal. Day 1 was Monday.
fn before_year(year: i32) -> i64 {
    let y = i64::from(year) - 1;
    y * 365 + y / 4 - y / 100 + y / 400
}

fn ordinal(year: i32, month: u8, day: u8) -> Result<i64> {
    if !(1..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=month_days(year, month)).contains(&day)
    {
        return Err(FormatError::InvalidDate);
    }
    let days = (1..month)
        .map(|m| i64::from(month_days(year, m)))
        .sum::<i64>();
    Ok(before_year(year) + days + i64::from(day))
}

fn civil(ordinal: i64) -> Result<(i32, u8, u8)> {
    if !(1..=before_year(10_000)).contains(&ordinal) {
        return Err(FormatError::InvalidDate);
    }
    let (mut year, mut high) = (1_i32, 10_000_i32);
    while year + 1 < high {
        let mid = year.midpoint(high);
        if before_year(mid) < ordinal {
            year = mid;
        } else {
            high = mid;
        }
    }
    let mut day = ordinal - before_year(year);
    let mut month = 1;
    while day > i64::from(month_days(year, month)) {
        day -= i64::from(month_days(year, month));
        month += 1;
    }
    Ok((year, month, day as u8))
}

impl DateSystem {
    pub const ODF: Self = Self::Odf {
        year: 1899,
        month: 12,
        day: 30,
    };

    fn epoch(self) -> Result<i64> {
        match self {
            Self::Excel1900 => Ok(before_year(1900)),
            Self::Excel1904 => Ok(before_year(1904) + 1),
            Self::Odf { year, month, day } => ordinal(year, month, day),
        }
    }

    fn physical(self, serial: i64) -> Result<i64> {
        if self == Self::Excel1900 && serial == 60 {
            return Err(FormatError::InvalidDate);
        }
        self.epoch()?
            .checked_add(serial)
            .map(|day| day - i64::from(self == Self::Excel1900 && serial > 60))
            .ok_or(FormatError::InvalidDate)
    }

    /// Excel's compatibility labels 1900-01-00 and 1900-02-29 are preserved for display.
    pub fn date(self, serial: i64) -> Result<(i32, u8, u8)> {
        match (self, serial) {
            (Self::Excel1900, 0) => Ok((1900, 1, 0)),
            (Self::Excel1900, 60) => Ok((1900, 2, 29)),
            _ => civil(self.physical(serial)?),
        }
    }

    pub fn serial(self, year: i32, month: u8, day: u8) -> Result<i64> {
        match (self, year, month, day) {
            (Self::Excel1900, 1900, 1, 0) => Ok(0),
            (Self::Excel1900, 1900, 2, 29) => Ok(60),
            _ => {
                let days = ordinal(year, month, day)? - self.epoch()?;
                Ok(days + i64::from(self == Self::Excel1900 && days >= 60))
            }
        }
    }

    /// Preserve time of day. The fictitious leap day has no equivalent in another system.
    pub fn convert(self, value: f64, target: Self) -> Result<f64> {
        if !value.is_finite() {
            return Err(FormatError::Overflow);
        }
        let day = value.floor() as i64;
        if self == target {
            self.date(day)?;
            return Ok(value);
        }
        let (y, m, d) = civil(self.physical(day)?)?;
        Ok(target.serial(y, m, d)? as f64 + (value - value.floor()))
    }

    fn weekday(self, day: i64) -> Result<usize> {
        let ordinal = if self == Self::Excel1900 {
            day - 1
        } else {
            self.physical(day)?
        };
        Ok(ordinal.rem_euclid(7) as usize)
    }
}

/// The Japanese era of a day and its first year.
fn era(year: i32, month: u8, day: u8) -> ([&'static str; 3], i32) {
    [
        ((2019, 5, 1), ["R", "令", "令和"]),
        ((1989, 1, 8), ["H", "平", "平成"]),
        ((1926, 12, 25), ["S", "昭", "昭和"]),
        ((1912, 7, 30), ["T", "大", "大正"]),
    ]
    .into_iter()
    .find(|&(start, _)| (year, month, day) >= start)
    .map_or((["M", "明", "明治"], 1868), |(start, names)| {
        (names, start.0)
    })
}

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// The most days whose milliseconds fit an integer.
const LONGEST: f64 = (i64::MAX / DAY) as f64;

/// A count of hours, minutes or seconds with its 15 significant digits.
fn elapsed(tokens: &[Token], value: f64, out: &mut Formatted) -> Result<()> {
    if value < 0.0 {
        out.text.push('-');
    }
    for token in tokens {
        if let Token::Elapsed(unit, _) | Token::Date(unit, _) = token {
            let units = match unit {
                'h' => DAY / HOUR,
                'm' => DAY / MINUTE,
                _ => DAY / SECOND,
            };
            out.append(&Decimal::new(value.abs() * units as f64, 0)?.parts().0)?;
        } else {
            out.literal(token)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct Calendar {
    date: bool,
    /// The unit that counts on beyond its usual limit.
    elapsed: Option<char>,
    period: bool,
    subsecond: Option<(usize, usize)>,
    precision: i64,
}

fn unit(t: &Token) -> Option<char> {
    match t {
        Token::Date(u, _) | Token::Elapsed(u, _) => Some(*u),
        _ => None,
    }
}

/// Hours or seconds may follow their own total, which they repeat. Behind another unit Excel shows stray numbers.
fn repeated(tokens: &[Token], total: char) -> bool {
    let units: Vec<_> = tokens.iter().filter_map(unit).collect();
    let leading = units.iter().take_while(|&&u| u == total).count();
    let all = units.iter().filter(|&&u| u == total).count();
    all == 1 || total != 'm' && leading == all
}

impl Calendar {
    pub fn parse(tokens: &mut [Token]) -> Result<Self> {
        let mut result = Self {
            date: false,
            elapsed: None,
            period: false,
            subsecond: None,
            precision: DAY,
        };
        let invalid = FormatError::InvalidFormat;
        let mut previous = None;
        for i in 0..tokens.len() {
            if let Token::Date('m', count) = tokens[i] {
                let next = tokens[i + 1..].iter().find_map(unit);
                if count > 2 || (previous != Some('h') && next != Some('s')) {
                    tokens[i] = Token::Date('M', count);
                }
            }
            match tokens[i] {
                Token::Elapsed(u, _) => {
                    if result.elapsed.replace(u).is_some() {
                        return Err(invalid);
                    }
                }
                Token::Date('y' | 'M' | 'd' | 'e' | 'b' | 'g', _) => result.date = true,
                Token::Date('h' | 'm' | 's', _) => {}
                Token::Period { .. } if !result.period => result.period = true,
                Token::Point if matches!(tokens.get(i + 1), Some(Token::Digit('0'))) => {
                    if i == 0 || unit(&tokens[i - 1]) != Some('s') || result.subsecond.is_some() {
                        return Err(invalid);
                    }
                    let count = tokens[i + 1..]
                        .iter()
                        .take_while(|&t| *t == Token::Digit('0'))
                        .count();
                    if count > 3 {
                        return Err(invalid);
                    }
                    result.subsecond = Some((i, count));
                    result.precision = 10_i64.pow(3 - count as u32);
                }
                Token::Digit('0') if result.subsecond.is_some_and(|(pos, len)| i <= pos + len) => {}
                Token::Literal(_)
                | Token::Space(_)
                | Token::Fill(_)
                | Token::Point
                | Token::Slash
                | Token::Comma => {}
                _ => return Err(invalid),
            }
            if let Some(u) = unit(&tokens[i]) {
                previous = Some(u);
                result.precision = result.precision.min(match u {
                    'h' => HOUR,
                    'm' => MINUTE,
                    's' => SECOND,
                    _ => DAY,
                });
            }
        }
        if previous.is_none() && !result.period
            || result
                .elapsed
                .is_some_and(|u| result.period || result.date || !repeated(tokens, u))
        {
            return Err(invalid);
        }
        Ok(result)
    }

    pub fn write(
        &self,
        tokens: &[Token],
        value: f64,
        (locale, named): (Locale, Locale),
        system: DateSystem,
        out: &mut Formatted,
    ) -> Result<()> {
        // A total alone is a plain count, without a calendar behind it.
        let count = self.subsecond.is_none()
            && self
                .elapsed
                .is_some_and(|total| tokens.iter().filter_map(unit).all(|u| u == total));
        let odf = matches!(system, DateSystem::Odf { .. });
        if count && value.abs() > LONGEST {
            return elapsed(tokens, value, out);
        }
        let mut value = value;
        if value < 0.0 && (self.elapsed.is_some() || system == DateSystem::Excel1904) {
            if !count && system == DateSystem::Excel1900 {
                return Err(FormatError::InvalidDate);
            }
            out.text.push('-');
            value = -value;
        }
        if value.abs() > LONGEST || value < 0.0 && !odf {
            return Err(FormatError::InvalidDate);
        }
        // Excel rounds to the second or its shown fraction. Larger units are cut off.
        let step = self.precision.min(SECOND);
        let mut day = value.floor() as i64;
        let mut time = ((value - value.floor()) * (DAY / step) as f64).round() as i64 * step;
        if time == DAY {
            day += 1;
            time = 0;
        }
        let (year, month, date) = if self.date || !count {
            system.date(day)?
        } else {
            (0, 0, 0)
        };
        let hour = time / HOUR;
        for (i, token) in tokens.iter().enumerate() {
            match *token {
                Token::Date('y', 1..=2) => write!(out.text, "{:02}", year % 100).unwrap(),
                Token::Date('y', _) => write!(out.text, "{year:04}").unwrap(),
                Token::Date('b', 1..=2) => out.append(&format!("{:04}", year + 543)[2..4])?,
                Token::Date('b', _) => write!(out.text, "{:04}", year + 543).unwrap(),
                Token::Date('e', count) => match named {
                    Locale::JaJp => {
                        let (_, first) = era(year, month, date);
                        let year = year - first + 1;
                        write!(
                            out.text,
                            "{year:0width$}",
                            width = usize::from(count.min(2))
                        )
                        .unwrap();
                    }
                    Locale::ZhTw => return Err(FormatError::UnsupportedFormat),
                    _ => write!(out.text, "{year:04}").unwrap(),
                },
                Token::Date('g', count) => match named {
                    Locale::JaJp => {
                        out.append(era(year, month, date).0[usize::from(count.min(3)) - 1])?
                    }
                    Locale::ZhTw => return Err(FormatError::UnsupportedFormat),
                    _ => {}
                },
                Token::Date('M', count @ 3..) => {
                    out.append(named.month(month, if count > 5 { 4 } else { count }))?
                }
                Token::Date('d', count @ 3..) => {
                    out.append(named.day(system.weekday(day)?, count == 3))?
                }
                Token::Elapsed(field, count) | Token::Date(field, count)
                    if self.elapsed == Some(field) =>
                {
                    let divisor = match field {
                        'h' => HOUR,
                        'm' => MINUTE,
                        _ => SECOND,
                    };
                    let value = (day * DAY + time) / divisor;
                    write!(out.text, "{value:0width$}", width = usize::from(count)).unwrap();
                }
                Token::Date(field, count) => {
                    let value = match field {
                        'M' => i64::from(month),
                        'd' => i64::from(date),
                        'h' if self.period => (hour + 11) % 12 + 1,
                        'h' => hour,
                        'm' => time / MINUTE % 60,
                        's' => time / SECOND % 60,
                        _ => return Err(FormatError::InvalidFormat),
                    };
                    write!(
                        out.text,
                        "{value:0width$}",
                        width = usize::from(count.min(2))
                    )
                    .unwrap();
                }
                Token::Period { short, lower } => {
                    let text = if short {
                        if hour >= 12 { "P" } else { "A" }
                    } else {
                        named.period(hour >= 12)
                    };
                    if lower {
                        out.append(&text.to_ascii_lowercase())?;
                    } else {
                        out.append(text)?;
                    }
                }
                Token::Point if self.subsecond.is_some_and(|(pos, _)| i == pos) => {
                    out.text.push(locale.decimal());
                    let digits = format!("{:03}", time % SECOND);
                    out.append(&digits[..self.subsecond.unwrap().1])?;
                }
                Token::Digit('0') => {}
                _ => out.literal(token)?,
            }
        }
        Ok(())
    }
}
