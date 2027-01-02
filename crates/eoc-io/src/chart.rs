mod embedded;
mod word;
pub use word::WordChart;
pub(crate) use word::{BOOK, CHART, workbook};
mod odf;
mod ooxml;
#[cfg(test)]
mod tests;

pub(crate) use embedded::{EmbeddedChart, Embedding, bind, open_embedded};
pub use embedded::{read_embedded, write_embedded};
pub(crate) use odf::{
    Moves, check, listed_or_several, local, on, plain, read_noted, reduce, relocate, rules,
};
pub use odf::{read_odf, write_odf};
pub(crate) use ooxml::{
    CHARTEX, Names, Notes, Styles, Target, namespace, patch, patch_extended, read_bound,
    read_extended,
};
pub use ooxml::{read_ooxml, write_ooxml};

use crate::{Error, Result, sheet};
use eoc_model::{CellRange, ObjectId};
use eoc_table::formula::{quote_sheet, quoted_sheet};

fn binding<'a>(sheets: &[(ObjectId, &'a str)], id: ObjectId, odf: bool) -> Result<&'a str> {
    let mut entries = sheets.iter().filter(|(table, _)| *table == id);
    let &(_, name) = entries.next().ok_or(Error::InvalidRange)?;
    if entries.next().is_some()
        || name.is_empty()
        || name.chars().any(char::is_control)
        || (!odf
            && (name.contains(['[', ']', ':', '?', '*', '/', '\\'])
                || name.encode_utf16().count() > 31))
        || sheets.iter().any(|&(other, label)| {
            other != id && (label == name || (!odf && label.eq_ignore_ascii_case(name)))
        })
    {
        return Err(Error::InvalidRange);
    }
    Ok(name)
}

pub(crate) fn split_sheet(text: &str, odf: bool) -> Result<(String, &str)> {
    let separator = if odf { '.' } else { '!' };
    let text = if odf {
        text.strip_prefix('$').unwrap_or(text)
    } else {
        text
    };
    if let Some(mut rest) = text.strip_prefix('\'') {
        let mut name = String::new();
        loop {
            let (part, tail) = rest.split_once('\'').ok_or(Error::InvalidRange)?;
            name.push_str(part);
            if let Some(more) = tail.strip_prefix('\'') {
                name.push('\'');
                rest = more;
            } else {
                return Ok((
                    name,
                    tail.strip_prefix(separator).ok_or(Error::InvalidRange)?,
                ));
            }
        }
    }
    let (name, coordinates) = text.split_once(separator).ok_or(Error::InvalidRange)?;
    if name.contains(['\'', '!', ':', '#', '$']) || name.chars().any(char::is_whitespace) {
        return Err(Error::InvalidRange);
    }
    Ok((name.into(), coordinates))
}

pub(crate) fn parse_reference(
    text: &str,
    sheets: &[(ObjectId, &str)],
    odf: bool,
) -> Result<CellRange> {
    // Excel writes a worksheet with the name $A without quotes.
    let literal = |label: &str| text.strip_prefix(label)?.strip_prefix('.');
    let whole = sheets
        .iter()
        .filter(|(_, label)| odf && label.starts_with('$'))
        .find_map(|(_, label)| Some(((*label).to_owned(), literal(label)?)));
    let (name, coords) = whole.map_or_else(|| split_sheet(text, odf), Ok)?;
    let &(table, _) = sheets
        .iter()
        .find(|&&(_, label)| label == name || (!odf && label.eq_ignore_ascii_case(&name)))
        .ok_or(Error::InvalidRange)?;
    binding(sheets, table, odf)?;
    let (first, last) = match coords.split_once(':') {
        None => (coords, coords),
        Some((first, tail)) => {
            let end = if odf && tail.starts_with('.') {
                &tail[1..]
            } else if tail.contains(if odf { '.' } else { '!' }) {
                let (other, end) = split_sheet(tail, odf)?;
                if name != other && (odf || !name.eq_ignore_ascii_case(&other)) {
                    return Err(Error::InvalidRange);
                }
                end
            } else {
                tail
            };
            (first, end)
        }
    };
    let single = sheet::region(table, 0..1, 0..1);
    let endpoint = |s| sheet::formula::endpoint(s, single).ok_or(Error::InvalidRange);
    let (rows, cols) = endpoint(first)?;
    let (end_rows, end_cols) = endpoint(last)?;
    if rows.start >= end_rows.end || cols.start >= end_cols.end {
        return Err(Error::InvalidRange);
    }
    Ok(sheet::region(
        table,
        rows.start..end_rows.end,
        cols.start..end_cols.end,
    ))
}

/// The name of a worksheet in a chart of ODF. Excel takes a dollar sign before it for a part of the
/// name there, and finds no such worksheet.
pub(crate) fn odf_sheet(name: &str) -> String {
    let special = |c: char| c.is_whitespace() || ['.', '\'', '$', '!', ':', '#'].contains(&c);
    if name.contains(special) {
        quoted_sheet(name)
    } else {
        name.to_owned()
    }
}

pub(crate) fn reference(
    range: CellRange,
    sheets: &[(ObjectId, &str)],
    odf: bool,
) -> Result<String> {
    let name = binding(sheets, range.table, odf)?;
    let bottom = range
        .first_row
        .checked_add(range.row_count)
        .ok_or(Error::InvalidRange)?;
    let right = range
        .first_column
        .checked_add(range.column_count)
        .ok_or(Error::InvalidRange)?;
    if range.column_count == 0
        || range.row_count == 0
        || bottom > sheet::ROWS
        || right > sheet::COLUMNS
    {
        return Err(Error::InvalidRange);
    }
    let cell = |row, col| {
        let mut label = sheet::reference(row, col);
        let letters = label.bytes().take_while(u8::is_ascii_alphabetic).count();
        label.insert(letters, '$');
        label.insert(0, '$');
        label
    };
    let mut out = if odf {
        format!("${}.", quoted_sheet(name))
    } else {
        format!("{}!", quote_sheet(name))
    };
    out.push_str(&cell(range.first_row, range.first_column));
    if range.column_count > 1 || range.row_count > 1 {
        out.push_str(if odf { ":." } else { ":" });
        out.push_str(&cell(bottom - 1, right - 1));
    }
    Ok(out)
}

/// The address of cells in a chart of ODF.
pub(crate) fn odf_reference(range: CellRange, sheets: &[(ObjectId, &str)]) -> Result<String> {
    let full = reference(range, sheets, true)?;
    let (name, cells) = split_sheet(&full, true)?;
    Ok(format!("{}.{cells}", odf_sheet(&name)))
}
