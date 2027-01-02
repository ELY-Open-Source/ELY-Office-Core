//! GETPIVOTDATA reads a total that a pivot table shows.
use super::*;
use crate::format::Culture;
use crate::pivot::{AxisItem, ItemKind, Report, side_by_side};
use eoc_model::{PivotField, PivotItem, PivotTable};
use std::sync::atomic::AtomicBool;

fn absent() -> Failure {
    scalar::error("#REF!").into()
}

fn alike(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// An item answers to its caption and to its own name.
fn names(field: &PivotField, item: &PivotItem, wanted: &Value, culture: Culture) -> bool {
    if let (Some(caption), Value::Text(wanted)) = (field.caption(item), wanted)
        && alike(caption, wanted)
    {
        return true;
    }
    match (item.value(), wanted) {
        (Value::Number(n), wanted) => scalar::numeric(wanted, culture).is_ok_and(|w| w == n),
        (Value::Text(text), Value::Text(wanted)) => alike(&text, wanted),
        (Value::Boolean(b), wanted) => scalar::logical(wanted).is_ok_and(|w| w == b),
        _ => false,
    }
}

/// The wanted items of an axis, one for each of its first fields.
fn path(
    fields: &[PivotField],
    titles: &[String],
    pairs: &mut Vec<(String, Value)>,
) -> Checked<Vec<Value>> {
    let mut found = Vec::new();
    for field in fields {
        let title = &titles[field.field as usize];
        let mut item: Option<Value> = None;
        let mut clash = false;
        pairs.retain(|(name, wanted)| {
            if !alike(name, title) {
                return true;
            }
            clash |= item.as_ref().is_some_and(|item| item != wanted);
            item = Some(wanted.clone());
            false
        });
        if clash {
            return Err(absent());
        }
        found.push(item);
    }
    let count = found.iter().take_while(|item| item.is_some()).count();
    // A total over an outer field is shown only when its inner fields stay open.
    if found[count..].iter().any(Option::is_some) {
        return Err(absent());
    }
    Ok(found.into_iter().flatten().collect())
}

fn line(
    items: &[AxisItem],
    fields: &[PivotField],
    wanted: &[Value],
    culture: Culture,
) -> Option<usize> {
    if fields.is_empty() {
        return (!items.is_empty()).then_some(0);
    }
    let closed = wanted.len() < fields.len();
    if closed && !wanted.is_empty() && !fields[wanted.len() - 1].subtotal {
        return None;
    }
    items.iter().position(|item| {
        let fits = match item.kind {
            ItemKind::Detail => !closed,
            ItemKind::GrandTotal => closed && wanted.is_empty(),
            // Which of several functions Excel would take is not measured.
            ItemKind::Heading | ItemKind::Subtotal => {
                closed && !wanted.is_empty() && item.function.is_none()
            }
            ItemKind::Across => false,
        };
        fits && item.path.len() == wanted.len()
            && item
                .path
                .iter()
                .zip(wanted)
                .zip(fields)
                .all(|((item, wanted), field)| names(field, item, wanted, culture))
    })
}

/// The form of Excel 97: items in one text, in any order and without the names of their fields.
fn spoken(
    pivot: &PivotTable,
    report: &Report,
    text: &str,
    culture: Culture,
) -> Checked<(usize, Vec<(String, Value)>)> {
    let titles = pivot.cache.fields();
    if let Some(at) = pivot
        .layout
        .values
        .iter()
        .position(|v| alike(&v.caption, text))
    {
        return Ok((at, Vec::new()));
    }
    let mut pairs = Vec::new();
    for word in text.split_whitespace() {
        let word = Value::Text(word.to_owned());
        let axes = [
            (&report.rows, &pivot.layout.rows),
            (&report.columns, &pivot.layout.columns),
        ];
        let field = axes.iter().find_map(|(items, fields)| {
            items.iter().find_map(|item| {
                let level = item
                    .path
                    .iter()
                    .zip(fields.iter())
                    .position(|(item, field)| names(field, item, &word, culture))?;
                Some(fields.get(level)?.field)
            })
        });
        let field = field.ok_or_else(absent)?;
        pairs.push((titles[field as usize].clone(), word));
    }
    Ok((0, pairs))
}

pub(super) fn total(engine: &mut Engine<'_>, args: Args) -> Checked<Operand> {
    let culture = engine.culture;
    let mut args: Vec<Operand> = args.collect();
    let old = matches!(args[0], Operand::Areas(_)) && !matches!(args[1], Operand::Areas(_));
    if old {
        args.swap(0, 1);
    }
    let mut args = args.into_iter();
    let wanted = scalar::text(&engine.scalar(next(&mut args)?)?, culture)?;
    let area = match next(&mut args)? {
        Operand::Areas(areas) if areas.len() == 1 => areas[0],
        Operand::Scalar(error @ Value::Error(_)) => return Err(error.into()),
        _ => return Err(absent()),
    };
    let mut inputs = Vec::with_capacity(args.len());
    for arg in args {
        let value = match arg {
            Operand::Missing => Value::Blank,
            other => engine.scalar(other)?,
        };
        if let Value::Error(_) = value {
            return Err(absent());
        }
        inputs.push(value);
    }
    let sheet = engine.sheet_values(area.table)?;
    let pivot = sheet
        .pivots()
        .iter()
        .find(|pivot| {
            let output = pivot.output;
            let pages = pivot.layout.pages.len() as u32;
            let gap = u32::from(pages > 0 && pivot.layout.report.is_some());
            let filters = pages + gap;
            (output.first_row + filters..output.first_row + output.row_count)
                .contains(&area.first_row)
                && (output.first_column..output.first_column + output.column_count)
                    .contains(&area.first_column)
        })
        .ok_or_else(absent)?;
    engine.dependency(pivot.output)?;
    engine.steps(pivot.cache.len())?;
    let stop = AtomicBool::new(false);
    let report = side_by_side(&pivot.layout, &pivot.cache, engine.cancel.unwrap_or(&stop))
        .map_err(|_| EvalError::Unsupported("GETPIVOTDATA".into()))?;
    let titles = pivot.cache.fields();
    let (measure, mut pairs) = if old {
        spoken(pivot, &report, &wanted, culture)?
    } else {
        let measures = &pivot.layout.values;
        // Calculated fields follow those of the source.
        let made = pivot.layout.calculated.iter().map(|field| &field.name);
        let known: Vec<_> = titles.iter().chain(made).collect();
        let measure = measures
            .iter()
            .position(|value| alike(&value.caption, &wanted))
            .or_else(|| {
                measures.iter().position(|value| {
                    let name = known.get(value.field as usize);
                    name.is_some_and(|name| alike(name, &wanted))
                })
            })
            .ok_or_else(absent)?;
        let mut pairs = Vec::new();
        for pair in inputs.chunks(2) {
            let [name, item] = pair else {
                return Err(absent());
            };
            pairs.push((
                scalar::text(name, culture).map_err(|_| absent())?,
                item.clone(),
            ));
        }
        (measure, pairs)
    };
    let rows = path(&pivot.layout.rows, titles, &mut pairs)?;
    let columns = path(&pivot.layout.columns, titles, &mut pairs)?;
    for field in &pivot.layout.pages {
        let wanted = path(std::slice::from_ref(field), titles, &mut pairs)?;
        let shown = match (wanted.as_slice(), field.include.as_deref()) {
            ([], _) => true,
            ([wanted], Some([only])) => names(field, only, wanted, culture),
            _ => false,
        };
        if !shown {
            return Err(absent());
        }
    }
    let caption = &pivot.layout.values[measure].caption;
    pairs.retain(|(name, item)| {
        !(alike(name, "Values") && matches!(item, Value::Text(text) if alike(text, caption)))
    });
    if !pairs.is_empty() {
        return Err(absent());
    }
    let row = line(&report.rows, &pivot.layout.rows, &rows, culture).ok_or_else(absent)?;
    let column =
        line(&report.columns, &pivot.layout.columns, &columns, culture).ok_or_else(absent)?;
    Ok(Operand::Scalar(
        match report.value(row, column, measure).ok_or_else(absent)? {
            Value::Blank => Value::Number(0.0),
            value => value.clone(),
        },
    ))
}
