//! Pairs the blocks of two text documents, also those in table cells, whatever their identifiers are.
use std::collections::BTreeMap;

use eoc_model::{Cell, CellLayout, Model, ModelError, Object, ObjectId, Table};

use crate::{Error, Result};

/// Tables that hold plain text in their cells. They need blocks before a Word file is written.
pub(crate) fn plain_tables(model: &Model) -> Vec<ObjectId> {
    let plain =
        |id: &ObjectId| matches!(model.object(*id), Ok(Object::Table(t)) if !t.has_stories());
    model.walk().filter(plain).collect()
}

/// Blocks in reading order with their counterpart in a saved copy. Tables are compared here. With the
/// model before an edit, a table whose rows changed may take another look from its style.
pub(crate) fn pairs(
    before: Option<&Model>,
    expected: &Model,
    actual: &Model,
) -> Result<Vec<(ObjectId, ObjectId)>> {
    let mut out = Vec::new();
    add(
        before,
        (expected, expected.order()),
        (actual, actual.order()),
        &mut out,
    )?;
    Ok(out)
}

fn add(
    before: Option<&Model>,
    (expected, left): (&Model, &[ObjectId]),
    (actual, right): (&Model, &[ObjectId]),
    out: &mut Vec<(ObjectId, ObjectId)>,
) -> Result<()> {
    if left.len() != right.len() {
        return Err(Error::Unrepresentable);
    }
    for (&a, &b) in left.iter().zip(right) {
        out.push((a, b));
        if let (Some(old), Some(new)) = (
            expected.object(a)?.story_box(),
            actual.object(b)?.story_box(),
        ) {
            let (left, right) = (old.blocks(), new.blocks());
            add(before, (expected, left), (actual, right), out)?;
            continue;
        }
        let (Object::Table(old), Object::Table(new)) = (expected.object(a)?, actual.object(b)?)
        else {
            continue;
        };
        let (from, to) = (old.has_stories(), new.has_stories());
        let same = match (from, to) {
            (true, true) => {
                let (left, right) = (bare(old, expected)?, bare(new, expected)?);
                let source = match before.map(|model| model.object(a)) {
                    Some(Ok(Object::Table(source))) => Some(source),
                    _ => None,
                };
                left == right
                    || source.is_some_and(|source| shifted(source, old))
                        && placed(left)? == placed(right)?
            }
            (false, false) => old == new,
            (true, false) => plain(expected, a)?.is_some_and(|old| old == *new),
            (false, true) => false,
        };
        if !same {
            eprintln!("stage=word_table_verify table={a:?} code=Unrepresentable");
            return Err(Error::Unrepresentable);
        }
        if from && to {
            let (left, right): (Vec<_>, Vec<_>) =
                (old.stories().collect(), new.stories().collect());
            if left.len() != right.len() {
                return Err(Error::Unrepresentable);
            }
            for ((at, left), (place, right)) in left.into_iter().zip(right) {
                if at != place {
                    return Err(Error::Unrepresentable);
                }
                add(before, (expected, left), (actual, right), out)?;
            }
        }
    }
    Ok(())
}

/// Whether rows came, went or moved, so that a table style counts them anew.
fn shifted(before: &Table, after: &Table) -> bool {
    let rows = |table: &Table| -> BTreeMap<ObjectId, u32> {
        let stories = table.stories();
        stories
            .flat_map(|((row, _), story)| story.iter().map(move |&id| (id, row)))
            .collect()
    };
    let (old, new) = (rows(before), rows(after));
    before.rows() != after.rows()
        || (old.iter()).any(|(id, row)| new.get(id).is_some_and(|other| other != row))
}

/// The table without all that a table style can give to a cell by its place.
fn placed(mut table: Table) -> Result<Table> {
    let mut layout = table.document_layout().cloned().unwrap_or_default();
    layout.lines = [None; 3];
    for cell in layout.cells.values_mut() {
        *cell = CellLayout {
            preferred_width: cell.preferred_width,
            margins: cell.margins,
            direction: cell.direction,
            nested: std::mem::take(&mut cell.nested),
            ..CellLayout::default()
        };
    }
    (layout.cells).retain(|_, cell| *cell != CellLayout::default());
    table
        .set_document_layout(layout)
        .map_err(|_| Error::Unrepresentable)?;
    Ok(table)
}

/// The table without the identifiers of its blocks and without entries that say nothing, with what
/// the default table style of its document gives to it.
fn bare(table: &Table, model: &Model) -> Result<Table> {
    let mut result = table.clone();
    let blank = table.cells().filter(|(_, cell)| **cell == Cell::default());
    for ((row, column), _) in blank {
        result.remove(row, column);
    }
    let mut layout = table.document_layout().cloned().unwrap_or_default();
    let settings = model.word_settings();
    layout.indent = layout.indent.or(settings.table_indent);
    for (own, default) in layout.margins.iter_mut().zip(settings.table_margins) {
        *own = own.or(default);
    }
    for cell in layout.cells.values_mut() {
        cell.story = Vec::new();
    }
    result
        .set_document_layout(layout)
        .map_err(|_| Error::Unrepresentable)?;
    Ok(result)
}

fn plain(model: &Model, id: ObjectId) -> Result<Option<Table>> {
    match model.plain_table(id) {
        Ok(table) => Ok(Some(table)),
        Err(ModelError::CellContent(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
