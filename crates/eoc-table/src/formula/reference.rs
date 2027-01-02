//! MS-XLSX §2.2.2 A1 endpoints, qualified names and three-dimensional areas.
mod read;

use std::ops::Range;

use eoc_model::{CellAddress, CellRange, Model, Object, ObjectId, StructuredTable};

use super::{
    COLUMNS, ErrorKind, Formula, Item, ROWS, Result, Structured, error, limit, parse,
    valid_sheet_name,
};
pub(super) use read::{Read, qualified, read};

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
    parameter_name(name) && !r1c1(name)
}

/// Parameters of LET and LAMBDA may also look like an address in R1C1 notation, such as r and c.
pub(crate) fn parameter_name(name: &str) -> bool {
    name.starts_with(name_start)
        && name.encode_utf16().take(256).count() <= 255
        && name.chars().all(name_char)
        && !name.eq_ignore_ascii_case("TRUE")
        && !name.eq_ignore_ascii_case("FALSE")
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

    pub(crate) fn write(self, out: &mut String) {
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
            use std::fmt::Write;
            write!(out, "{}", row + 1).expect("writing into a String");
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

/// What a formula takes from a table column without a row, when it stands in a calculated column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    /// A function reads the whole range.
    Whole,
    /// One value is needed inside such a function, or all of them if the formula is an array.
    Each,
    /// The cell of the own row.
    Own,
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
    pub(crate) taken: Taken,
}

impl Reference {
    pub fn target_bytes(&self) -> Range<usize> {
        self.qualifier
            .as_ref()
            .map_or(self.bytes.start, |r| r.end + 1)..self.bytes.end
    }

    pub(crate) fn structured_source<'a>(
        &self,
        model: &'a Model,
        at: CellAddress,
    ) -> Option<(ObjectId, &'a StructuredTable)> {
        if self.workbook.is_some() || self.end_sheet.is_some() {
            return None;
        }
        let name = match &self.target {
            Target::Name(name) => Some(name.as_str()),
            Target::Structured(s) => s.table.as_deref(),
            Target::Cells { .. } => return None,
        };
        let (sheet, table) = if let Some(name) = name {
            model.structured_table(name)?
        } else {
            let Object::Table(sheet) = model.object(at.table).ok()? else {
                return None;
            };
            (at.table, sheet.structured_at(at.row, at.column)?)
        };
        if self
            .sheet
            .as_ref()
            .is_some_and(|name| model.sheet_by_name(name) != Some(sheet))
        {
            return None;
        }
        Some((sheet, table))
    }

    /// Resolve table names and bracketed column specifiers against the current workbook.
    pub fn structured_range(&self, model: &Model, at: CellAddress) -> Option<CellRange> {
        let (sheet, table) = self.structured_source(model, at)?;
        match &self.target {
            Target::Name(_) => (!table.data_rows().is_empty()).then(|| table.data_range(sheet)),
            Target::Structured(s) => s.area(table, sheet, Some(at), self.taken),
            Target::Cells { .. } => None,
        }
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

impl Structured {
    pub(crate) fn area(
        &self,
        table: &StructuredTable,
        sheet: ObjectId,
        site: Option<CellAddress>,
        taken: Taken,
    ) -> Option<CellRange> {
        use Item::*;
        let data = table.data_rows();
        let current_row = site.map_or(u32::MAX, |p| p.row);
        // §18.5.1.1 uses the corresponding row of a calculated column for implicit selectors.
        let calculated = site
            .filter(|p| p.table == sheet && data.contains(&p.row))
            .filter(|p| table.column_range().contains(&p.column))
            .map(|p| &table.columns[(p.column - table.first_column) as usize])
            .filter(|column| column.calculated.is_some())
            .is_some_and(|column| taken == Taken::Own || taken == Taken::Each && !column.array);
        let rows = match self.items.as_slice() {
            [] if calculated && self.first_column.is_some() => current_row..current_row + 1,
            [] | [Data] => data,
            [All] => table.rows.clone(),
            [Headers] if table.header => table.rows.start..data.start,
            [Totals] if table.totals => data.end..table.rows.end,
            [Headers, Data] if table.header => table.rows.start..data.end,
            [Data, Totals] if table.totals => data.start..table.rows.end,
            [ThisRow] if data.contains(&current_row) => current_row..current_row + 1,
            _ => return None,
        };
        if rows.is_empty() {
            return None;
        }
        let columns = if let Some(first) = self.first_column.as_deref() {
            let a = table.column(first)?;
            let b = if let Some(last) = self.last_column.as_deref() {
                table.column(last)?
            } else {
                a
            };
            a.min(b)..a.max(b) + 1
        } else {
            table.column_range()
        };
        Some(CellRange {
            table: sheet,
            first_row: rows.start,
            row_count: rows.len() as u32,
            first_column: columns.start,
            column_count: columns.len() as u32,
        })
    }
}

pub fn shift(source: &str, rows: i64, columns: i64) -> Result<String> {
    parse(source)?.shifted(rows, columns)
}

/// A formula whose cell went from one place to another while rows became columns. Relative
/// references turn around the cell, and Excel leaves every reference with a fixed part as it is.
pub fn transpose(source: &str, from: (u32, u32), to: (u32, u32)) -> Result<String> {
    let formula = parse(source)?;
    let mut out = String::with_capacity(source.len());
    let mut copied = 0;
    for reference in formula.references() {
        let Target::Cells { first, last } = reference.target else {
            continue;
        };
        let end = last.unwrap_or(first);
        let fixed = |point: Endpoint| point.absolute_row || point.absolute_column;
        if fixed(first) || fixed(end) {
            continue;
        }
        if let Some(text) = turned(first, last, from, to) {
            out.push_str(&source[copied..reference.target_bytes().start]);
            out.push_str(&text);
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

fn turned(
    first: Endpoint,
    last: Option<Endpoint>,
    from: (u32, u32),
    to: (u32, u32),
) -> Option<String> {
    let end = last.unwrap_or(first);
    // The place on one axis comes from the distance on the other.
    let turn = |a: Option<u32>, b: Option<u32>, old: u32, new: u32, length: u32, size: u32| {
        let (low, high) = match (a, b) {
            (Some(a), Some(b)) => (a.min(b), a.max(b)),
            _ => (0, length - 1),
        };
        let place = |at: u32| i64::from(new) + i64::from(at) - i64::from(old);
        let whole = a.is_none() || b.is_none();
        let high = if whole {
            i64::from(size) - 1
        } else {
            place(high)
        };
        let valid = |at: i64| u32::try_from(at).ok().filter(|&at| at < size);
        Some((valid(place(low))?, valid(high)?, whole))
    };
    let (top, bottom, cut_rows) = turn(first.column, end.column, from.1, to.0, COLUMNS, ROWS)?;
    let (left, right, cut_columns) = turn(first.row, end.row, from.0, to.1, ROWS, COLUMNS)?;
    let corner = |row, column| Endpoint {
        row,
        column,
        // What is left of a whole line keeps its end in place from now on.
        absolute_row: cut_rows && row.is_some(),
        absolute_column: cut_columns && column.is_some(),
    };
    let (rows, columns) = (
        !(cut_rows && top == 0 && bottom == ROWS - 1),
        !(cut_columns && left == 0 && right == COLUMNS - 1),
    );
    let mut out = String::new();
    corner(rows.then_some(top), columns.then_some(left)).write(&mut out);
    if last.is_some() {
        out.push(':');
        corner(rows.then_some(bottom), columns.then_some(right)).write(&mut out);
    }
    Some(out)
}

pub(super) fn shifted(formula: &Formula, rows: i64, columns: i64) -> Result<String> {
    let mut out = String::with_capacity(formula.source().len());
    write_shifted(formula, rows, columns, &mut out);
    limit(&out)?;
    Ok(out)
}

fn write_shifted(formula: &Formula, rows: i64, columns: i64, out: &mut String) -> bool {
    let source = formula.source();
    let mut valid = true;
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
            a.write(out);
            if let Some(b) = b {
                out.push(':');
                b.write(out);
            }
        } else {
            // Excel keeps the name of the sheet that a formula names.
            out.push_str(&source[copied..reference.target_bytes().start]);
            valid = false;
            out.push_str("#REF!");
        }
        copied = reference.bytes.end;
    }
    out.push_str(&source[copied..]);
    valid
}

impl Formula {
    pub(crate) fn filled(
        &self,
        source: &str,
        row_delta: i64,
        column_delta: i64,
        scratch: &mut String,
    ) -> Option<Self> {
        if self.source() == source {
            return Some(Self {
                code: self.code.clone(),
                offset: (0, 0),
            });
        }
        let rows = self.offset.0 + row_delta;
        let columns = self.offset.1 + column_delta;
        scratch.clear();
        if !write_shifted(self, rows, columns, scratch)
            || scratch != source
            || limit(source).is_err()
        {
            return None;
        }
        Some(Self {
            code: self.code.clone(),
            offset: (rows, columns),
        })
    }

    /// Whether every reference stays on the sheet when the formula moves down by the given rows.
    pub(crate) fn fits(&self, rows: i64) -> bool {
        self.references().iter().all(|reference| {
            let Target::Cells { first, last } = reference.target else {
                return true;
            };
            let fits = |point: Endpoint| point.shifted(rows, 0).is_some();
            fits(first) && last.is_none_or(fits)
        })
    }

    /// The same program in a row further down. The caller has checked that the source there matches.
    pub(crate) fn moved(&self, rows: i64) -> Self {
        Self {
            code: self.code.clone(),
            offset: (self.offset.0 + rows, self.offset.1),
        }
    }

    /// Whether filling this formula down by the given rows writes exactly this source.
    pub(crate) fn fills(&self, source: &str, rows: i64, scratch: &mut String) -> bool {
        scratch.clear();
        write_shifted(self, self.offset.0 + rows, self.offset.1, scratch)
            && scratch == source
            && (source.len() <= super::MAX_UNITS || limit(source).is_ok())
    }

    pub(crate) fn bound_reference(&self, index: usize) -> std::borrow::Cow<'_, Reference> {
        use std::borrow::Cow;
        let template = &self.references()[index];
        let (rows, cols) = self.offset;
        if (rows, cols) == (0, 0) {
            return Cow::Borrowed(template);
        }
        let Target::Cells { first, last } = template.target else {
            return Cow::Borrowed(template);
        };
        let shift = |point: Endpoint| point.shifted(rows, cols).expect("validated fill offset");
        let mut bound = template.clone();
        bound.target = Target::Cells {
            first: shift(first),
            last: last.map(shift),
        };
        Cow::Owned(bound)
    }
}
