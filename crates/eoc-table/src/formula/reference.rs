//! MS-XLSX §2.2.2 A1 endpoints, qualified names and three-dimensional areas.
mod read;

use std::ops::Range;

use eoc_model::{CellRange, ObjectId};

use super::{
    COLUMNS, ErrorKind, Formula, ROWS, Result, Structured, error, limit, parse, valid_sheet_name,
};
pub(super) use read::{Read, read};

pub fn quote_sheet(sheet: &str) -> String {
    format!("'{}'", sheet.replace('\'', "''"))
}

pub(super) fn name_start(c: char) -> bool {
    c == '_' || c == '\\' || c.is_alphabetic()
}

pub(super) fn name_char(c: char) -> bool {
    name_start(c) || c.is_numeric() || matches!(c, '.' | '?' | '\u{0300}'..='\u{036f}')
}

fn r1c1(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let axis = |n: &str, size| {
        n.is_empty()
            || n.bytes().all(|b| b.is_ascii_digit())
                && n.parse::<u32>().is_ok_and(|v| (1..=size).contains(&v))
    };
    if let Some(tail) = upper.strip_prefix('R') {
        return tail.split_once('C').map_or_else(
            || axis(tail, ROWS),
            |(row, column)| axis(row, ROWS) && axis(column, COLUMNS),
        );
    }
    upper.strip_prefix('C').is_some_and(|tail| {
        tail.split_once('R').map_or_else(
            || axis(tail, COLUMNS),
            |(column, row)| axis(column, COLUMNS) && axis(row, ROWS),
        )
    })
}

pub fn valid_name(name: &str) -> bool {
    name.starts_with(name_start)
        && name.encode_utf16().take(256).count() <= 255
        && name.chars().all(name_char)
        && !name.eq_ignore_ascii_case("TRUE")
        && !name.eq_ignore_ascii_case("FALSE")
        && !r1c1(name)
        && !Endpoint::parse(name).is_some_and(Endpoint::cell)
}

/// Coordinates are zero based. An omitted axis denotes a whole row or column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Endpoint {
    pub row: Option<u32>,
    pub column: Option<u32>,
    pub absolute_row: bool,
    pub absolute_column: bool,
}

impl Endpoint {
    pub(super) fn parse(token: &str) -> Option<Self> {
        let plain = token.strip_prefix('$').unwrap_or(token);
        let count = plain.bytes().take_while(u8::is_ascii_alphabetic).count();
        if count > 3 {
            return None;
        }
        let mut value = 0;
        for b in plain[..count].bytes() {
            value = value * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1);
        }
        if value > COLUMNS {
            return None;
        }
        let column = value.checked_sub(1);
        let digits = if count == 0 { token } else { &plain[count..] };
        let row = if digits.is_empty() && column.is_some() {
            None
        } else {
            let n = digits.strip_prefix('$').unwrap_or(digits);
            if n.len() > 7 || !n.bytes().all(|b| b.is_ascii_digit()) || n.starts_with('0') {
                return None;
            }
            Some(
                n.parse::<u32>()
                    .ok()?
                    .checked_sub(1)
                    .filter(|&r| r < ROWS)?,
            )
        };
        Some(Self {
            row,
            column,
            absolute_row: digits.starts_with('$'),
            absolute_column: column.is_some() && token.starts_with('$'),
        })
    }

    pub(super) fn cell(self) -> bool {
        self.row.is_some() && self.column.is_some()
    }

    pub(super) fn matches(self, other: Self) -> bool {
        self.row.is_some() == other.row.is_some() && self.column.is_some() == other.column.is_some()
    }

    pub(super) fn write(self, out: &mut String) {
        if let Some(column) = self.column {
            if self.absolute_column {
                out.push('$');
            }
            let mut value = column + 1;
            let mut digits = [0; 3];
            let mut count = 0;
            while value != 0 {
                value -= 1;
                digits[count] = b'A' + (value % 26) as u8;
                count += 1;
                value /= 26;
            }
            out.extend(digits[..count].iter().rev().copied().map(char::from));
        }
        if let Some(row) = self.row {
            if self.absolute_row {
                out.push('$');
            }
            out.push_str(&(row + 1).to_string());
        }
    }

    fn shifted(mut self, rows: i64, columns: i64) -> Option<Self> {
        let offset = |at: u32, change: i64, size| {
            u32::try_from(i64::from(at).checked_add(change)?)
                .ok()
                .filter(|&i| i < size)
        };
        if let Some(row) = self.row
            && !self.absolute_row
        {
            self.row = Some(offset(row, rows, ROWS)?);
        }
        if let Some(column) = self.column
            && !self.absolute_column
        {
            self.column = Some(offset(column, columns, COLUMNS)?);
        }
        Some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Cells {
        first: Endpoint,
        last: Option<Endpoint>,
    },
    Name(String),
    Structured(Structured),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub bytes: Range<usize>,
    /// The source prefix, including quotes and excluding '!'.
    pub qualifier: Option<Range<usize>>,
    pub sheet: Option<String>,
    pub end_sheet: Option<String>,
    /// The external locator or package link index, without the bracket delimiters.
    pub workbook: Option<String>,
    pub target: Target,
}

impl Reference {
    pub fn target_bytes(&self) -> Range<usize> {
        self.qualifier
            .as_ref()
            .map_or(self.bytes.start, |r| r.end + 1)..self.bytes.end
    }

    /// Project onto a caller-resolved sheet, without enumerating any cells.
    pub fn range(&self, table: ObjectId) -> Option<CellRange> {
        let Target::Cells { first, last } = self.target else {
            return None;
        };
        let last = last.unwrap_or(first);
        let extent = |a: Option<u32>, b: Option<u32>, length| match (a, b) {
            (None, None) => Some((0, length)),
            (Some(a), Some(b)) if a < length && b < length => Some((a.min(b), a.abs_diff(b) + 1)),
            _ => None,
        };
        let (first_row, row_count) = extent(first.row, last.row, ROWS)?;
        let (first_column, column_count) = extent(first.column, last.column, COLUMNS)?;
        Some(CellRange {
            table,
            first_row,
            first_column,
            row_count,
            column_count,
        })
    }

    /// Resolve only direct areas. External workbooks and named targets require the owner's resolver.
    pub fn jump(&self, current: ObjectId, sheets: &[(ObjectId, &str)]) -> Result<Vec<CellRange>> {
        if self.workbook.is_some() || !matches!(self.target, Target::Cells { .. }) {
            return Err(error(ErrorKind::Unrepresentable, self.bytes.clone()));
        }
        let find = |name: Option<&str>| {
            let mut matches = sheets.iter().enumerate().filter(|(_, (id, sheet))| {
                name.map_or(*id == current, |name| {
                    sheet.to_lowercase() == name.to_lowercase()
                })
            });
            let first = matches.next().map(|(index, _)| index);
            first
                .filter(|_| matches.next().is_none())
                .ok_or_else(|| error(ErrorKind::InvalidSheet, self.bytes.clone()))
        };
        let first = find(self.sheet.as_deref())?;
        let last = self
            .end_sheet
            .as_deref()
            .map(|s| find(Some(s)))
            .transpose()?
            .unwrap_or(first);
        sheets[first.min(last)..=first.max(last)]
            .iter()
            .map(|&(id, _)| {
                self.range(id)
                    .ok_or_else(|| error(ErrorKind::InvalidReference, self.bytes.clone()))
            })
            .collect()
    }
}

pub fn shift(source: &str, rows: i64, columns: i64) -> Result<String> {
    parse(source)?.shifted(rows, columns)
}

pub(super) fn shifted(formula: &Formula, rows: i64, columns: i64) -> Result<String> {
    let source = formula.source();
    let mut out = String::with_capacity(source.len());
    let mut copied = 0;
    for reference in formula.references() {
        let Target::Cells { first, last } = reference.target else {
            continue;
        };
        let a = first.shifted(rows, columns);
        let b = last.and_then(|point| point.shifted(rows, columns));
        if a == Some(first) && b == last {
            continue;
        }
        if let Some(a) = a
            && last.is_some() == b.is_some()
        {
            let area = reference.target_bytes();
            out.push_str(&source[copied..area.start]);
            a.write(&mut out);
            if let Some(b) = b {
                out.push(':');
                b.write(&mut out);
            }
        } else {
            out.push_str(&source[copied..reference.bytes.start]);
            out.push_str("#REF!");
        }
        copied = reference.bytes.end;
    }
    out.push_str(&source[copied..]);
    limit(&out)?;
    Ok(out)
}
