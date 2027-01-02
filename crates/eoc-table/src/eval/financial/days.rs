//! Day counts and interest periods of securities.
use super::{Scalar, Value, error, invalid, plain};
use crate::format::{Culture, DateSystem};

/// How days and years are counted.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Basis {
    American30,
    Actual,
    Actual360,
    Actual365,
    European30,
}

impl Basis {
    pub(super) fn new(value: f64) -> Scalar<Self> {
        if value < 0.0 {
            return Err(invalid());
        }
        Ok(match value.trunc() {
            0.0 => Self::American30,
            1.0 => Self::Actual,
            2.0 => Self::Actual360,
            3.0 => Self::Actual365,
            4.0 => Self::European30,
            _ => return Err(invalid()),
        })
    }
}

/// A date that may lie before the first one of the workbook.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Date {
    year: i32,
    month: u8,
    day: u8,
}

fn leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn length(year: i32, month: u8) -> u8 {
    match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Date {
    fn last(self) -> bool {
        self.day == length(self.year, self.month)
    }

    fn end_of_february(self) -> bool {
        self.month == 2 && self.last()
    }

    /// The date some months away. The end of a month stays one when `end` is set.
    fn moved(self, months: i32, end: bool) -> Self {
        let index = self.year * 12 + i32::from(self.month) - 1 + months;
        let (year, month) = (index.div_euclid(12), (index.rem_euclid(12) + 1) as u8);
        let last = length(year, month);
        let day = if end { last } else { self.day.min(last) };
        Self { year, month, day }
    }

    /// Days from a fixed date, in the Gregorian calendar throughout.
    fn ordinal(self) -> i64 {
        let months = i64::from(self.year) * 12 + i64::from(self.month) - 3;
        let (year, month) = (months.div_euclid(12), months.rem_euclid(12));
        let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
        year * 365 + leaps + (153 * month + 2) / 5 + i64::from(self.day)
    }
}

/// Days between two dates in months of 30 days.
fn thirty(a: Date, b: Date, american: bool) -> f64 {
    let (mut first, mut last) = (i32::from(a.day), i32::from(b.day));
    if american {
        if last == 31 && first >= 30 {
            last = 30;
        }
        if a.end_of_february() {
            first = 30;
            if b.end_of_february() {
                last = 30;
            }
        }
    } else {
        last = last.min(30);
    }
    let months = (b.year - a.year) * 12 + i32::from(b.month) - i32::from(a.month);
    f64::from(months * 30 + last - first.min(30))
}

/// Years between two dates: whole ones from the first date, then the days that remain.
fn years(start: Date, end: Date, basis: Basis) -> f64 {
    let at = |count: i32| start.moved(12 * count, false);
    let mut count = end.year - start.year;
    if at(count) > end {
        count -= 1;
    }
    let days = |a: Date, b: Date| (b.ordinal() - a.ordinal()) as f64;
    let part = match basis {
        Basis::American30 => thirty(at(count), end, true) / 360.0,
        Basis::European30 => thirty(at(count), end, false) / 360.0,
        Basis::Actual => days(at(count), end) / days(at(count), at(count + 1)),
        Basis::Actual360 => days(at(count), end) / 360.0,
        Basis::Actual365 => days(at(count), end) / 365.0,
    };
    f64::from(count) + part
}

/// In a 1904 workbook these functions count from 1900, and most see every date one day too late.
const EPOCH_1904: i64 = 1462;
const CALENDAR: DateSystem = DateSystem::Excel1900;

/// The first day of a workbook, counted from 1900.
fn epoch(system: DateSystem) -> i64 {
    if system == CALENDAR { 0 } else { EPOCH_1904 }
}

/// The calendar of a workbook.
#[derive(Clone, Copy)]
pub(super) struct Days {
    system: DateSystem,
    shift: i64,
    /// What a date typed as text is moved by.
    typed: i64,
    /// The earliest day that a period may begin on.
    pub first: i64,
}

impl Days {
    pub(super) fn new(system: DateSystem) -> Self {
        let shift = if system == CALENDAR {
            0
        } else {
            EPOCH_1904 + 1
        };
        Self {
            system,
            shift,
            typed: shift.min(1),
            first: 0,
        }
    }

    /// The same for COUPNUM and the functions of treasury bills, which see typed dates like numbers.
    pub(super) fn alike(system: DateSystem) -> Self {
        let days = Self::new(system);
        Self {
            typed: days.shift,
            ..days
        }
    }

    /// The true dates, which only ACCRINT sees in a 1904 workbook.
    pub(super) fn exact(system: DateSystem) -> Self {
        let first = epoch(system);
        Self {
            system,
            shift: first,
            typed: first,
            first,
        }
    }

    /// The whole day of an argument. In most functions a typed date of a 1904 workbook loses its epoch.
    pub(super) fn day(self, value: &Value, culture: Culture) -> Scalar<i64> {
        let number = plain(value, culture)?;
        let end = self.system.serial(9999, 12, 31).map_err(|_| invalid())? + 1;
        if !(0.0..end as f64).contains(&number) {
            return Err(invalid());
        }
        let shift = match value {
            Value::Text(_) => self.typed,
            _ => self.shift,
        };
        Ok(number as i64 + shift)
    }

    fn date(self, serial: i64) -> Scalar<Date> {
        let (year, month, day) = CALENDAR.date(serial).map_err(|_| invalid())?;
        Ok(Date { year, month, day })
    }

    /// The serial of a date. Excel shows a period that began before its first day from day zero.
    fn serial(self, date: Date) -> Scalar<i64> {
        let least = (self.shift - self.first).min(1);
        if date.year < 1900 {
            return Ok(least);
        }
        let found = CALENDAR.serial(date.year, date.month, date.day);
        found.map(|day| day.max(least)).map_err(|_| invalid())
    }

    /// The serial of a date that the calendar must hold. Day zero is none.
    fn strict(self, date: Date) -> Scalar<i64> {
        let found = CALENDAR.serial(date.year, date.month, date.day);
        found
            .ok()
            .filter(|day| *day >= self.first.max(1))
            .ok_or_else(invalid)
    }

    /// The date some months away. The end of a month stays one.
    pub(super) fn regular(self, day: i64, months: i32) -> Scalar<i64> {
        let date = self.date(day)?;
        self.strict(date.moved(months, date.last()))
    }

    pub(super) fn ends_month(self, day: i64) -> Scalar<bool> {
        Ok(self.date(day)?.last())
    }

    /// The date some months away, in a row of payments that keeps to month ends or to a day.
    pub(super) fn following(self, day: i64, months: i32, end: bool) -> Scalar<i64> {
        self.strict(self.date(day)?.moved(months, end))
    }

    /// The date some months away. A day that a short month lacks is lost.
    pub(super) fn clipped(self, day: i64, months: i32) -> Scalar<i64> {
        self.strict(self.date(day)?.moved(months, false))
    }

    pub(super) fn years(self, start: i64, end: i64, basis: Basis) -> Scalar<f64> {
        Ok(years(self.date(start)?, self.date(end)?, basis))
    }

    /// Days of a whole period. In months of 30 days the 31st and the end of February count as the 30th.
    pub(super) fn whole(self, start: i64, end: i64, basis: Basis) -> Scalar<f64> {
        if basis != Basis::American30 {
            return self.between(start, end, basis);
        }
        let full = |day: i64| {
            let date = self.date(day)?;
            let day = if date.end_of_february() { 30 } else { date.day };
            Ok(Date { day, ..date })
        };
        Ok(thirty(full(start)?, full(end)?, false))
    }

    /// Whole regular periods between two dates, where a month end moves the start to the end of its month.
    pub(super) fn periods(self, start: i64, end: i64, step: i32) -> Scalar<f64> {
        let (from, to) = (self.date(start)?, self.date(end)?);
        let last = to.last() || to.month != 2 && to.day > 28 && from.last();
        let mut at = from.moved(0, last);
        let mut count = if from < at { 1.0 } else { 0.0 };
        loop {
            at = at.moved(step, last);
            if at >= to {
                return Ok(count);
            }
            count += 1.0;
        }
    }

    /// The part of a year that the first use of an asset covers, for AMORDEGRC and AMORLINC.
    pub(super) fn first_year(self, bought: i64, end: i64, basis: Basis) -> Scalar<f64> {
        if !matches!(basis, Basis::Actual | Basis::Actual365) {
            return Ok(self.between(bought, end, basis)? / self.year(bought, end, basis)?);
        }
        let date = self.date(bought)?;
        // The 29th of February counts as the 28th.
        let counted = |day: i64, date: Date| day - i64::from((date.month, date.day) == (2, 29));
        let size = if basis == Basis::Actual && leap(date.year) {
            366.0
        } else {
            365.0
        };
        Ok((counted(end, self.date(end)?) - counted(bought, date)) as f64 / size)
    }

    pub(super) fn between(self, start: i64, end: i64, basis: Basis) -> Scalar<f64> {
        Ok(match basis {
            Basis::American30 | Basis::European30 => {
                let american = basis == Basis::American30;
                thirty(self.date(start)?, self.date(end)?, american)
            }
            _ => (end - start) as f64,
        })
    }

    /// The length of a year for a span of time. Actual days take a leap year or an average.
    pub(super) fn year(self, start: i64, end: i64, basis: Basis) -> Scalar<f64> {
        match basis {
            Basis::Actual => {}
            Basis::Actual365 => return Ok(365.0),
            _ => return Ok(360.0),
        }
        let (a, b) = (self.date(start)?, self.date(end)?);
        let reaches = (b.month, b.day) > (a.month, a.day);
        if a.year != b.year && (b.year != a.year + 1 || reaches) {
            let days: i32 = (a.year..=b.year).map(|y| 365 + i32::from(leap(y))).sum();
            return Ok(f64::from(days) / f64::from(b.year - a.year + 1));
        }
        let long = if a.year == b.year {
            leap(a.year)
        } else {
            leap(a.year) && (a.month, a.day) <= (2, 29)
                || leap(b.year) && (b.month, b.day) >= (2, 29)
        };
        Ok(if long { 366.0 } else { 365.0 })
    }

    /// How many days too late this function sees every date.
    pub(super) fn late(self) -> i64 {
        self.shift - epoch(self.system)
    }

    /// The same day one year later. The 29th of February becomes the first of March.
    pub(super) fn next_year(self, day: i64) -> Scalar<i64> {
        let date = self.date(day)?;
        let first = CALENDAR.serial(date.year + 1, date.month, 1);
        Ok(first.map_err(|_| invalid())? + i64::from(date.day) - 1)
    }
}

/// The nominal length of an interest period, or its own one in days.
pub(super) fn nominal(basis: Basis, frequency: i32, own: i64) -> f64 {
    match basis {
        Basis::Actual => own as f64,
        Basis::Actual365 => 365.0 / f64::from(frequency),
        _ => 360.0 / f64::from(frequency),
    }
}

pub(super) fn frequency(value: f64) -> Scalar<i32> {
    match value.trunc() {
        1.0 => Ok(1),
        2.0 => Ok(2),
        4.0 => Ok(4),
        _ => Err(invalid()),
    }
}

/// The interest period that holds the settlement, counted back from the maturity.
pub(super) struct Coupon {
    previous: i64,
    next: i64,
    /// The start of the period, also when it lies before the first day of the workbook.
    before: Date,
    due: Date,
    settled: Date,
    settlement: i64,
    /// Payments after the settlement, with the one at maturity.
    pub count: i32,
    pub frequency: i32,
    basis: Basis,
    days: Days,
}

impl Coupon {
    pub(super) fn new(days: Days, span: (i64, i64), often: f64, basis: f64) -> Scalar<Self> {
        let (settlement, maturity) = span;
        if settlement >= maturity {
            return Err(invalid());
        }
        let (frequency, basis) = (frequency(often)?, Basis::new(basis)?);
        let (settled, due) = (days.date(settlement)?, days.date(maturity)?);
        let step = 12 / frequency;
        let months =
            (due.year - settled.year) * 12 + i32::from(due.month) - i32::from(settled.month);
        let at = |count: i32| due.moved(-count * step, due.last());
        let first = days.date(0)?;
        let mut count = (months / step - 1).max(0);
        while at(count) >= first && days.serial(at(count))? > settlement {
            count += 1;
        }
        Ok(Self {
            previous: days.serial(at(count))?,
            next: days.serial(at(count - 1))?,
            before: at(count),
            due,
            settled,
            settlement,
            count,
            frequency,
            basis,
            days,
        })
    }

    /// Refuse a period that began before the calendar.
    pub(super) fn inside(self) -> Scalar<Self> {
        self.since(0)
    }

    fn since(self, first: i64) -> Scalar<Self> {
        if self.before < self.days.date(first)? {
            return Err(invalid());
        }
        Ok(self)
    }

    /// Days of the whole period for the price of a security.
    pub(super) fn size(&self) -> f64 {
        nominal(self.basis, self.frequency, self.next - self.previous)
    }

    /// COUPDAYS looks for its own period. Going back from the maturity, a day that a short month cut stays cut. From the
    /// payment after the settlement it goes back again, where the end of a month stays one.
    fn length(&self) -> f64 {
        if self.basis != Basis::Actual {
            return self.size();
        }
        let step = -12 / self.frequency;
        let mut next = self.due;
        let mut start = next.moved(step, false);
        while start > self.settled {
            next = start;
            start = next.moved(step, false);
        }
        start = next.moved(step, next.last());
        while start > self.settled {
            next = start;
            start = next.moved(step, next.last());
        }
        (next.ordinal() - start.ordinal()) as f64
    }

    /// Days from the start of the period to the settlement.
    pub(super) fn passed(&self) -> Scalar<f64> {
        self.days
            .between(self.previous, self.settlement, self.basis)
    }

    /// Days from the settlement to the next payment and of the whole period, for a last period.
    pub(super) fn last(&self) -> Scalar<(f64, f64)> {
        let rest = self.days.between(self.settlement, self.next, self.basis)?;
        Ok(match self.basis {
            Basis::American30 | Basis::European30 => (rest, self.size()),
            _ => (rest, self.passed()? + rest),
        })
    }

    pub(super) fn years(&self) -> f64 {
        years(self.settled, self.due, self.basis)
    }

    /// Days from the settlement to the next payment.
    fn left(&self) -> Scalar<f64> {
        if self.basis != Basis::American30 {
            return self.days.between(self.settlement, self.next, self.basis);
        }
        // The next payment counts as a month end. The settlement only does so beside the start of its period.
        let (start, settled, next) = (self.before, self.settled, self.days.date(self.next)?);
        let last = if next.end_of_february() {
            30
        } else {
            next.day.min(30)
        };
        let closes = settled.day == 31 && start.day >= 30
            || settled.end_of_february() && start.end_of_february();
        let first = if closes { 30 } else { settled.day };
        let months =
            (next.year - settled.year) * 12 + i32::from(next.month) - i32::from(settled.month);
        Ok(f64::from(months * 30 + i32::from(last) - i32::from(first)))
    }
}

/// COUPDAYBS and the other functions that describe one interest period.
pub(super) fn coupon(name: &str, period: Coupon) -> Scalar<f64> {
    Ok(match name {
        "COUPDAYBS" => period.passed()?,
        "COUPDAYS" => period.length(),
        "COUPDAYSNC" => period.left()?,
        "COUPNCD" => (period.next - period.days.shift) as f64,
        "COUPNUM" => {
            let first = epoch(period.days.system);
            f64::from(period.since(first)?.count)
        }
        "COUPPCD" => (period.previous - period.days.shift) as f64,
        _ => return Err(error("#VALUE!")),
    })
}
