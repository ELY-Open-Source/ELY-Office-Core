//! The number that text stands for in a formula, by the locale's numbers, currency, fractions, dates and times.
use super::decimal::parse_number;
use super::{CodePage, DateSystem, Locale};

/// What the conversion of text depends on besides the text.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Culture {
    pub locale: Locale,
    pub page: CodePage,
    pub system: DateSystem,
    /// The year of a date that names only its month and day.
    pub year: i32,
    /// Lengths and positions count characters, not UTF-16 units.
    pub characters: bool,
}

const LARGEST: f64 = 1e308;
const CENTURY: i32 = 30;

/// None when Excel would answer #VALUE! for arithmetic with this text.
pub fn text_number(text: &str, culture: Culture) -> Option<f64> {
    let text = text.trim_matches(' ');
    if text.is_empty() {
        return None;
    }
    amount(text, culture.locale).or_else(|| moment(text, culture))
}

#[derive(Default)]
struct Marks {
    currency: bool,
    percent: bool,
    minus: bool,
    signed: bool,
    open: bool,
}

fn currency(text: &str, locale: Locale) -> Option<&str> {
    [locale.currency(), "€"]
        .into_iter()
        .find_map(|symbol| text.strip_prefix(symbol))
}

fn trailing_currency(text: &str, locale: Locale) -> Option<&str> {
    let symbol = locale.currency();
    let after = locale.currency_format().ends_with(&format!("{symbol}\""));
    text.strip_suffix('€')
        .or_else(|| text.strip_suffix(symbol).filter(|_| after))
}

fn amount(text: &str, locale: Locale) -> Option<f64> {
    let mut marks = Marks::default();
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(' ');
        if let Some(next) = currency(rest, locale).filter(|_| !marks.currency) {
            marks.currency = true;
            rest = next;
        } else if let Some(next) = rest.strip_prefix('%').filter(|_| !marks.percent) {
            marks.percent = true;
            rest = next;
        } else if let Some(next) = rest.strip_prefix(['+', '-']) {
            if marks.signed || marks.open {
                return None;
            }
            marks.signed = true;
            marks.minus = rest.starts_with('-');
            rest = next;
        } else if let Some(next) = rest.strip_prefix('(') {
            if marks.signed || marks.open {
                return None;
            }
            marks.open = true;
            rest = next;
        } else {
            break;
        }
    }
    let mut closed = false;
    loop {
        rest = rest.trim_end_matches(' ');
        if let Some(next) = rest.strip_suffix('%').filter(|_| !marks.percent) {
            marks.percent = true;
            rest = next;
        } else if let Some(next) = rest.strip_suffix(')').filter(|_| marks.open && !closed) {
            closed = true;
            rest = next;
        } else if let Some(next) = trailing_currency(rest, locale).filter(|_| !marks.currency) {
            marks.currency = true;
            rest = next;
        } else {
            break;
        }
    }
    if marks.open != closed || marks.currency && marks.percent {
        return None;
    }
    let mut number = fraction(rest, locale).or_else(|| plain(rest, locale))?;
    if marks.percent {
        number /= 100.0;
    }
    Some(if marks.minus || marks.open {
        -number
    } else {
        number
    })
}

fn plain(text: &str, locale: Locale) -> Option<f64> {
    if !text.starts_with(|c: char| c.is_ascii_digit() || c == locale.decimal())
        || !text.ends_with(|c: char| c.is_ascii_digit() || c == locale.decimal())
    {
        return None;
    }
    if let Some((_, power)) = text.split_once(['e', 'E'])
        && power
            .trim_start_matches(['+', '-', '0'])
            .parse()
            .unwrap_or(0)
            > 308
    {
        return None;
    }
    parse_number(text, locale).ok().filter(|&n| n < LARGEST)
}

fn digits(text: &str, longest: usize) -> Option<u32> {
    (1..=longest)
        .contains(&text.len())
        .then(|| {
            text.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| text.parse().ok())
        })
        .flatten()
        .flatten()
}

fn fraction(text: &str, locale: Locale) -> Option<f64> {
    let (whole, part) = text.split_once(' ')?;
    let (top, bottom) = part.split_once('/')?;
    let bottom = digits(bottom, 5).filter(|&n| n > 0)?;
    if !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(plain(whole, locale)? + f64::from(digits(top, 5)?) / f64::from(bottom))
}

fn moment(text: &str, culture: Culture) -> Option<f64> {
    if let Some(time) = clock(text, culture.locale) {
        return Some(time);
    }
    if let Some(day) = day(text, culture) {
        return Some(day);
    }
    text.match_indices(' ').find_map(|(at, _)| {
        let (first, second) = (
            text[..at].trim_end_matches(' '),
            text[at..].trim_start_matches(' '),
        );
        let (date, time) = match clock(second, culture.locale) {
            Some(time) => (first, time),
            None => (second, clock(first, culture.locale)?),
        };
        Some(day(date, culture)? + time)
    })
}

fn period(text: &str, locale: Locale) -> (Option<bool>, &str) {
    for (pm, names) in [
        (false, ["AM", "A", locale.period(false)]),
        (true, ["PM", "P", locale.period(true)]),
    ] {
        for name in names {
            if let Some(at) = text.len().checked_sub(name.len())
                && text.get(at..).is_some_and(|s| s.eq_ignore_ascii_case(name))
                && text[..at].ends_with(' ')
            {
                return (Some(pm), text[..at].trim_end_matches(' '));
            }
        }
    }
    (None, text)
}

fn clock(text: &str, locale: Locale) -> Option<f64> {
    let (half, text) = period(text, locale);
    let mut parts: Vec<_> = text.split(':').map(|part| part.trim_matches(' ')).collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    } else if parts.len() == 1 && half.is_none() {
        return None;
    }
    let mut millis = 0;
    if let Some((seconds, rest)) = parts.last()?.split_once(locale.decimal()) {
        if parts.len() == 1 || rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        millis = format!("0.{rest}")
            .parse::<f64>()
            .ok()
            .map(|n| (n * 1000.0).round())? as i64;
        *parts.last_mut()? = seconds;
        // Two fields with a decimal are minutes and seconds.
        if parts.len() == 2 {
            parts.insert(0, "0");
        }
    }
    if parts.len() > 3 {
        return None;
    }
    let mut fields = [0_i64; 3];
    for (field, part) in fields.iter_mut().zip(&parts) {
        *field = i64::from(digits(part, 4)?);
    }
    if let Some(pm) = half {
        if fields[0] > 12 {
            return None;
        }
        fields[0] = fields[0] % 12 + if pm { 12 } else { 0 };
    }
    let seconds = fields[0] * 3600 + fields[1] * 60 + fields[2];
    Some((seconds * 1000 + millis) as f64 / 86_400_000.0)
}

enum Piece<'a> {
    Number(&'a str),
    Word(&'a str),
    Mark(char),
}

fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let length = |test: fn(char) -> bool| rest.find(|c| !test(c)).unwrap_or(rest.len());
        let size = if first.is_ascii_digit() {
            let size = length(|c| c.is_ascii_digit());
            found.push(Piece::Number(&rest[..size]));
            size
        } else if first.is_alphabetic() {
            let size = length(char::is_alphabetic);
            found.push(Piece::Word(&rest[..size]));
            size
        } else {
            found.push(Piece::Mark(first));
            first.len_utf8()
        };
        rest = &rest[size..];
    }
    found
}

fn month_name(word: &str, locale: Locale) -> Option<u8> {
    let word = word.to_lowercase();
    if word.chars().count() < 3 {
        return None;
    }
    (1..=12).find(|&month| {
        [locale, Locale::EnUs]
            .iter()
            .any(|l| l.month(month, 4).to_lowercase().starts_with(&word))
    })
}

fn full_year(text: &str) -> Option<i32> {
    let year = digits(text, 4)? as i32;
    match text.len() {
        1 | 2 if year < CENTURY => Some(2000 + year),
        1 | 2 => Some(1900 + year),
        4 => Some(year),
        _ => None,
    }
}

fn serial(year: i32, month: u32, day: u32, system: DateSystem) -> Option<f64> {
    let day = u8::try_from(day).ok().filter(|&day| day > 0)?;
    let found = system.serial(year, u8::try_from(month).ok()?, day).ok()?;
    let first = match system {
        DateSystem::Excel1900 => 1,
        DateSystem::Excel1904 => 0,
        DateSystem::Odf { .. } => i64::MIN,
    };
    (found >= first).then_some(found as f64)
}

/// Two numbers name a day of the current year, or else a month and a year.
fn month_and(month: u32, other: &str, culture: Culture) -> Option<f64> {
    (other.len() <= 2)
        .then(|| serial(culture.year, month, digits(other, 2)?, culture.system))
        .flatten()
        .or_else(|| serial(full_year(other)?, month, 1, culture.system))
}

fn day(text: &str, culture: Culture) -> Option<f64> {
    use Piece::{Mark, Number, Word};
    let system = culture.system;
    if let Some(found) = ideographic(text, culture) {
        return Some(found);
    }
    let parts = pieces(text);
    let dense: Vec<_> = parts
        .iter()
        .filter(|part| !matches!(part, Mark(' ')))
        .collect();
    let dashed = |c: &char| matches!(c, '/' | '-');
    let day_first = culture.locale.short_date().starts_with('d');
    let dotted = |c: &char| dashed(c) || *c == '.' && culture.locale.short_date().contains('.');
    match dense.as_slice() {
        [Number(a), Mark(x), Number(b), Mark(y), Number(c)] if dotted(x) && dotted(y) => {
            let (year, month, day) = match (a.len(), day_first) {
                (4, _) => (a, b, c),
                (_, true) => (c, b, a),
                (_, false) if culture.locale.short_date().starts_with('y') => (a, b, c),
                (_, false) => (c, a, b),
            };
            return serial(full_year(year)?, digits(month, 2)?, digits(day, 2)?, system);
        }
        [Number(a), Mark(x), Number(b)] if dashed(x) => {
            if day_first && b.len() <= 2 {
                return serial(culture.year, digits(b, 2)?, digits(a, 2)?, system)
                    .or_else(|| month_and(digits(a, 2)?, b, culture));
            }
            return month_and(digits(a, 2)?, b, culture);
        }
        _ => {}
    }
    // A named month allows one separator, or none, between its neighbours.
    let gap = |c: &char| dashed(c) || *c == ' ';
    let named = |word: &str| month_name(word, culture.locale).map(u32::from);
    match parts.as_slice() {
        [Number(d), Word(m)] => month_and(named(m)?, d, culture),
        [Number(d), Mark(x), Word(m)] if gap(x) => month_and(named(m)?, d, culture),
        [Word(m), Number(d)] => month_and(named(m)?, d, culture),
        [Word(m), Mark(x), Number(d)] if gap(x) => month_and(named(m)?, d, culture),
        [Number(d), Word(m), Number(y)] => serial(full_year(y)?, named(m)?, digits(d, 2)?, system),
        [Number(d), Mark(x), Word(m), Mark(z), Number(y)] if gap(x) && gap(z) => {
            serial(full_year(y)?, named(m)?, digits(d, 2)?, system)
        }
        [
            Word(m),
            Mark(' '),
            Number(d),
            Mark(','),
            Mark(' '),
            Number(y),
        ] => serial(full_year(y)?, named(m)?, digits(d, 2)?, system),
        _ => None,
    }
}

fn ideographic(text: &str, culture: Culture) -> Option<f64> {
    if !matches!(
        culture.locale,
        Locale::ZhCn | Locale::ZhTw | Locale::ZhHk | Locale::JaJp
    ) {
        return None;
    }
    let (year, rest) = match text.split_once('年') {
        Some((year, rest)) => (full_year(year)?, rest),
        None => (culture.year, text),
    };
    let (month, day) = rest.strip_suffix('日')?.split_once('月')?;
    serial(year, digits(month, 2)?, digits(day, 2)?, culture.system)
}
