//! Gives the tables of a text document a form that ODT holds, and lays the blocks of their cells out
//! in the body, where the writer knows them.
use eoc_model::{
    Alignment, Cell, CellAddress, CellDirection, Model, Object, ObjectId, ParagraphProperties,
    Place, Snapshot, Table, WordSettings,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{OdfVersion, Result, odf};

/// The names of what was lost, and the places that need an empty cell now.
type Held = (Vec<&'static str>, Vec<(u32, u32)>);

fn hold(table: &mut Table, word: Option<&WordSettings>, version: OdfVersion) -> Result<Held> {
    let mut lost = Vec::new();
    let mut gaps = Vec::new();
    let Some(mut layout) = table.document_layout().cloned() else {
        return Ok((lost, gaps));
    };
    if layout.floating.take().is_some() {
        lost.push("floating-table");
    }
    if layout.lines != [None; 3] {
        layout.lines = [None; 3];
        lost.push("lines-at-page-breaks");
    }
    if layout.widths.contains(&0) {
        layout.widths = Vec::new();
        lost.push("column-widths");
    }
    if layout.preferred_width.take().is_some() {
        layout.fixed = !layout.widths.is_empty();
        lost.push("table-width");
    }
    let places: Vec<_> = layout.cells.keys().copied().collect();
    for (row, column) in places {
        // Word has margins of its own where a file states none.
        let margins = word.map(|settings| layout.word_cell_margins(settings, row, column));
        let Some(cell) = layout.cells.get_mut(&(row, column)) else {
            continue;
        };
        if let Some(margins) = margins {
            cell.margins = margins.map(Some);
        } else {
            for (own, shared) in cell.margins.iter_mut().zip(layout.margins) {
                *own = own.or(shared);
            }
        }
        if cell.preferred_width.take().is_some() && !lost.contains(&"table-width") {
            lost.push("cell-width");
        }
        for border in &mut cell.borders {
            *border = border.filter(|line| line.width_eighth_pt > 0);
        }
        if cell.direction == CellDirection::BottomToTop
            && matches!(version, OdfVersion::V1_2 | OdfVersion::V1_3)
        {
            cell.direction = CellDirection::TopToBottom;
            lost.push("vertical-text");
        }
    }
    layout.margins = [None; 4];
    // What ODT does without being told.
    layout.alignment = layout.alignment.filter(|side| *side != Alignment::Start);
    layout.indent = layout.indent.filter(|distance| *distance != 0);
    let columns = table.columns();
    let mut wide = Vec::new();
    for (&row, line) in &mut layout.rows {
        line.height = line.height.filter(|n| *n > 0);
        line.exact &= line.height.is_some();
        line.gaps = [None; 2];
        for (column, span) in [
            (0, std::mem::take(&mut line.before)),
            (columns - line.after, std::mem::take(&mut line.after)),
        ] {
            if span > 0 {
                gaps.push((row, column));
                wide.push((row, column, span));
            }
        }
    }
    if !gaps.is_empty() {
        lost.push("row-gaps");
    }
    table.set_document_layout(layout)?;
    for (row, column, column_span) in wide {
        let cell = Cell {
            column_span,
            ..Cell::default()
        };
        table.set(row, column, cell)?;
    }
    Ok((lost, gaps))
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    version: OdfVersion,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let word = model.has_word_settings().then(|| model.word_settings());
    let mut changed = Vec::new();
    for id in model.walk() {
        let Object::Table(old) = model.object(id)? else {
            continue;
        };
        if !old.has_stories() {
            continue;
        }
        let mut table = old.clone();
        let (lost, gaps) = hold(&mut table, word, version)?;
        differences.extend(lost.into_iter().map(|name| ConversionDifference {
            subject: ConversionSubject::Layout {
                object: Some(id),
                setting: name,
            },
            effect: ConversionEffect::Flatten,
        }));
        if table != *old {
            changed.push((id, table, gaps));
        }
    }
    if changed.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (table, value, gaps) in changed {
            tx.replace(table, Object::Table(value))?;
            for (row, column) in gaps {
                let cell = CellAddress { table, row, column };
                tx.insert_in_cell(cell, 0, Object::Paragraph(String::new()))?;
            }
        }
        Ok(())
    })?;
    Ok(Some(output))
}

fn paragraphs(model: &Model) -> impl Iterator<Item = ObjectId> {
    let order = model.order().iter().copied();
    order.filter(|&id| matches!(model.object(id), Ok(Object::Paragraph(_))))
}

enum Piece {
    Block(ObjectId),
    /// A part of the markup of a table.
    Table(ObjectId),
}

fn pieces(model: &Model, blocks: &[ObjectId], out: &mut Vec<Piece>) -> Result<()> {
    for &id in blocks {
        match model.object(id)? {
            Object::Table(table) if table.has_stories() => {
                out.push(Piece::Table(id));
                for (_, story) in table.stories() {
                    pieces(model, story, out)?;
                    out.push(Piece::Table(id));
                }
            }
            _ => out.push(Piece::Block(id)),
        }
    }
    Ok(())
}

/// The document without tables that have blocks in their cells. Those blocks are in the body, and
/// a paragraph with a token stands for each part of the markup around them.
pub(super) struct Flat<'a> {
    pub(super) snapshot: Snapshot,
    /// The numbers of the tokens of each table.
    pub(super) tables: Vec<(&'a Table, Vec<usize>)>,
}

pub(super) fn flat(source: &Snapshot) -> Result<Option<Flat<'_>>> {
    let model = source.model();
    let mut list = Vec::new();
    pieces(model, model.order(), &mut list)?;
    let mut tables: Vec<(ObjectId, Vec<usize>)> = Vec::new();
    let mut count = 0;
    for piece in &list {
        let Piece::Table(id) = piece else { continue };
        match tables.iter_mut().rev().find(|(table, _)| table == id) {
            Some((_, places)) => places.push(count),
            None => tables.push((*id, vec![count])),
        }
        count += 1;
    }
    if tables.is_empty() {
        return Ok(None);
    }
    let snapshot = source.preview_edit(|tx| {
        // No cell may be empty while its blocks move out.
        for (table, _) in &tables {
            let Object::Table(value) = model.object(*table)? else {
                continue;
            };
            for ((row, column), story) in value.stories() {
                let cell = CellAddress {
                    table: *table,
                    row,
                    column,
                };
                tx.insert_in_cell(cell, story.len(), Object::Paragraph(String::new()))?;
            }
        }
        // Page settings belong to the first paragraph, also when a table stands before it.
        let mut page = None;
        if matches!(list.first(), Some(Piece::Table(_)))
            && let Some(first) = paragraphs(model).next()
        {
            let mut properties = model.paragraph_properties(first)?.clone();
            page = properties.section.take();
            if page.is_some() {
                tx.set_paragraph_properties(first, properties)?;
            }
        }
        let mut next = 0;
        for (index, piece) in list.iter().enumerate() {
            match *piece {
                // A picture moves together with the paragraph that it is anchored to.
                Piece::Block(id) => {
                    if tx.model().order().get(index) != Some(&id) {
                        tx.move_block(id, Place::Body(index))?;
                    }
                }
                Piece::Table(_) => {
                    let id = tx.insert(Object::Paragraph(odf::table_token(next)))?;
                    tx.move_to(id, index)?;
                    if let Some(section) = page.take() {
                        let properties = ParagraphProperties {
                            section: Some(section),
                            ..ParagraphProperties::default()
                        };
                        tx.set_paragraph_properties(id, properties)?;
                    }
                    next += 1;
                }
            }
        }
        for (table, _) in &tables {
            if model.cell_of(*table).is_none() {
                tx.remove(*table)?;
            }
        }
        Ok(())
    })?;
    let mut found = Vec::new();
    for (id, places) in tables {
        let Object::Table(table) = model.object(id)? else {
            continue;
        };
        found.push((table, places));
    }
    Ok(Some(Flat {
        snapshot,
        tables: found,
    }))
}

#[cfg(test)]
mod tests {
    use eoc_model::CellLayout;

    use super::*;

    #[test]
    fn rows_that_start_late_get_an_empty_cell() -> Result<()> {
        let mut table = Table::new(2, 3)?;
        let mut layout = eoc_model::TableLayout::default();
        let row = eoc_model::RowLayout {
            before: 1,
            after: 1,
            ..Default::default()
        };
        layout.rows.insert(1, row);
        let cell = CellLayout {
            fill: Some([1, 2, 3]),
            ..Default::default()
        };
        layout.cells.insert((0, 0), cell);
        table.set_document_layout(layout)?;
        let (lost, gaps) = hold(&mut table, Some(&WordSettings::default()), OdfVersion::V1_4)?;
        assert_eq!(lost, ["row-gaps"]);
        assert_eq!(gaps, [(1, 0), (1, 2)]);
        let layout = table.document_layout().unwrap();
        assert!(layout.rows.is_empty());
        assert_eq!(layout.cells[&(0, 0)].margins, [0, 10, 0, 10].map(Some));
        Ok(())
    }
}
