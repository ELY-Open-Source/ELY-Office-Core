use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::ops::Range;

use crate::model::{
    BatchEdit, CellAddress, Format, Model, ModelError, Object, ObjectId, Snapshot, StyleId, Table,
    Transaction, Version,
};
use crate::query::{holds_blocks, inside};
use crate::text::Fonts;
use crate::{EditTarget, Session};

/// Cells of one plain table that a command on the cell around it may reach.
const TABLE_CELLS: u64 = 1 << 20;

/// Formats a part of a text. On a slide an East Asian font is named for the East Asian letters as well.
/// Without that they would keep the font of the theme, whatever was chosen.
pub fn format_text(
    tx: &mut Transaction<'_>,
    fonts: &Fonts,
    object: ObjectId,
    bytes: Range<usize>,
    format: &Format,
) -> Result<(), ModelError> {
    tx.set_text_format(object, bytes.clone(), format.clone())?;
    match &format.font_family {
        Some(family)
            if fonts.east_asian_family(family)
                && tx.model().slide_of(object)?.is_some()
                && matches!(tx.model().object(object)?, Object::Drawing(_)) =>
        {
            tx.set_east_asian_font(object, bytes, family.clone())
        }
        _ => Ok(()),
    }
}

/// `Uniform(None)` means that every selected item leaves this property unset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mixed<T> {
    Uniform(Option<T>),
    Mixed,
}

impl<T: PartialEq> Mixed<T> {
    fn include(&mut self, value: Option<T>) {
        if let Self::Uniform(first) = self
            && *first != value
        {
            *self = Self::Mixed;
        }
    }
}

/// Effective properties after resolving each selected style's parent chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionFormat {
    pub bold: Mixed<bool>,
    pub italic: Mixed<bool>,
    pub hidden: Mixed<bool>,
    pub font_family: Mixed<String>,
    pub font_size_hundredths_pt: Mixed<NonZeroU32>,
    pub color_rgb: Mixed<[u8; 3]>,
    pub highlight_rgb: Mixed<[u8; 3]>,
    pub script: Mixed<crate::model::Script>,
}

impl From<Format> for SelectionFormat {
    fn from(format: Format) -> Self {
        Self {
            bold: Mixed::Uniform(format.bold),
            italic: Mixed::Uniform(format.italic),
            hidden: Mixed::Uniform(format.hidden),
            font_family: Mixed::Uniform(format.font_family),
            font_size_hundredths_pt: Mixed::Uniform(format.font_size_hundredths_pt),
            color_rgb: Mixed::Uniform(format.color_rgb),
            highlight_rgb: Mixed::Uniform(format.highlight_rgb),
            script: Mixed::Uniform(format.script),
        }
    }
}

fn table_at(model: &Model, at: CellAddress) -> Result<&Table, ModelError> {
    match model.object(at.table)? {
        Object::Table(table) if table.is_anchor(at.row, at.column) => Ok(table),
        _ => Err(ModelError::InvalidCell(at)),
    }
}

fn style_at(model: &Model, target: EditTarget) -> Result<Option<StyleId>, ModelError> {
    match target {
        EditTarget::Object(id) => model.object_style(id),
        EditTarget::Cell(at) => Ok(table_at(model, at)?
            .cell(at.row, at.column)
            .and_then(|cell| cell.style)),
    }
}

fn check_selection(targets: &[EditTarget]) -> Result<(), ModelError> {
    if targets.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    let mut seen = BTreeSet::new();
    for &target in targets {
        if !seen.insert(target) {
            return Err(match target {
                EditTarget::Object(_) => ModelError::InvalidLocation,
                EditTarget::Cell(at) => ModelError::DuplicateCell(at),
            });
        }
    }
    Ok(())
}

/// A cell with blocks stands for its paragraphs and the cells of plain tables in it, at any depth.
pub(crate) fn styled(model: &Model, targets: &[EditTarget]) -> Result<Vec<EditTarget>, ModelError> {
    let whole =
        |target: EditTarget| matches!(target, EditTarget::Cell(at) if holds_blocks(model, at));
    if !targets.iter().copied().any(whole) {
        return Ok(targets.to_vec());
    }
    check_selection(targets)?;
    let mut found = Vec::new();
    for &target in targets {
        let EditTarget::Cell(at) = target else {
            found.push(target);
            continue;
        };
        if !whole(target) {
            found.push(target);
            continue;
        }
        for part in inside(model, at)? {
            let EditTarget::Object(id) = part else {
                continue;
            };
            match model.object(id)? {
                Object::Paragraph(_) => found.push(part),
                Object::Table(table) if !table.has_stories() => {
                    if u64::from(table.rows()) * u64::from(table.columns()) > TABLE_CELLS {
                        return Err(ModelError::ResourceLimit);
                    }
                    let cells = (0..table.rows())
                        .flat_map(|row| (0..table.columns()).map(move |column| (row, column)));
                    found.extend(
                        cells
                            .filter(|&(row, column)| table.is_anchor(row, column))
                            .map(|(row, column)| {
                                EditTarget::Cell(CellAddress {
                                    table: id,
                                    row,
                                    column,
                                })
                            }),
                    );
                }
                _ => {}
            }
        }
    }
    let mut seen = BTreeSet::new();
    found.retain(|target| seen.insert(*target));
    Ok(found)
}

impl Session<'_> {
    /// Inspect a nonempty selection of distinct objects and cell anchors.
    pub fn selection_format(
        &self,
        expected: Version,
        targets: &[EditTarget],
    ) -> Result<SelectionFormat, ModelError> {
        let snapshot = self.checked_snapshot(expected)?;
        let model = snapshot.model();
        check_selection(targets)?;
        let mut seen = BTreeSet::new();
        let mut result: Option<SelectionFormat> = None;
        for target in styled(model, targets)? {
            let style = style_at(model, target)?;
            let bold = match target {
                EditTarget::Cell(at) => table_at(model, at)?
                    .grid()
                    .is_some_and(|grid| grid.is_bold(at.row, at.column)),
                EditTarget::Object(_) => false,
            };
            if !seen.insert((style, bold)) {
                continue;
            }
            let mut format = match style {
                Some(id) => model.resolve_style(id)?,
                None => Format::default(),
            };
            if bold {
                format.bold = Some(true);
            }
            let Some(current) = &mut result else {
                result = Some(format.into());
                continue;
            };
            current.bold.include(format.bold);
            current.italic.include(format.italic);
            current.hidden.include(format.hidden);
            current.font_family.include(format.font_family);
            current
                .font_size_hundredths_pt
                .include(format.font_size_hundredths_pt);
            current.color_rgb.include(format.color_rgb);
            current.highlight_rgb.include(format.highlight_rgb);
            current.script.include(format.script);
        }
        // A cell that only holds pictures has no text format.
        Ok(result.unwrap_or_else(|| Format::default().into()))
    }

    /// Copy the source's style reference, keeping its inheritance and all target content.
    pub fn paint_format(
        &self,
        expected: Version,
        source: EditTarget,
        targets: &[EditTarget],
    ) -> Result<Snapshot, ModelError> {
        let snapshot = self.checked_snapshot(expected)?;
        let model = snapshot.model();
        let first = styled(model, &[source])?.first().copied();
        let style = style_at(model, first.ok_or(ModelError::InvalidLocation)?)?;
        self.apply_style(expected, style, targets)
    }

    /// Assign or clear a document style in one transaction across the selection.
    pub fn apply_style(
        &self,
        expected: Version,
        style: Option<StyleId>,
        targets: &[EditTarget],
    ) -> Result<Snapshot, ModelError> {
        let snapshot = self.checked_snapshot(expected)?;
        let targets = styled(snapshot.model(), targets)?;
        let mut edits = Vec::new();
        edits
            .try_reserve_exact(targets.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        edits.extend(
            targets
                .iter()
                .map(|&target| BatchEdit::Style { target, style }),
        );
        self.document(expected.document)?
            .edit_batch(expected, &edits)
    }
}

#[cfg(test)]
mod tests;
