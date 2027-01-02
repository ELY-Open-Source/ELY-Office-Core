use eoc_model::CellValue;
use eoc_table::format::{DateSystem, Locale, parse_number};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ColumnType {
    #[default]
    Auto,
    Standard,
    Text,
    Number,
    DateMdy,
    DateDmy,
    DateYmd,
    Skip,
}

pub(super) fn identifier(source: &str, locale: Locale) -> bool {
    let source = source.trim();
    let digits = source.strip_prefix(['+', '-']).unwrap_or(source);
    if digits.is_empty() || !digits.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let whole = digits
        .split([locale.decimal(), 'e', 'E', '%'])
        .next()
        .unwrap_or_default();
    let count = whole.bytes().filter(u8::is_ascii_digit).count();
    (source.starts_with('+') || count > 15 || count > 1 && whole.starts_with('0'))
        && digits
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == locale.group() || ch == locale.decimal())
}

fn loses_precision(source: &str) -> bool {
    let mantissa = source.split(['e', 'E']).next().unwrap_or_default();
    mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .skip_while(|&d| d == b'0')
        .skip(15)
        .any(|d| d != b'0')
}

fn date(source: &str, kind: ColumnType) -> Option<i64> {
    let source = source.trim();
    let divider = source.chars().find(|c| !c.is_ascii_digit())?;
    if !matches!(divider, '-' | '/' | '.') {
        return None;
    }
    let mut fields = source.split(divider);
    let a = fields.next()?;
    let b = fields.next()?;
    let c = fields.next()?;
    if fields.next().is_some()
        || [a, b, c]
            .iter()
            .any(|v| v.is_empty() || !v.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let (year, month, day) = match kind {
        ColumnType::DateYmd => (a, b, c),
        ColumnType::DateMdy => (c, a, b),
        ColumnType::DateDmy => (c, b, a),
        _ => return None,
    };
    if year.len() != 4 || month.len() > 2 || day.len() > 2 {
        return None;
    }
    let day = day.parse().ok()?;
    if day == 0 {
        return None;
    }
    DateSystem::Excel1900
        .serial(year.parse().ok()?, month.parse().ok()?, day)
        .ok()
}

/// Excel takes these words in any case, but not with a space beside them.
fn logical(source: &str) -> Option<bool> {
    [true, false]
        .into_iter()
        .find(|&value| source.eq_ignore_ascii_case(eoc_model::logical_text(value)))
}

pub(super) fn parse(
    source: String,
    kind: ColumnType,
    locale: Locale,
) -> Option<(CellValue, Option<&'static str>)> {
    match kind {
        ColumnType::Text => Some((CellValue::Text(source), None)),
        ColumnType::DateDmy | ColumnType::DateMdy | ColumnType::DateYmd => {
            let serial = date(&source, kind)?;
            Some((CellValue::Number(serial as f64), Some("yyyy-mm-dd")))
        }
        ColumnType::Standard | ColumnType::Number => {
            if kind == ColumnType::Standard
                && let Some(value) = logical(&source)
            {
                return Some((CellValue::Boolean(value), None));
            }
            if kind == ColumnType::Standard
                && (source.trim() != source
                    || identifier(&source, locale)
                    || source.starts_with(['=', '@', '+']))
            {
                return Some((CellValue::Text(source), None));
            }
            match parse_number(&source, locale) {
                Ok(_) if loses_precision(&source) => {
                    (kind == ColumnType::Standard).then_some((CellValue::Text(source), None))
                }
                Ok(value) => Some((
                    CellValue::Number(value),
                    source.trim_end().ends_with('%').then_some("0.00%"),
                )),
                Err(_) if kind == ColumnType::Standard => Some((CellValue::Text(source), None)),
                Err(_) => None,
            }
        }
        ColumnType::Skip | ColumnType::Auto => None,
    }
}
