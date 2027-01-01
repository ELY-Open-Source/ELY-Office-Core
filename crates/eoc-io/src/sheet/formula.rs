use std::ops::Range;

use eoc_model::{CellRange, DiagnosticKind, Location, Model};
use roxmltree::Node;

use super::{COLUMNS, ROWS, address, region, row_index};
use crate::Result;
use crate::xml::blocks::Place;

pub(crate) fn endpoint(token: &str, repeated: CellRange) -> Option<(Range<u32>, Range<u32>)> {
    let letters = token.strip_prefix('$').unwrap_or(token);
    let n = letters.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = &letters[n..];
    let row = digits.strip_prefix('$').unwrap_or(digits);
    if !(1..=3).contains(&n) || row.len() > 7 {
        return None;
    }
    let first = address(&format!("{}{row}", letters[..n].to_ascii_uppercase())).ok()?;
    let bottom = first.0
        + if digits.starts_with('$') {
            1
        } else {
            repeated.row_count
        };
    let right = first.1
        + if token.starts_with('$') {
            1
        } else {
            repeated.column_count
        };
    (bottom <= ROWS && right <= COLUMNS).then_some((first.0..bottom, first.1..right))
}

fn reference(token: &str, repeated: CellRange, odf: bool) -> Option<CellRange> {
    let text = if odf {
        token.strip_prefix("[.")?.strip_suffix(']')?
    } else {
        token
    };
    let (first, last) = text
        .split_once(if odf { ":." } else { ":" })
        .unwrap_or((text, text));
    if !odf && first != text {
        let start = first.strip_prefix('$').unwrap_or(first);
        let end = last.strip_prefix('$').unwrap_or(last);
        if let (Ok(a), Ok(b)) = (row_index(start), row_index(end)) {
            return Some(region(repeated.table, a.min(b)..a.max(b) + 1, 0..COLUMNS));
        }
        if [start, end]
            .iter()
            .all(|s| s.len() <= 3 && s.bytes().all(|ch| ch.is_ascii_alphabetic()))
        {
            let a = address(&format!("{}1", start.to_ascii_uppercase())).ok()?.1;
            let b = address(&format!("{}1", end.to_ascii_uppercase())).ok()?.1;
            return Some(region(repeated.table, 0..ROWS, a.min(b)..a.max(b) + 1));
        }
    }
    let (rows, columns) = endpoint(first, repeated)?;
    let (last_rows, last_columns) = endpoint(last, repeated)?;
    Some(region(
        repeated.table,
        rows.start.min(last_rows.start)..rows.end.max(last_rows.end),
        columns.start.min(last_columns.start)..columns.end.max(last_columns.end),
    ))
}

fn static_inputs(model: &mut Model, cell: CellRange, value: &str, odf: bool) -> Result<bool> {
    const DELIMITERS: [char; 11] = ['+', '-', '*', '/', '^', '%', '(', ')', ',', ';', '&'];
    let mut found = false;
    for term in value.split_inclusive(DELIMITERS) {
        let token = term.trim_end_matches(DELIMITERS).trim();
        if token.is_empty() {
            continue;
        }
        found = true;
        if token.parse::<f64>().is_ok_and(f64::is_finite)
            || (term.ends_with('(')
                && ["SUM", "MIN", "MAX", "COUNT", "AVERAGE"]
                    .iter()
                    .any(|name| token.eq_ignore_ascii_case(name)))
        {
            continue;
        }
        let Some(input) = reference(token, cell, odf) else {
            return Ok(false);
        };
        model.report(DiagnosticKind::UnsupportedObject, Location::Cells(input))?;
    }
    Ok(found)
}

fn bound(model: &Model, value: &str, odf: bool, editable: bool) -> bool {
    use eoc_table::formula::{self, ExpressionKind, Target};
    let expression = if odf {
        let Ok(source) = formula::from_open_formula(value) else {
            return false;
        };
        formula::parse(&source)
    } else {
        formula::parse(value)
    };
    let Ok(parsed) = expression else {
        return false;
    };
    if !editable
        && parsed.nodes().iter().any(|node| {
            let ExpressionKind::Call { name, .. } = &node.kind else {
                return false;
            };
            matches!(name.to_ascii_uppercase().as_str(), "INDIRECT" | "OFFSET")
        })
    {
        return false;
    }
    parsed.references().iter().all(|r| {
        if let Some(link) = &r.workbook {
            return !odf && model.workbook_link(link).is_some();
        }
        !odf || !matches!(r.target, Target::Structured(_))
    })
}

pub(crate) fn report<'a>(
    model: &mut Model,
    place: impl Into<Place<'a>>,
    node: Node<'_, '_>,
    cell: CellRange,
    expression: Option<&str>,
    odf: bool,
    editable: bool,
) -> Result<()> {
    if let Some(value) = expression
        && ((!editable && static_inputs(model, cell, value, odf)?)
            || bound(
                model,
                value,
                odf,
                editable
                    && (odf
                        || node.attribute("t") != Some("array")
                        || node.parent().is_some_and(|cell| cell.has_attribute("cm"))),
            ))
    {
        return Ok(());
    }
    let place = place.into();
    model.report(
        DiagnosticKind::UnresolvedDependency,
        Location::Source {
            part: place.part.into(),
            bytes: place.bytes(node),
            object: None,
        },
    )?;
    Ok(())
}
