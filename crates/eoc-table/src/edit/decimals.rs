//! More and fewer decimal places, as the two buttons of Excel 16.0.20625 change a number format.
use std::ops::Range;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, EditTarget, ModelError, Object,
    Snapshot,
};

use super::error;
use crate::workbook::table;

const GENERAL: &str = "General";

/// The General format has no places of its own, so the shown number gives them.
fn general(shown: &str, more: bool) -> String {
    let number = shown.strip_prefix('-').unwrap_or(shown);
    // A column that is too narrow shows number signs, which count as a power of ten.
    let (digits, power) = match number.split_once('E') {
        Some((digits, _)) => (digits, true),
        None => (number, number.starts_with('#')),
    };
    let places = digits.split_once('.').map_or(0, |(_, places)| places.len());
    let places = match (more, places) {
        (true, places) => places + 1,
        (false, 0) => return GENERAL.to_owned(),
        (false, places) => places - 1,
    };
    let point = if places > 0 { "." } else { "" };
    let power = if power { "E+00" } else { "" };
    format!("0{point}{}{power}", "0".repeat(places))
}

fn is_place(c: char) -> bool {
    matches!(c, '0' | '#' | '?')
}

/// The characters that format a number, without texts, escapes, fillers and brackets, and the ends of
/// the sections.
fn plain(code: &str) -> (Vec<(usize, char)>, Vec<usize>) {
    let (mut plain, mut ends) = (Vec::new(), Vec::new());
    let mut all = code.char_indices();
    while let Some((at, c)) = all.next() {
        match c {
            '"' => while all.next().is_some_and(|(_, c)| c != '"') {},
            '[' => {
                let rest = code[at + 1..].split(']').next().unwrap_or_default();
                // Hours, minutes or seconds of a duration.
                if !rest.is_empty() && rest.chars().all(|c| "hmsHMS".contains(c)) {
                    plain.push((at, 'h'));
                }
                while all.next().is_some_and(|(_, c)| c != ']') {}
            }
            '\\' | '_' | '*' => {
                all.next();
            }
            ';' => ends.push(at),
            _ => plain.push((at, c)),
        }
    }
    ends.push(code.len());
    (plain, ends)
}

/// The letters of a number format in lower case, without texts, escapes and brackets. A duration counts
/// as an hour.
pub(crate) fn format_letters(code: &str) -> String {
    let all = plain(code).0.into_iter();
    all.map(|(_, c)| c.to_ascii_lowercase()).collect()
}

/// Where a section gets another place and with which text, or which of its characters go.
fn change(plain: &[(usize, char)], third: bool, more: bool) -> Option<(Range<usize>, String)> {
    let text: String = plain.iter().map(|(_, c)| *c).collect();
    let dated = text.contains(|c: char| "yYmMdDhHsS/".contains(c));
    if dated || text.to_ascii_uppercase().contains("GENERAL") {
        return None;
    }
    // How many characters follow each other in the code itself from here on.
    let joined = |start: usize, test: &dyn Fn(char) -> bool| {
        let rest = plain[start..].iter().enumerate();
        rest.take_while(|(n, (at, c))| *at == plain[start].0 + n && test(*c))
            .count()
    };
    let place = |at: usize| plain.get(at).is_some_and(|(_, c)| is_place(*c));
    let next_to = |a: usize, b: usize| plain[b].0 == plain[a].0 + 1;
    let first = plain.iter().position(|(_, c)| is_place(*c))?;
    let run = joined(first, &|c| is_place(c) || c == ',');
    let run = first + (1..=run).rev().find(|n| place(first + n - 1))?;
    if third && plain[first..run].iter().all(|(_, c)| *c == '?') {
        return None;
    }
    let leading = first > 0 && plain[first - 1].1 == '.' && next_to(first - 1, first);
    let pointed =
        place(run + 1) && plain[run].1 == '.' && next_to(run - 1, run) && next_to(run, run + 1);
    let decimals = if leading {
        first
    } else if pointed {
        run + 1
    } else {
        let end = plain[run - 1].0 + 1;
        // Excel only looks at the first digits. It repeats the last one when a point comes later.
        let later =
            (run..plain.len()).any(|at| plain[at].1 == '.' && place(at + 1) && next_to(at, at + 1));
        let added = if later {
            plain[run - 1].1.to_string()
        } else {
            ".0".to_owned()
        };
        return more.then_some((end..end, added));
    };
    let end = decimals + joined(decimals, &|c| is_place(c) || c == '.');
    let (last, c) = plain[end - 1];
    if more {
        return Some((last + 1..last + 1, c.to_string()));
    }
    if end - decimals > 1 {
        return Some((last..last + 1, String::new()));
    }
    let exponent = plain.iter().position(|(_, c)| matches!(c, 'E' | 'e'));
    let others = (end..exponent.unwrap_or(plain.len())).any(place);
    match (leading, others) {
        (true, _) => None,
        (false, true) => Some((last..last + 1, String::new())),
        // The point goes with its only place.
        (false, false) => Some((last - 1..last + 1, String::new())),
    }
}

/// The format with one decimal place more or less. `number` is the shown text of a cell that holds a
/// number. A format without places, such as a date, stays as it is.
pub fn decimal_places(code: &str, number: Option<&str>, more: bool) -> String {
    if code.eq_ignore_ascii_case(GENERAL) {
        return number.map_or_else(|| code.to_owned(), |shown| general(shown, more));
    }
    let (plain, ends) = plain(code);
    let mut out = code.to_owned();
    let mut start = 0;
    let mut changes = Vec::new();
    for (section, &end) in ends.iter().enumerate() {
        let from = plain.partition_point(|(at, _)| *at < start);
        let to = plain.partition_point(|(at, _)| *at < end);
        changes.extend(change(&plain[from..to], section >= 2, more));
        start = end;
    }
    for (range, text) in changes.into_iter().rev() {
        out.replace_range(range, &text);
    }
    out
}

/// Gives every cell of the range the format of the active cell with one decimal place more or less.
/// `shown` is the text that a view shows in the active cell. Without it the column counts as wide.
pub fn change_decimals(
    doc: &Document,
    source: &Snapshot,
    range: CellRange,
    active: CellAddress,
    more: bool,
    shown: Option<&str>,
) -> Result<Snapshot, ModelError> {
    let sheet = table(source.model(), active.table)?;
    if !range.fits(sheet) || range.table != active.table {
        return Err(ModelError::InvalidRange(range));
    }
    let code = sheet
        .number_format(active.row, active.column)
        .unwrap_or(GENERAL);
    let number = match source.shown_result(active) {
        Some(value) => matches!(value, CalculatedValue::Number(_)),
        None => matches!(sheet.value(active.row, active.column), CellValue::Number(_)),
    };
    let own = match shown {
        Some(shown) => shown.to_owned(),
        None => crate::grid::shown_text(source, active)?,
    };
    let new = decimal_places(code, number.then_some(&*own), more);
    source
        .model()
        .check_edit_target(EditTarget::Object(range.table))?;
    if new == code {
        return doc.checked_snapshot(source.version());
    }
    doc.edit(source.version(), |tx| {
        let mut next = table(tx.model(), range.table)?.clone();
        let rows = range.first_row..range.first_row + range.row_count;
        let columns = range.first_column..range.first_column + range.column_count;
        let inside = |(row, column): &(u32, u32)| rows.contains(row) && columns.contains(column);
        let cells: Vec<_> = next
            .number_formats()
            .map(|(at, _)| at)
            .filter(inside)
            .collect();
        for (row, column) in cells {
            next.set_number_format(row, column, Some(new.clone()))
                .map_err(error)?;
        }
        next.grid_mut()
            .set_number_format(rows.clone(), columns.clone(), Some(&new))
            .map_err(error)?;
        tx.replace(range.table, Object::Table(next))
    })
}
