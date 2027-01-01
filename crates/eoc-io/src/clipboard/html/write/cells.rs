//! Cells of a worksheet as Excel writes them: the shown text, with the value and the number format beside it.

use std::fmt::Write;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Location, Model, Object, ObjectId,
    Snapshot, Table,
};
use eoc_table::format::DateSystem;
use eoc_table::grid::shown_text;

use super::super::super::Html;
use super::super::super::cells::{cell_layout, lost_looks, used};
use super::{Edge, cell_style, characters, close, escape, head, plain};

use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

/// A plain break would begin another row in Excel.
const BREAK: &str = "<br style=\"mso-data-placement:same-cell;\">";

pub(super) fn write(source: &Snapshot, range: CellRange) -> Result<Html> {
    let model = source.model();
    let Object::Table(table) = model.object(range.table)? else {
        return Err(Error::Unrepresentable);
    };
    let range = used(table, range)?;
    let mut html = format!(
        "<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\">{}",
        head("")
    );
    let start = html.len();
    html.push_str(
        "<table style=\"border-collapse:collapse;\" cellspacing=\"0\" cellpadding=\"0\">",
    );
    // Serial numbers count from another day in the other date systems, so only their text is sure.
    let stated = model.calculation_settings().date_system == DateSystem::Excel1900;
    let sheet = model.sheet(range.table).is_some();
    let mut formulas = false;
    for row in range.first_row..range.first_row + range.row_count {
        html.push_str("<tr>");
        for column in range.first_column..range.first_column + range.column_count {
            if !table.is_anchor(row, column) {
                continue;
            }
            let at = CellAddress {
                table: range.table,
                row,
                column,
            };
            html.push_str("<td");
            let cell = table.cell(row, column);
            if let Some(cell) = cell {
                let rows = cell.row_span.min(range.first_row + range.row_count - row);
                let columns = cell
                    .column_span
                    .min(range.first_column + range.column_count - column);
                for (name, span) in [("rowspan", rows), ("colspan", columns)] {
                    if span > 1 {
                        let _ = write!(html, " {name}=\"{span}\"");
                    }
                }
            }
            let value = match table.value(row, column) {
                CellValue::Formula(_) => {
                    formulas = true;
                    source
                        .result(at)
                        .or_else(|| model.formula_cache(at))
                        .cloned()
                        .unwrap_or(CalculatedValue::Blank)
                }
                CellValue::Blank => CalculatedValue::Blank,
                CellValue::Text(text) => CalculatedValue::Text(text),
                CellValue::Number(number) => CalculatedValue::Number(number),
                CellValue::Boolean(value) => CalculatedValue::Boolean(value),
                CellValue::Error(code) => CalculatedValue::Error(code),
            };
            if sheet {
                let _ = match &value {
                    CalculatedValue::Number(number) if stated => {
                        write!(html, " x:num=\"{number}\"")
                    }
                    // With a value the mark would replace the text.
                    CalculatedValue::Text(_) => write!(html, " x:str"),
                    CalculatedValue::Boolean(value) => {
                        write!(
                            html,
                            " x:bool=\"{}\"",
                            if *value { "TRUE" } else { "FALSE" }
                        )
                    }
                    CalculatedValue::Error(_) => write!(html, " x:err"),
                    _ => Ok(()),
                };
            }
            html.push_str(" style=\"");
            html.push_str(&style(model, range.table, table, (row, column))?);
            html.push_str("\">");
            let text = match cell {
                Some(_) if sheet => shown_text(source, at)?,
                Some(cell) => cell.text.clone(),
                None => String::new(),
            };
            plain(&text, [Edge::Block; 2], BREAK, &mut html);
            html.push_str("</td>");
        }
        html.push_str("</tr>");
        if html.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    html.push_str("</table>");
    let mut losses = Vec::new();
    if formulas {
        losses.push(ConversionDifference {
            subject: ConversionSubject::Diagnostic(Location::Cells(range)),
            effect: ConversionEffect::Flatten,
        });
    }
    losses.extend(lost_looks(table, range));
    Ok(close(html, start, losses))
}

fn style(model: &Model, id: ObjectId, table: &Table, (row, column): (u32, u32)) -> Result<String> {
    let layout = cell_layout(model, id, table, (row, column))?;
    let mut out = cell_style(&layout);
    let grid = table.grid();
    // HTML breaks lines unless it is told not to.
    let wrapped = grid.is_some_and(|grid| grid.is_wrapped(row, column));
    let space = if wrapped { "normal" } else { "nowrap" };
    let _ = write!(out, "white-space:{space};");
    let rotation = grid
        .and_then(|grid| grid.look(row, column))
        .map_or(0, |look| look.alignment.rotation);
    if rotation != 0 {
        let _ = write!(out, "mso-rotate:{rotation};");
    }
    characters(&layout.format, &mut out);
    if let Some(code) = table.number_format(row, column) {
        out.push_str("mso-number-format:&quot;");
        number_format(code, &mut out);
        out.push_str("&quot;;");
    }
    Ok(out)
}

/// A format code as Excel writes it: every mark behind a backslash, and others by four digits.
fn number_format(code: &str, out: &mut String) {
    for c in code.chars() {
        let _ = match c {
            '"' => write!(out, "\\0022"),
            c if c.is_ascii_alphanumeric() || c == ' ' => write!(out, "{c}"),
            '\u{80}'..='\u{ffff}' => write!(out, "\\{:04X}", u32::from(c)),
            c if c.is_control() => Ok(()),
            c => {
                out.push('\\');
                escape(c.encode_utf8(&mut [0; 4]), out);
                Ok(())
            }
        };
    }
}
