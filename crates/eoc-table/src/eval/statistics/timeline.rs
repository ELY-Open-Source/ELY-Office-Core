//! The arguments of FORECAST.ETS and its kin: a series over time and what to do with its gaps.
use super::smoothing::Smoothing;
use super::{Engine, EvalError, Operand, Result, Scalar, Value, error, number, numeric};
use crate::format::DateSystem;
use std::collections::BTreeMap;

const MOST_MISSING: f64 = 0.3;
/// The hours of a leap year.
const LONGEST: f64 = 8784.0;

/// Whole months between two points, and the day of the month they fall on.
struct Calendar {
    months: i64,
    day: i64,
}

struct Series {
    values: Vec<f64>,
    step: f64,
    first: f64,
    last: f64,
    calendar: Option<Calendar>,
}

fn out_of_range() -> Value {
    error("#NUM!")
}

/// The month of a date, counted from the year 0, its day, and whether the month ends there.
fn month(system: DateSystem, serial: f64) -> Option<(i64, i64, bool)> {
    if serial.fract() != 0.0 || serial < 61.0 {
        return None;
    }
    let (year, month, day) = system.date(serial as i64).ok()?;
    let next = system.date(serial as i64 + 1).ok()?;
    let at = i64::from(year) * 12 + i64::from(month) - 1;
    Some((at, i64::from(day), next.2 == 1))
}

/// The distance in whole months when all points fall on the same day of a month.
fn monthly(system: DateSystem, points: &[f64]) -> Option<(Calendar, i64)> {
    let months: Vec<_> = points
        .iter()
        .map(|at| month(system, *at))
        .collect::<Option<_>>()?;
    let same = months.iter().all(|at| at.1 == months[0].1) || months.iter().all(|at| at.2);
    let steps = months.windows(2).map(|pair| pair[1].0 - pair[0].0);
    let least = steps.min().filter(|&least| same && least > 0)?;
    let day = months[months.len() - 1].1;
    Some((Calendar { months: least, day }, months[0].0))
}

/// One value for several at the same time.
fn together(mut values: Vec<f64>, way: i64) -> f64 {
    let count = values.len();
    let sum = values.iter().sum::<f64>();
    values.sort_by(f64::total_cmp);
    match way {
        2 | 3 => count as f64,
        4 => values[count - 1],
        5 => (values[(count - 1) / 2] + values[count / 2]) / 2.0,
        6 => values[0],
        7 => sum,
        _ => sum / count as f64,
    }
}

impl Series {
    /// Nothing when the distances follow no rule that is known here.
    fn new(
        values: &[f64],
        times: &[f64],
        fill: bool,
        way: i64,
        system: DateSystem,
    ) -> Scalar<Option<Self>> {
        if values.len() < 2 {
            return Err(error("#DIV/0!"));
        }
        let mut order: Vec<usize> = (0..times.len()).collect();
        order.sort_by(|&a, &b| times[a].total_cmp(&times[b]));
        let mut points: Vec<f64> = Vec::new();
        let mut groups: Vec<Vec<f64>> = Vec::new();
        for at in order {
            if points.last() != Some(&times[at]) {
                points.push(times[at]);
                groups.push(Vec::new());
            }
            if let Some(group) = groups.last_mut() {
                group.push(values[at]);
            }
        }
        let (first, last) = (points[0], points[points.len() - 1]);
        let steps = points.windows(2).map(|pair| pair[1] - pair[0]);
        let least = steps.fold(f64::INFINITY, f64::min);
        if points.len() < 2 {
            return Err(out_of_range());
        }
        // Two points with empty steps between them follow another rule.
        if points.len() == 2 && !fill {
            return Ok(None);
        }
        let even = |step: f64| -> Option<Vec<usize>> {
            let place = |at: &f64| {
                let place = (at - first) / step;
                ((place - place.round()).abs() <= 1e-6).then(|| place.round() as usize)
            };
            points.iter().map(place).collect()
        };
        let dates = monthly(system, &points);
        let (places, step, calendar) = match dates {
            Some((calendar, start)) if least >= 28.0 => {
                // Excel names these steps by the days of a typical one.
                let step = match calendar.months {
                    1 => 31.0,
                    3 => 90.0,
                    12 => 365.0,
                    _ => return Ok(None),
                };
                let place = |at: &f64| {
                    let (at, ..) = month(system, *at)?;
                    let passed = at - start;
                    (passed % calendar.months == 0).then_some((passed / calendar.months) as usize)
                };
                let places = points.iter().map(place).collect();
                (places, step, Some(calendar))
            }
            _ => (even(least), least, None),
        };
        let Some(places): Option<Vec<usize>> = places else {
            return Ok(None);
        };
        let count = places[places.len() - 1].saturating_add(1);
        if (count - places.len()) as f64 > MOST_MISSING * count as f64 {
            return Err(out_of_range());
        }
        let known: BTreeMap<usize, f64> = places
            .into_iter()
            .zip(groups.into_iter().map(|group| together(group, way)))
            .collect();
        let value = |at: usize| {
            if let Some(value) = known.get(&at) {
                return *value;
            }
            let before = known.range(..at).next_back();
            match (before, known.range(at..).next()) {
                (Some((from, a)), Some((to, b))) if fill => {
                    a + (b - a) * (at - from) as f64 / (to - from) as f64
                }
                _ => 0.0,
            }
        };
        Ok(Some(Self {
            values: (0..count).map(value).collect(),
            step,
            first,
            last,
            calendar,
        }))
    }

    /// How many steps a time lies behind the last point.
    fn steps(&self, time: f64, system: DateSystem) -> Scalar<f64> {
        let Some(calendar) = &self.calendar else {
            return Ok((time - self.last) / self.step);
        };
        let found = month(system, self.last).zip(month(system, time.floor()));
        let ((end, ..), (target, ..)) = found.ok_or_else(out_of_range)?;
        // A day that a month lacks falls into the next one.
        let start = |step: i64| {
            let at = end + step * calendar.months;
            let (year, month) = (at.div_euclid(12), at.rem_euclid(12) + 1);
            let serial = system.serial(year as i32, month as u8, 1);
            let serial = serial.map_err(|_| out_of_range())?;
            Ok::<f64, Value>((serial + calendar.day - 1) as f64)
        };
        let mut step = (target - end).div_euclid(calendar.months);
        if start(step)? > time {
            step -= 1;
        }
        let (from, to) = (start(step)?, start(step + 1)?);
        Ok(step as f64 + (time - from) / (to - from))
    }
}

impl Engine<'_> {
    /// A whole number between two limits. Left out, it has a default.
    fn setting(
        &mut self,
        arg: Option<&Operand>,
        default: i64,
        limits: (f64, f64),
    ) -> Result<Scalar<i64>> {
        let arg = match arg {
            None | Some(Operand::Missing) => return Ok(Ok(default)),
            Some(arg) => self.scalar(arg.clone())?,
        };
        Ok(numeric(&arg, self.culture).and_then(|value| {
            let inside = value.fract() == 0.0 && (limits.0..=limits.1).contains(&value);
            inside.then_some(value as i64).ok_or_else(out_of_range)
        }))
    }

    pub(super) fn smoothed(&mut self, name: &str, mut args: Vec<Operand>) -> Result<Operand> {
        macro_rules! given {
            ($value:expr) => {
                match $value {
                    Ok(value) => value,
                    Err(value) => return Ok(Operand::Scalar(value)),
                }
            };
        }
        let kind = name.strip_prefix("FORECAST.ETS").unwrap_or_default();
        let culture = self.culture;
        let target = if matches!(kind, "" | ".CONFINT") {
            let target = self.scalar(args.remove(0))?;
            Some(given!(numeric(&target, culture)))
        } else {
            None
        };
        if matches!(args[0], Operand::Missing) {
            return Ok(Operand::error("#VALUE!"));
        }
        let times = args.remove(1);
        let pairs = self.paired(args.remove(0), times)?;
        let (values, times) = given!(pairs);
        // Every setting is converted before one is checked.
        for arg in args.iter().filter(|arg| !matches!(arg, Operand::Missing)) {
            let value = self.scalar(arg.clone())?;
            given!(numeric(&value, culture));
        }
        let mut args = args.iter();
        let statistic = match kind {
            ".STAT" => given!(self.setting(args.next(), 0, (1.0, 8.0))?),
            _ => 0,
        };
        let level = match kind {
            ".CONFINT" => match args.next() {
                None | Some(Operand::Missing) => 0.95,
                Some(level) => {
                    let level = self.scalar(level.clone())?;
                    given!(numeric(&level, culture))
                }
            },
            _ => 0.0,
        };
        let period = given!(self.setting(args.next(), 1, (0.0, LONGEST))?);
        let fill = given!(self.setting(args.next(), 1, (0.0, 1.0))?) == 1;
        let way = given!(self.setting(args.next(), 1, (1.0, 7.0))?);
        if kind == ".STAT" && statistic == 0 || !(0.0..1.0).contains(&level) {
            return Ok(Operand::Scalar(out_of_range()));
        }
        let unknown = || Err(EvalError::Unsupported(name.to_owned()));
        let Some(series) = given!(Series::new(&values, &times, fill, way, culture.system)) else {
            return unknown();
        };
        if target.is_some_and(|target| target < series.first) {
            return Ok(Operand::Scalar(out_of_range()));
        }
        if statistic == 8 {
            return Ok(Operand::Scalar(number(series.step)));
        }
        // How Excel finds a season by itself is not known yet.
        if period == 1 {
            return unknown();
        }
        let count = series.values.len();
        self.steps(count.saturating_mul(60))?;
        let period = usize::try_from(period).unwrap_or(usize::MAX);
        let seasonal = count >= 5 && period <= count / 2;
        let steps = match target {
            Some(target) => given!(series.steps(target, culture.system)),
            None => 0.0,
        };
        let model = Smoothing::new(series.values, if seasonal { period } else { 0 });
        if kind == ".STAT" {
            return match model.statistics()[statistic as usize - 1] {
                Some(value) => Ok(Operand::Scalar(number(value))),
                None => unknown(),
            };
        }
        if kind == ".CONFINT" && (steps == 0.0 || steps <= -1.0) {
            return Ok(Operand::Scalar(out_of_range()));
        }
        self.steps(steps.abs().min(1e9) as usize)?;
        let (whole, part) = (steps.floor(), steps - steps.floor());
        // Between two points of a seasonal series Excel does something else.
        if kind.is_empty() && seasonal && steps < 0.0 && part != 0.0 {
            return unknown();
        }
        let between = |at: &dyn Fn(i64) -> Option<f64>| {
            let from = at(whole as i64)?;
            if part == 0.0 {
                return Some(from);
            }
            Some(from + part * (at(whole as i64 + 1)? - from))
        };
        let result = if kind == ".CONFINT" {
            between(&|step| model.spread(step)).map(|spread| model.width(level) * spread.sqrt())
        } else {
            between(&|step| model.forecast(step))
        };
        match result {
            Some(result) => Ok(Operand::Scalar(number(result))),
            None => unknown(),
        }
    }
}
