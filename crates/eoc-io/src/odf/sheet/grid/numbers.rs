//! ODF Part 3 §§16.29, 19.343–369. Keep the numeric style separate from the scalar.
use super::*;
use crate::odf::text::FO;
use crate::odf::{STYLE, TEXT};
use crate::xml::escape;
use eoc_table::format::{FormatColor, NumberFormat, Token};
use std::ops::Bound::Excluded;

mod decode;
mod encode;

pub(super) use decode::decode;
pub(super) use encode::encode;
pub(super) const NS: &str = "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0";
pub(super) type Formats = BTreeMap<(u32, u32), String>;
const COLORS: [(FormatColor, &str); 8] = [
    (FormatColor::Black, "Black"),
    (FormatColor::Blue, "Blue"),
    (FormatColor::Cyan, "Cyan"),
    (FormatColor::Green, "Green"),
    (FormatColor::Magenta, "Magenta"),
    (FormatColor::Red, "Red"),
    (FormatColor::White, "White"),
    (FormatColor::Yellow, "Yellow"),
];

fn rgb(color: FormatColor) -> Option<String> {
    let [r, g, b] = color.default_rgb()?;
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn record(
    out: &mut Formats,
    rows: Range<u32>,
    cols: Range<u32>,
    style: Option<&str>,
    catalog: &styles::Catalog<'_, '_>,
    remaining: &mut usize,
) -> Result<()> {
    let code = match catalog.number(style) {
        Ok(Some(code)) => code,
        Ok(None) | Err(Error::Unsupported) => return Ok(()),
        Err(e) => return Err(e),
    };
    let cost = size_of::<(eoc_model::Cell, String, (u32, u32))>() + code.len();
    let bytes = rows
        .len()
        .checked_mul(cols.len())
        .and_then(|n| n.checked_mul(cost))
        .ok_or(Error::Limit)?;
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    for row in rows {
        for col in cols.clone() {
            out.insert((row, col), code.to_owned());
        }
    }
    Ok(())
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    catalog: &styles::Catalog<'_, '_>,
    remaining: &mut usize,
) -> Result<Formats> {
    let mut out = Formats::new();
    if catalog.numbers.is_empty() {
        return Ok(out);
    }
    let mut columns = BTreeMap::new();
    let mut next = 0;
    for column in axis(sheet, COLUMN, COLUMN_GROUPS) {
        let span = extent(column, COLUMN_REPEAT, &mut next, COLUMNS)?;
        columns.insert(span.start, column.attribute((TABLE, DEFAULT)));
    }
    columns.insert(next, None);
    let mut next = 0;
    for row in axis(sheet, ROW, ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut next_cell = 0;
        for cell in cells(row) {
            let cols = extent(cell, COLUMN_REPEAT, &mut next_cell, COLUMNS)?;
            if !cell.has_tag_name((TABLE, CELL)) {
                continue;
            }
            if let Some(name) = cell.attribute((TABLE, "style-name")) {
                record(&mut out, rows.clone(), cols, Some(name), catalog, remaining)?;
                continue;
            }
            // Defaults on entire axes are inherited only where cells actually carry a value.
            if matches!(cell.attribute((OFFICE, "value-type")), None | Some("void"))
                && !cell.has_attribute((OFFICE, "string-value"))
                && !cell.has_attribute((TABLE, "formula"))
                && !cell
                    .children()
                    .any(|n| n.has_tag_name((TEXT, "p")) && n.has_children())
            {
                continue;
            }
            if let Some(name) = row.attribute((TABLE, DEFAULT)) {
                record(&mut out, rows.clone(), cols, Some(name), catalog, remaining)?;
                continue;
            }
            let mut start = cols.start;
            let mut style = columns.range(..=start).next_back().and_then(|(_, s)| *s);
            for (&end, &next_style) in columns.range((Excluded(start), Excluded(cols.end))) {
                record(
                    &mut out,
                    rows.clone(),
                    start..end,
                    style,
                    catalog,
                    remaining,
                )?;
                start = end;
                style = next_style;
            }
            record(
                &mut out,
                rows.clone(),
                start..cols.end,
                style,
                catalog,
                remaining,
            )?;
        }
    }
    Ok(out)
}

pub(super) fn changes(
    sheet: Node<'_, '_>,
    catalog: &styles::Catalog<'_, '_>,
    table: &Table,
    remaining: &mut usize,
) -> Result<Formats> {
    let mut changes = read(sheet, catalog, remaining)?;
    // Empty code explicitly restores General, including cells inheriting a parent style.
    for ((r, c), old) in &mut changes {
        if table.number_format(*r, *c).is_none() {
            old.clear();
        }
    }
    for (at, code) in table.number_formats() {
        if changes.get(&at).is_some_and(|s| s == code) {
            changes.remove(&at);
        } else {
            *remaining = remaining
                .checked_sub(code.len() + size_of::<((u32, u32), String)>())
                .ok_or(Error::Limit)?;
            changes.insert(at, code.to_owned());
        }
    }
    Ok(changes)
}
