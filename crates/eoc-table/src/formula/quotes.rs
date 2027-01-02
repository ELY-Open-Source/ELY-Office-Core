//! Sheet names before an exclamation mark, in quotes only where Excel shows them.
mod table;

use super::{COLUMNS, ROWS};

/// Whether a character lies in a part of the table that needs quotes.
fn listed(borders: &[u32], c: char) -> bool {
    !borders
        .partition_point(|&border| border <= u32::from(c))
        .is_multiple_of(2)
}

fn first(c: char) -> bool {
    match c {
        '_' => true,
        _ if c.is_ascii() => c.is_ascii_alphabetic(),
        _ => !listed(&table::FIRST, c),
    }
}

/// Whether a name without quotes may hold this character behind its first one.
pub(super) fn inside(c: char) -> bool {
    match c {
        '_' | '.' => true,
        _ if c.is_ascii() => c.is_ascii_alphanumeric(),
        _ => !listed(&table::INSIDE, c),
    }
}

/// A number from 1 to the limit, and what follows it.
fn index(text: &str, limit: u32) -> Option<&str> {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = text[..text.len() - rest.len()].parse().ok()?;
    (1..=limit).contains(&number).then_some(rest)
}

/// An address such as Q1, also with zeros before its row.
fn cell(name: &str) -> bool {
    let row = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let letters = &name[..name.len() - row.len()];
    let column = letters.bytes().try_fold(0_u32, |column, letter| {
        let digit = u32::from(letter.to_ascii_uppercase() - b'A') + 1;
        column.checked_mul(26)?.checked_add(digit)
    });
    column.is_some_and(|column| (1..=COLUMNS).contains(&column)) && index(row, ROWS) == Some("")
}

/// A beginning such as R, C5 or RC2 in the other notation. Excel lets a point after it pass.
fn numbered(name: &str) -> bool {
    let begins = |text: &str, limit| index(text, limit).is_some_and(|rest| !rest.starts_with('.'));
    let (letter, rest) = name.split_at(name.len().min(1));
    match letter {
        "C" | "c" => rest.is_empty() || begins(rest, COLUMNS),
        "R" | "r" => {
            let column = rest.strip_prefix(['C', 'c']);
            rest.is_empty()
                || begins(rest, ROWS)
                || column.is_some_and(|column| column.is_empty() || begins(column, COLUMNS))
        }
        _ => false,
    }
}

fn bare(name: &str) -> bool {
    name.starts_with(first)
        && name.chars().all(inside)
        && !name.eq_ignore_ascii_case("TRUE")
        && !name.eq_ignore_ascii_case("FALSE")
        && !cell(name)
        && !(name.starts_with(['R', 'r', 'C', 'c']) && numbered(name))
}

/// The name of a sheet before its exclamation mark, also behind a workbook in brackets.
pub fn quote_sheet(sheet: &str) -> String {
    let (book, name) = match sheet
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
    {
        Some((book, name)) => (book, name),
        None => ("", sheet),
    };
    if sheet.is_empty() || book.chars().all(inside) && bare(name) {
        sheet.to_owned()
    } else {
        quoted_sheet(sheet)
    }
}

/// A sheet behind its workbook, as CELL writes it. There, names such as Q1 and TRUE stay without quotes.
pub(crate) fn placed_sheet(book: &str, sheet: &str) -> String {
    let whole = format!("[{book}]{sheet}");
    if sheet.starts_with(first) && book.chars().chain(sheet.chars()).all(inside) {
        whole
    } else {
        quoted_sheet(&whole)
    }
}

/// The form that every syntax reads.
pub fn quoted_sheet(sheet: &str) -> String {
    format!("'{}'", sheet.replace('\'', "''"))
}
