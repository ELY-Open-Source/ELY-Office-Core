//! ODF Part 3 §§16.29, 19.343–369. Keep the numeric style separate from the scalar.
use super::*;
use crate::odf::STYLE;
use crate::odf::text::FO;
use crate::xml::escape;
use eoc_table::format::{FormatColor, NumberFormat, Token};

mod decode;
mod delta;
mod encode;

pub(super) use decode::decode;
pub(super) use encode::encode;
pub(super) const NS: &str = "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0";
pub(super) use delta::{Formats, changes};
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

fn resolved<'a>(
    catalog: &'a styles::Catalog<'_, '_>,
    style: Option<&str>,
) -> Result<Option<&'a str>> {
    match catalog.number(style) {
        Err(Error::Unsupported) => Ok(None),
        result => result,
    }
}

// Resolve each physical run once. A row default replaces the column default, even for General.
fn visit<'a>(
    sheet: Node<'_, '_>,
    catalog: &'a styles::Catalog<'_, '_>,
    mut record: impl FnMut(Range<u32>, &[(Range<u32>, &'a str, bool)]) -> Result<()>,
) -> Result<()> {
    if !catalog.has_numbers() {
        return Ok(());
    }
    let mut columns = Vec::new();
    let mut next = 0;
    for (step, column) in axis(sheet, COLUMN, COLUMN_GROUPS).enumerate() {
        checkpoint(step)?;
        let span = extent(column, COLUMN_REPEAT, &mut next, COLUMNS)?;
        read::push(
            &mut columns,
            span,
            resolved(catalog, column.attribute((TABLE, DEFAULT)))?,
        );
    }
    if next < COLUMNS {
        read::push(&mut columns, next..COLUMNS, resolved(catalog, None)?);
    }
    let mut work = MAX_EXPANDED_BYTES / size_of::<u32>();
    let mut next = 0;
    for (step, row) in axis(sheet, ROW, ROW_GROUPS)
        .map(Some)
        .chain([None])
        .enumerate()
    {
        checkpoint(step)?;
        let rows = if let Some(row) = row {
            extent(row, ROW_REPEAT, &mut next, ROWS)?
        } else if next < ROWS {
            next..ROWS
        } else {
            break;
        };
        let base = row.and_then(|n| n.attribute((TABLE, DEFAULT)));
        let mut spans = Vec::new();
        let mut run = |cols: Range<u32>, direct: Option<&str>| -> Result<()> {
            if let Some(name) = direct.or(base) {
                if let Some(code) = resolved(catalog, Some(name))? {
                    let explicit = direct.is_some() && rows.len() == 1 && cols.len() == 1;
                    spans.push((cols, code, explicit));
                }
            } else {
                let start = columns.partition_point(|(range, _)| range.end <= cols.start);
                for (range, code) in columns[start..]
                    .iter()
                    .take_while(|(r, _)| r.start < cols.end)
                {
                    work = work.checked_sub(1).ok_or(Error::Limit)?;
                    if let Some(code) = code {
                        spans.push((
                            cols.start.max(range.start)..cols.end.min(range.end),
                            *code,
                            false,
                        ));
                    }
                }
            }
            Ok(())
        };
        let mut col = 0;
        if let Some(row) = row {
            for (step, cell) in cells(row).enumerate() {
                checkpoint(step + 1)?;
                let span = extent(cell, COLUMN_REPEAT, &mut col, COLUMNS)?;
                if cell.has_tag_name((TABLE, CELL)) {
                    run(span, cell.attribute((TABLE, "style-name")))?;
                }
            }
        }
        if col < COLUMNS {
            run(col..COLUMNS, None)?;
        }
        record(rows, &spans)?;
    }
    Ok(())
}

fn store(
    grid: &mut WorksheetGrid,
    rows: Range<u32>,
    spans: Vec<(Range<u32>, &str)>,
    remaining: &mut usize,
) -> Result<()> {
    for (step, (cols, code)) in spans.into_iter().enumerate() {
        checkpoint(step + 1)?;
        let cost = size_of::<(Range<u32>, Range<u32>, String)>() + code.len();
        *remaining = remaining.checked_sub(cost).ok_or(Error::Limit)?;
        grid.set_number_format(rows.clone(), cols, Some(code))?;
    }
    Ok(())
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    catalog: &styles::Catalog<'_, '_>,
    mut table: Option<&mut Table>,
    grid: &mut WorksheetGrid,
    remaining: &mut usize,
) -> Result<()> {
    let mut start = 0;
    let mut pending = Vec::new();
    let mut processed = 0;
    visit(sheet, catalog, |rows, spans| {
        let mut runs = Vec::new();
        for (cols, code, explicit) in spans {
            if !explicit || table.is_none() {
                read::push(&mut runs, cols.clone(), *code);
            }
            let Some(target) = table.as_deref_mut() else {
                continue;
            };
            // read_table materializes the entire repeat only when there is a value.
            if !explicit && target.cell(rows.start, cols.start).is_none() {
                continue;
            }
            let cost = size_of::<(eoc_model::Cell, String, (u32, u32))>() + code.len();
            let bytes = rows
                .len()
                .checked_mul(cols.len())
                .and_then(|n| n.checked_mul(cost))
                .ok_or(Error::Limit)?;
            *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
            for row in rows.clone() {
                for col in cols.clone() {
                    processed += 1;
                    checkpoint(processed)?;
                    target.set_number_format(row, col, Some((*code).to_owned()))?;
                }
            }
        }
        if runs != pending {
            store(
                grid,
                start..rows.start,
                std::mem::replace(&mut pending, runs),
                remaining,
            )?;
            start = rows.start;
        }
        Ok(())
    })?;
    store(grid, start..ROWS, pending, remaining)
}
