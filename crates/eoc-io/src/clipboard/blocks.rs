//! The parts of a text body in the order and the pieces in which both writers need them.

use std::ops::Range;

use eoc_model::{
    CellAddress, ClipPart, Drawing, EditTarget, Format, Model, Object, ObjectId, ReferenceKind,
    Shape, Table,
};

use crate::{Error, Result};

pub(super) enum Block<'a> {
    Paragraph(Text<'a>),
    Table(ObjectId, &'a Table),
    Picture(ObjectId, &'a Drawing),
    /// Charts, equations and shapes, which neither format can hold.
    Other(ObjectId),
}

pub(super) struct Text<'a> {
    pub id: ObjectId,
    pub text: &'a str,
    pub bytes: Range<usize>,
    /// Pictures in the line, which follow their paragraph in the list of parts.
    pictures: &'a [ClipPart],
}

/// A stretch of text with one format and one link, or a picture between two of them.
pub(super) enum Piece<'a> {
    Text {
        text: &'a str,
        format: Format,
        link: Option<&'a str>,
    },
    Picture(ObjectId, &'a Drawing, Option<&'a str>),
}

/// The blocks, and whether they are a part of one paragraph that continues the text at its target.
pub(super) fn blocks<'a>(
    model: &'a Model,
    parts: &'a [ClipPart],
) -> Result<(Vec<Block<'a>>, bool)> {
    // An equation has no form of its own here and is reported as a block.
    let anchored = |id: ObjectId, part: &ClipPart| {
        matches!(model.picture_anchor(part.object), Ok(Some((owner, _))) if owner == id)
            && matches!(model.object(part.object), Ok(Object::Drawing(_)))
    };
    let mut blocks = Vec::new();
    let mut rest = parts;
    while let Some((part, next)) = rest.split_first() {
        let id = part.object;
        rest = next;
        blocks.push(match model.object(id)? {
            Object::Paragraph(text) => {
                let count = rest.iter().take_while(|part| anchored(id, part)).count();
                let (pictures, next) = rest.split_at(count);
                rest = next;
                let bytes = part.bytes.clone().unwrap_or(0..text.len());
                if text.get(bytes.clone()).is_none() {
                    return Err(Error::InvalidRange);
                }
                Block::Paragraph(Text {
                    id,
                    text,
                    bytes,
                    pictures,
                })
            }
            Object::Table(table) => Block::Table(id, table),
            Object::Drawing(drawing) if matches!(drawing.shape, Shape::Picture(_)) => {
                Block::Picture(id, drawing)
            }
            Object::Drawing(_) | Object::Chart(_) | Object::Equation(_) => Block::Other(id),
        });
    }
    let inline = blocks.len() == 1 && parts[0].bytes.is_some();
    Ok((blocks, inline))
}

impl<'a> Text<'a> {
    /// Cut the text at every start and end of a format, a link or a picture. Formats are as the text shows them.
    pub(super) fn pieces(&self, model: &'a Model) -> Result<Vec<Piece<'a>>> {
        let range = &self.bytes;
        let runs = model.layout_formats(EditTarget::Object(self.id))?;
        let links: Vec<(&Range<usize>, &str)> = model
            .paragraph_properties(self.id)?
            .references
            .iter()
            .filter_map(|reference| match &reference.kind {
                ReferenceKind::Hyperlink(target) => Some((&reference.bytes, target.as_str())),
                _ => None,
            })
            .collect();
        let mut anchors = Vec::new();
        for part in self.pictures {
            if let Some((_, byte)) = model.picture_anchor(part.object)?
                && let Object::Drawing(drawing) = model.object(part.object)?
            {
                anchors.push((byte.clamp(range.start, range.end), part.object, drawing));
            }
        }
        anchors.sort_by_key(|(byte, ..)| *byte);
        let mut cuts: Vec<usize> = runs
            .iter()
            .flat_map(|run| [run.bytes.start, run.bytes.end])
            .chain(links.iter().flat_map(|(bytes, _)| [bytes.start, bytes.end]))
            .chain(anchors.iter().map(|(byte, ..)| *byte))
            .chain([range.start, range.end])
            .filter(|cut| range.start <= *cut && *cut <= range.end)
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let (mut run, mut link, mut anchor) = (0, 0, 0);
        let mut pieces = Vec::new();
        for (index, &at) in cuts.iter().enumerate() {
            while links.get(link).is_some_and(|(bytes, _)| bytes.end <= at) {
                link += 1;
            }
            let target = links
                .get(link)
                .filter(|(bytes, _)| bytes.start <= at && at < range.end)
                .map(|(_, target)| *target);
            while let Some(&(_, id, drawing)) = anchors.get(anchor).filter(|(byte, ..)| *byte == at)
            {
                anchor += 1;
                pieces.push(Piece::Picture(id, drawing, target));
            }
            let Some(&end) = cuts.get(index + 1) else {
                break;
            };
            while runs.get(run).is_some_and(|run| run.bytes.end <= at) {
                run += 1;
            }
            let format = runs.get(run).filter(|run| run.bytes.start <= at);
            pieces.push(Piece::Text {
                text: &self.text[at..end],
                format: format.map_or_else(Format::default, |run| run.format.clone()),
                link: target,
            });
        }
        Ok(pieces)
    }
}

/// The blocks that a cell of a text document holds in place of plain text.
pub(super) fn story(table: &Table, row: u32, column: u32) -> Vec<ClipPart> {
    let ids = table.story(row, column).iter();
    ids.map(|&object| ClipPart {
        object,
        bytes: None,
    })
    .collect()
}

/// The format that the text of a cell begins with. Inner tables have only what their cells state.
pub(super) fn cell_format(
    model: &Model,
    id: Option<ObjectId>,
    table: &Table,
    (row, column): (u32, u32),
) -> Result<Format> {
    // The blocks of a cell state their own formats.
    if let Some(table) = id.filter(|_| table.story(row, column).is_empty()) {
        let cell = EditTarget::Cell(CellAddress { table, row, column });
        if let Some(run) = model.layout_formats(cell)?.into_iter().next() {
            return Ok(run.format);
        }
    }
    let mut format = match table.cell(row, column).and_then(|cell| cell.style) {
        Some(style) => model.resolve_style(style)?,
        None => Format::default(),
    };
    if let Some(look) = table
        .document_layout()
        .and_then(|layout| layout.cells.get(&(row, column)))
    {
        format.overlay(&look.format);
    }
    Ok(format)
}
