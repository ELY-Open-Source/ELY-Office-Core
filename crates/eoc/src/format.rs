use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use crate::model::{
    Cell, CellAddress, Format, Model, ModelError, Object, Snapshot, StyleId, Table, Transaction,
    Version,
};
use crate::{EditTarget, Session};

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
    pub font_family: Mixed<String>,
    pub font_size_hundredths_pt: Mixed<NonZeroU32>,
    pub color_rgb: Mixed<[u8; 3]>,
}

impl From<Format> for SelectionFormat {
    fn from(format: Format) -> Self {
        Self {
            bold: Mixed::Uniform(format.bold),
            italic: Mixed::Uniform(format.italic),
            font_family: Mixed::Uniform(format.font_family),
            font_size_hundredths_pt: Mixed::Uniform(format.font_size_hundredths_pt),
            color_rgb: Mixed::Uniform(format.color_rgb),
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

fn set_style(
    tx: &mut Transaction<'_>,
    style: Option<StyleId>,
    targets: &[EditTarget],
) -> Result<(), ModelError> {
    check_selection(targets)?;
    if let Some(id) = style {
        tx.model().style(id)?;
    }
    // Stage one persistent table per sheet so validation and replacement run once.
    let mut tables = BTreeMap::new();
    for &target in targets {
        match target {
            EditTarget::Object(id) => {
                if tx.model().object_style(id)? != style {
                    tx.set_style(id, style)?;
                    continue;
                }
            }
            EditTarget::Cell(at) => {
                let table = table_at(tx.model(), at)?;
                let old = table.cell(at.row, at.column);
                if old.and_then(|cell| cell.style) != style {
                    let cell = Cell {
                        style,
                        ..old.cloned().unwrap_or_default()
                    };
                    tables
                        .entry(at.table)
                        .or_insert_with(|| table.clone())
                        .set(at.row, at.column, cell)
                        .map_err(|_| ModelError::InvalidCell(at))?;
                    continue;
                }
            }
        }
        // The transaction's change set omits targets that already have this style.
        tx.model().check_edit_target(target)?;
    }
    for (id, table) in tables {
        tx.replace(id, Object::Table(table))?;
    }
    Ok(())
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
        for &target in targets {
            let style = style_at(model, target)?;
            if !seen.insert(style) {
                continue;
            }
            let format = match style {
                Some(id) => model.resolve_style(id)?,
                None => Format::default(),
            };
            let Some(current) = &mut result else {
                result = Some(format.into());
                continue;
            };
            current.bold.include(format.bold);
            current.italic.include(format.italic);
            current.font_family.include(format.font_family);
            current
                .font_size_hundredths_pt
                .include(format.font_size_hundredths_pt);
            current.color_rgb.include(format.color_rgb);
        }
        result.ok_or(ModelError::InvalidLocation)
    }

    /// Copy the source's style reference, keeping its inheritance and all target content.
    pub fn paint_format(
        &self,
        expected: Version,
        source: EditTarget,
        targets: &[EditTarget],
    ) -> Result<Snapshot, ModelError> {
        self.document(expected.document)?.edit(expected, |tx| {
            let style = style_at(tx.model(), source)?;
            set_style(tx, style, targets)
        })
    }

    /// Assign or clear a document style in one transaction across the selection.
    pub fn apply_style(
        &self,
        expected: Version,
        style: Option<StyleId>,
        targets: &[EditTarget],
    ) -> Result<Snapshot, ModelError> {
        self.document(expected.document)?
            .edit(expected, |tx| set_style(tx, style, targets))
    }
}

#[cfg(test)]
mod tests;
