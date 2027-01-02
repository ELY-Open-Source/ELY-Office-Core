//! The series that the fill handle writes, as Excel 16.0.20625 continues them.
use eoc_model::format::DateSystem;
use eoc_model::{CellAddress, CellRange, CellValue, ModelError, Object, Table, Transaction};

use super::error;
use super::paste::copy_style;
use crate::edit;
use crate::workbook::{is_protected, table, takes_formats};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_SHORT: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const DAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/// The lists of an English Excel. Only May is in two of them.
const LISTS: [&[&str]; 4] = [&MONTHS, &MONTHS_SHORT, &DAYS, &DAYS_SHORT];

const HOUR: f64 = 1. / 24.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Letters {
    Listed,
    Upper,
    Lower,
}

/// How the number in a text is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Style {
    Plain,
    Ordinal,
    /// Counts from 1 to 4 and starts again.
    Quarter,
    OrdinalQuarter,
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Blank,
    Number(f64),
    Day {
        value: f64,
        monthly: bool,
    },
    Time(f64),
    Counted {
        before: String,
        number: i64,
        /// Leading zeros keep this many digits.
        width: usize,
        after: String,
        style: Style,
    },
    Named {
        /// None for May.
        list: Option<usize>,
        place: usize,
        letters: Letters,
    },
    /// Only repeated.
    Other,
}

fn named(text: &str) -> Option<Part> {
    let word = text.strip_suffix('.').unwrap_or(text);
    let find = |list: usize| {
        let mut all = LISTS[list].iter();
        all.position(|name| name.eq_ignore_ascii_case(word))
    };
    let found: Vec<_> = (0..LISTS.len())
        .filter_map(|list| Some((list, find(list)?)))
        .collect();
    let &(list, place) = found.first()?;
    let mut letters = word.chars();
    let (first, second) = (letters.next()?, letters.next()?);
    Some(Part::Named {
        list: (found.len() == 1).then_some(list),
        place,
        letters: if first.is_ascii_lowercase() {
            Letters::Lower
        } else if second.is_ascii_uppercase() {
            Letters::Upper
        } else {
            Letters::Listed
        },
    })
}

fn suffix(number: i64) -> &'static str {
    match (number % 100, number % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    }
}

/// Excel counts with 32 bits. A text with a larger number is only repeated.
fn counter(digits: &str) -> Option<i64> {
    digits.parse::<u32>().ok().map(i64::from)
}

fn quarter(text: &str) -> Option<Part> {
    let lower = text.to_ascii_lowercase();
    let (word, number) = lower.split_at_checked(lower.len().checked_sub(1)?)?;
    let single = |digit: &str| digit.parse::<i64>().ok().filter(|n| (1..=4).contains(n));
    if let Some(number) = single(number)
        && matches!(word.trim_end_matches(' '), "q" | "qtr" | "qtr." | "quarter")
    {
        return Some(Part::Counted {
            before: text[..word.len()].to_owned(),
            number,
            width: 1,
            after: String::new(),
            style: Style::Quarter,
        });
    }
    let number = single(lower.get(..1)?)?;
    let valid = lower.get(1..)? == format!("{} quarter", suffix(number));
    valid.then(|| Part::Counted {
        before: String::new(),
        number,
        width: 0,
        after: text[3..].to_owned(),
        style: Style::OrdinalQuarter,
    })
}

fn counted(text: &str) -> Option<Part> {
    let digits = |c: char| c.is_ascii_digit();
    let start = text.len() - text.trim_start_matches(digits).len();
    let (number, rest) = text.split_at(start);
    if let Some(value) = counter(number) {
        let ordinal = rest
            .get(..2)
            .is_some_and(|s| s.eq_ignore_ascii_case(suffix(value)));
        let after = if ordinal { &rest[2..] } else { rest };
        if after.starts_with(' ') || ordinal && after.is_empty() {
            return Some(Part::Counted {
                before: String::new(),
                number: value,
                width: 0,
                after: after.to_owned(),
                style: if ordinal {
                    Style::Ordinal
                } else {
                    Style::Plain
                },
            });
        }
    }
    let (before, number) = text.split_at(text.trim_end_matches(digits).len());
    Some(Part::Counted {
        before: before.to_owned(),
        number: counter(number)?,
        width: if number.starts_with('0') {
            number.len()
        } else {
            0
        },
        after: String::new(),
        style: Style::Plain,
    })
}

fn part(value: CellValue, code: Option<&str>) -> Part {
    match value {
        CellValue::Blank => Part::Blank,
        CellValue::Number(value) => {
            let code = code.unwrap_or("General");
            let has = |letters: &[char]| edit::format_letters(code).contains(letters);
            if has(&['y', 'd']) || has(&['m']) && !has(&['h', 's']) {
                let monthly = code.eq_ignore_ascii_case("mmm-yy");
                Part::Day { value, monthly }
            } else if has(&['h', 's', 'm']) {
                Part::Time(value)
            } else {
                Part::Number(value)
            }
        }
        CellValue::Text(text) => {
            let text = text.trim_end();
            let found = named(text).or_else(|| quarter(text));
            found.or_else(|| counted(text)).unwrap_or(Part::Other)
        }
        _ => Part::Other,
    }
}

/// Whether the second cell continues the series of the first one.
fn joins(a: &Part, b: &Part) -> bool {
    match (a, b) {
        (Part::Number(_), Part::Number(_))
        | (Part::Day { .. }, Part::Day { .. })
        | (Part::Time(_), Part::Time(_)) => true,
        (
            Part::Counted {
                before,
                after,
                style,
                ..
            },
            Part::Counted {
                before: other,
                after: rest,
                style: same,
                ..
            },
        ) => before == other && after == rest && style == same,
        (Part::Named { list: a, .. }, Part::Named { list: b, .. }) => {
            let year = |list: &Option<usize>| list.is_none_or(|list| list < 2);
            a == b || (a.is_none() || b.is_none()) && year(a) && year(b)
        }
        _ => false,
    }
}

/// What a series writes at a place, counted from its first cell. Places before it are negative.
#[derive(Clone, Debug)]
enum Law {
    Line {
        first: f64,
        step: f64,
    },
    Day {
        first: f64,
        step: f64,
    },
    Time {
        first: f64,
        step: f64,
    },
    Months {
        month: i64,
        /// None for the last day of each month.
        day: Option<u8>,
        time: f64,
        step: i64,
    },
    Count {
        part: Part,
        step: i64,
    },
    List {
        list: usize,
        place: i64,
        letters: Letters,
        step: i64,
    },
}

/// 15 digits, without the rest that sums leave beside zero.
fn tidy(value: f64, scale: f64) -> f64 {
    if value.abs() < scale.abs() * 1e-14 {
        return 0.;
    }
    format!("{value:.14e}").parse().unwrap_or(value)
}

fn constant<T: Copy>(
    values: &[T],
    difference: impl Fn(T, T) -> T,
    same: impl Fn(T, T) -> bool,
) -> Option<T> {
    let steps: Vec<_> = values
        .windows(2)
        .map(|pair| difference(pair[1], pair[0]))
        .collect();
    let &first = steps.first()?;
    steps.iter().all(|&step| same(step, first)).then_some(first)
}

fn months_between(days: &[(i64, u8, u8)]) -> Option<(i64, Option<u8>)> {
    let months: Vec<_> = days.iter().map(|day| day.0).collect();
    let step = constant(&months, |a, b| a - b, |a, b| a == b).filter(|step| *step != 0)?;
    if days.iter().all(|(_, day, last)| day == last) {
        return Some((step, None));
    }
    let day = days[0].1;
    days.iter()
        .all(|other| other.1 == day)
        .then_some((step, Some(day)))
}

fn last_day(system: DateSystem, month: i64) -> Option<u8> {
    let year = i32::try_from(month.div_euclid(12)).ok()?;
    let number = u8::try_from(month.rem_euclid(12) + 1).ok()?;
    (28..=31).rev().find(|&day| {
        let serial = system.serial(year, number, day);
        serial.is_ok_and(|serial| system.date(serial).is_ok_and(|date| date.2 == day))
    })
}

impl Law {
    /// A series needs steps of equal size, except for plain numbers, which follow their trend.
    fn new(parts: &[&Part], alone: bool, system: DateSystem) -> Option<Self> {
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        match parts[0] {
            Part::Number(first) => {
                let values: Vec<_> = parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Number(value) => Some(*value),
                        _ => None,
                    })
                    .collect();
                let count = values.len() as f64;
                if values.len() == 1 {
                    return (!alone).then_some(Self::Line {
                        first: *first,
                        step: 1.,
                    });
                }
                if let [first, second] = values[..] {
                    let step = second - first;
                    return Some(Self::Line { first, step });
                }
                let (middle, mean) = ((count - 1.) / 2., values.iter().sum::<f64>() / count);
                let (mut above, mut below) = (0., 0.);
                for (at, value) in values.iter().enumerate() {
                    let distance = at as f64 - middle;
                    above += distance * (value - mean);
                    below += distance * distance;
                }
                let step = above / below;
                Some(Self::Line {
                    first: mean - step * middle,
                    step,
                })
            }
            Part::Day { value, monthly } => {
                let values: Vec<_> = parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Day { value, .. } => Some(*value),
                        _ => None,
                    })
                    .collect();
                let days: Option<Vec<_>> = values
                    .iter()
                    .map(|value| {
                        let (year, month, day) = system.date(value.floor() as i64).ok()?;
                        let month = i64::from(year) * 12 + i64::from(month) - 1;
                        Some((month, day, last_day(system, month)?))
                    })
                    .collect();
                let single = values.len() == 1;
                let months = days.and_then(|days| {
                    let found = if single {
                        let (_, day, last) = days[0];
                        monthly.then_some((1, (day != last).then_some(day)))
                    } else {
                        months_between(&days)
                    };
                    found.map(|(step, day)| (days[0].0, step, day))
                });
                if let Some((month, step, day)) = months {
                    return Some(Self::Months {
                        month,
                        day,
                        time: value - value.floor(),
                        step,
                    });
                }
                let step = if single {
                    1.
                } else {
                    constant(&values, |a, b| a - b, close)?
                };
                Some(Self::Day {
                    first: *value,
                    step,
                })
            }
            Part::Time(first) => {
                let values: Vec<_> = parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Time(value) => Some(value - value.floor()),
                        _ => None,
                    })
                    .collect();
                let step = if values.len() == 1 {
                    HOUR
                } else {
                    constant(&values, |a, b| a - b, close)?
                };
                Some(Self::Time {
                    first: *first,
                    step,
                })
            }
            part @ Part::Counted { style, .. } => {
                let values: Vec<_> = parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Counted { number, .. } => Some(*number),
                        _ => None,
                    })
                    .collect();
                let round = matches!(style, Style::Quarter | Style::OrdinalQuarter);
                let same = |a: i64, b: i64| a == b || round && (a - b) % 4 == 0;
                let step = if values.len() == 1 {
                    1
                } else {
                    constant(&values, |a, b| a - b, same)?
                };
                Some(Self::Count {
                    part: part.clone(),
                    step,
                })
            }
            Part::Named { place, letters, .. } => {
                let mut list = None;
                let mut places = Vec::new();
                for part in parts {
                    if let Part::Named {
                        list: own, place, ..
                    } = part
                    {
                        list = list.or(*own);
                        places.push(*place as i64);
                    }
                }
                let list = list.unwrap_or(0);
                let length = LISTS[list].len() as i64;
                let step = if places.len() == 1 {
                    1
                } else {
                    constant(&places, |a, b| a - b, |a, b| (a - b) % length == 0)?
                };
                Some(Self::List {
                    list,
                    place: *place as i64,
                    letters: *letters,
                    step,
                })
            }
            Part::Blank | Part::Other => None,
        }
    }

    fn at(&self, place: i64, system: DateSystem) -> Result<CellValue, ModelError> {
        let failed = |_| ModelError::InvalidLocation;
        let along = |first: f64, step: f64| {
            let way = step * place as f64;
            tidy(first + way, first.abs() + way.abs())
        };
        Ok(match self {
            Self::Line { first, step } => CellValue::Number(along(*first, *step)),
            // Before its calendar Excel writes 1, and a time starts again at midnight.
            Self::Day { first, step } => {
                let value = along(*first, *step);
                CellValue::Number(if value < 0. { 1. } else { value })
            }
            Self::Time { first, step } => {
                let value = along(*first, *step);
                CellValue::Number(if value < 0. {
                    value.rem_euclid(1.)
                } else {
                    value
                })
            }
            Self::Months {
                month,
                day,
                time,
                step,
            } => {
                let month = month + step * place;
                let last = last_day(system, month).ok_or(ModelError::InvalidLocation)?;
                let year =
                    i32::try_from(month.div_euclid(12)).map_err(|_| ModelError::InvalidLocation)?;
                let number = (month.rem_euclid(12) + 1) as u8;
                let day = day.map_or(last, |day| day.min(last));
                let serial = system.serial(year, number, day).map_err(failed)?;
                CellValue::Number(serial as f64 + time)
            }
            Self::Count { part, step } => {
                let Part::Counted {
                    before,
                    number,
                    width,
                    after,
                    style,
                } = part
                else {
                    return Err(ModelError::InvalidLocation);
                };
                let (value, width) = (number + step * place, *width);
                let round = (value - 1).rem_euclid(4) + 1;
                // Excel counts away from zero on both sides, in 32 bits.
                let plain = value.abs() % (1 << 32);
                CellValue::Text(match style {
                    Style::Plain => format!("{before}{plain:0width$}{after}"),
                    Style::Ordinal => format!("{plain}{}{after}", suffix(plain)),
                    Style::Quarter => format!("{before}{round}"),
                    Style::OrdinalQuarter => format!("{round}{}{after}", suffix(round)),
                })
            }
            Self::List {
                list,
                place: first,
                letters,
                step,
            } => {
                let names = LISTS[*list];
                let name = names[(first + step * place).rem_euclid(names.len() as i64) as usize];
                CellValue::Text(match letters {
                    Letters::Listed => name.to_owned(),
                    Letters::Upper => name.to_uppercase(),
                    Letters::Lower => name.to_lowercase(),
                })
            }
        })
    }
}

/// The series of one row or column of the source: for every cell its law, its place among the cells of
/// the law and how many these are.
fn laws(parts: &[Part], system: DateSystem) -> Vec<Option<(Law, i64, i64)>> {
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut open = false;
    for (at, part) in parts.iter().enumerate() {
        match part {
            // An empty cell does not end a series.
            Part::Blank => {}
            Part::Other => open = false,
            part => {
                match runs.last_mut() {
                    Some(run) if open && run.iter().all(|&own| joins(&parts[own], part)) => {
                        run.push(at);
                    }
                    _ => runs.push(vec![at]),
                }
                open = true;
            }
        }
    }
    let mut all = vec![None; parts.len()];
    for run in runs {
        let cells: Vec<_> = run.iter().map(|&at| &parts[at]).collect();
        if let Some(law) = Law::new(&cells, parts.len() == 1, system) {
            for (place, at) in (0..).zip(&run) {
                all[*at] = Some((law.clone(), place, run.len() as i64));
            }
        }
    }
    all
}

/// Continues the source over `whole`, which adds cells at one of its sides. Numbers, dates, days,
/// months and numbered texts go on as a series. Everything else repeats, with its formats.
pub fn extend(
    tx: &mut Transaction<'_>,
    source: CellRange,
    whole: CellRange,
    cell_limit: usize,
) -> Result<(), ModelError> {
    let wrong = ModelError::InvalidRange(whole);
    let (rows, columns) = (
        (source.first_row, source.row_count),
        (source.first_column, source.column_count),
    );
    let (all_rows, all_columns) = (
        (whole.first_row, whole.row_count),
        (whole.first_column, whole.column_count),
    );
    let down = columns == all_columns;
    let ((first, count), (start, length)) = match (down, rows == all_rows) {
        (true, true) => return Ok(()),
        (true, false) => (rows, all_rows),
        (false, true) => (columns, all_columns),
        (false, false) => return Err(wrong),
    };
    let (end, last) = (first + count, start + length);
    let (before, after) = (first.checked_sub(start), last.checked_sub(end));
    let (Some(before), Some(after)) = (before, after) else {
        return Err(wrong);
    };
    if source.table != whole.table || before > 0 && after > 0 {
        return Err(wrong);
    }
    let strip = |from: u32, size: u32, range: CellRange| {
        if down {
            CellRange {
                first_row: from,
                row_count: size,
                ..range
            }
        } else {
            CellRange {
                first_column: from,
                column_count: size,
                ..range
            }
        }
    };
    let old = table(tx.model(), source.table)?.clone();
    if !source.fits(&old) || !whole.fits(&old) {
        return Err(wrong);
    }
    if after > 0 {
        edit::fill(tx, source, strip(end, after, whole), cell_limit)?;
    } else {
        // Upwards the copies end at the source, so the last one may lack its first cells.
        let rest = before % count;
        if before > rest {
            let area = strip(start + rest, before - rest, whole);
            edit::fill(tx, source, area, cell_limit)?;
        }
        if rest > 0 {
            let tail = strip(end - rest, rest, source);
            edit::fill(tx, tail, strip(start, rest, whole), cell_limit)?;
        }
    }
    let system = tx.model().calculation_settings().date_system;
    let mut next = table(tx.model(), source.table)?.clone();
    let lanes = if down { columns } else { rows };
    let guarded = is_protected(tx.model(), source.table);
    let formats = takes_formats(tx.model(), source.table);
    for lane in lanes.0..lanes.0 + lanes.1 {
        let at = |along: u32| {
            let (row, column) = if down { (along, lane) } else { (lane, along) };
            CellAddress {
                table: source.table,
                row,
                column,
            }
        };
        let parts: Vec<_> = (first..end)
            .map(|along| {
                let CellAddress { row, column, .. } = at(along);
                part(old.value(row, column), old.number_format(row, column))
            })
            .collect();
        let laws = laws(&parts, system);
        for along in (start..first).chain(end..last) {
            let distance = i64::from(along) - i64::from(first);
            let own = distance.rem_euclid(i64::from(count));
            let target = at(along);
            if formats {
                copy_style(&old, &mut next, at(first + own as u32), target, !guarded)?;
            }
            let Some((law, place, size)) = &laws[own as usize] else {
                continue;
            };
            let turn = distance.div_euclid(i64::from(count));
            let value = law.at(turn * size + place, system)?;
            set(tx, &mut next, target, value)?;
        }
    }
    tx.replace(source.table, Object::Table(next))
}

fn set(
    tx: &Transaction<'_>,
    next: &mut Table,
    at: CellAddress,
    value: CellValue,
) -> Result<(), ModelError> {
    next.set_value(at.row, at.column, value).map_err(error)?;
    crate::structured::on_set(tx.model(), at, next)
}
