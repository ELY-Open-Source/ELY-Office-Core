use std::collections::HashMap;

use eoc_model::{Chart, Model, ModelError, Object, ObjectId, Shape, Snapshot, StyleId};

use super::{Difference, DifferenceKind, DifferenceSite, Pairs, annotations, tables, text};

pub(super) fn same_style(
    left: &Model,
    right: &Model,
    first: Option<StyleId>,
    second: Option<StyleId>,
) -> Result<bool, ModelError> {
    match (first, second) {
        (None, None) => Ok(true),
        (Some(a), Some(b)) => Ok(left.named_style(a)? == right.named_style(b)?
            && left.resolve_style(a)? == right.resolve_style(b)?),
        _ => Ok(false),
    }
}

fn chart_equal(a: &Chart, b: &Chart, mapped: &HashMap<ObjectId, ObjectId>) -> bool {
    let mut normalized = a.clone();
    for series in &mut normalized.series {
        for table in series.tables_mut() {
            let Some(&id) = mapped.get(table) else {
                return false;
            };
            *table = id;
        }
    }
    normalized == *b
}

fn shape_equal(a: &Shape, b: &Shape, mapped: &HashMap<ObjectId, ObjectId>) -> bool {
    match (a, b) {
        (Shape::TextBox(_), Shape::TextBox(_)) => true,
        (Shape::Group(left), Shape::Group(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(x, y)| mapped.get(x) == Some(y))
        }
        (
            Shape::Connector { start, end },
            Shape::Connector {
                start: from,
                end: to,
            },
        ) => mapped.get(start) == Some(from) && mapped.get(end) == Some(to),
        _ => a == b,
    }
}

/// Whether the data that a chart keeps out of the visible document differs.
fn data_differs(
    before: &Snapshot,
    after: &Snapshot,
    charts: (ObjectId, ObjectId),
    pairs: &Pairs,
) -> Result<bool, ModelError> {
    let (left, right) = (before.model(), after.model());
    let tables = (
        left.chart_data_table(charts.0),
        right.chart_data_table(charts.1),
    );
    let (Some(a), Some(b)) = tables else {
        return Ok(tables.0.is_some() != tables.1.is_some());
    };
    let (Object::Table(x), Object::Table(y)) = (left.object(a)?, right.object(b)?) else {
        return Err(ModelError::InternalError);
    };
    let old = DifferenceSite::object(before, a);
    let new = DifferenceSite::object(after, b);
    let mut found = Vec::new();
    tables::compare(before, after, (&old, x), (&new, y), pairs, &mut found)?;
    Ok(!found.is_empty())
}

pub(super) fn compare(
    before: &Snapshot,
    after: &Snapshot,
    old: &DifferenceSite,
    new: &DifferenceSite,
    pairs: &Pairs,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let left = before.model();
    let right = after.model();
    let a = old.target.object();
    let b = new.target.object();
    let mut formatting = !same_style(left, right, left.object_style(a)?, right.object_style(b)?)?;
    let structure = match (left.object(a)?, right.object(b)?) {
        (Object::Paragraph(_), Object::Paragraph(_)) => {
            text::compare(before, after, old, new, result)?;
            let x = left.paragraph_properties(a)?;
            let y = right.paragraph_properties(b)?;
            formatting |= left.resolved_paragraph(a)? != right.resolved_paragraph(b)?
                || left.paragraph_format(a)? != right.paragraph_format(b)?
                || x.flow != y.flow;
            if x.characters.len() != y.characters.len() {
                formatting = true;
            } else {
                for (first, second) in x.characters.iter().zip(&y.characters) {
                    if first.bytes != second.bytes
                        || !same_style(left, right, Some(first.style), Some(second.style))?
                    {
                        formatting = true;
                        break;
                    }
                }
            }
            annotations::revisions(before, after, old, new, result)?;
            x.section != y.section
                || x.breaks != y.breaks
                || x.controls != y.controls
                || x.references != y.references
        }
        (Object::Drawing(x), Object::Drawing(y)) => {
            if matches!((&x.shape, &y.shape), (Shape::TextBox(_), Shape::TextBox(_))) {
                text::compare(before, after, old, new, result)?;
            }
            formatting |= left.drawing_style(a)? != right.drawing_style(b)?;
            x.left_emu != y.left_emu
                || x.top_emu != y.top_emu
                || x.width_emu != y.width_emu
                || x.height_emu != y.height_emu
                || left.picture_layout(a)? != right.picture_layout(b)?
                || !shape_equal(&x.shape, &y.shape, &pairs.mapped)
        }
        (Object::Chart(x), Object::Chart(y)) => {
            !chart_equal(x, y, &pairs.mapped) || data_differs(before, after, (a, b), pairs)?
        }
        (Object::Equation(x), Object::Equation(y)) => x != y,
        (Object::Table(x), Object::Table(y)) => {
            tables::compare(before, after, (old, x), (new, y), pairs, result)?;
            false
        }
        _ => true,
    };
    if structure {
        result.push(Difference::both(
            DifferenceKind::Structure,
            old.clone(),
            new.clone(),
        ));
    }
    if formatting {
        result.push(Difference::both(
            DifferenceKind::Formatting,
            old.clone(),
            new.clone(),
        ));
    }
    Ok(())
}
