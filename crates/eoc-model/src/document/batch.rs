use std::collections::BTreeMap;
use std::ops::Range;

use super::{Document, EditTarget, Snapshot, Transaction, Version, text::replacement_size};
use crate::{Cell, Model, ModelError, Object, StyleId};

/// One change relative to the version passed to [`Document::edit_batch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchEdit<'a> {
    /// Replace whole graphemes in the original text at the given UTF-8 byte range.
    Text {
        target: EditTarget,
        bytes: Range<usize>,
        value: &'a str,
    },
    /// Assign or clear (`None`) a style once per target, independently of its text edits.
    Style {
        target: EditTarget,
        style: Option<StyleId>,
    },
}

#[derive(Default)]
struct Batch<'a> {
    text: BTreeMap<EditTarget, Vec<(Range<usize>, &'a str)>>,
    styles: BTreeMap<EditTarget, Option<StyleId>>,
}

impl<'a> Batch<'a> {
    fn prepare(model: &Model, edits: &[BatchEdit<'a>]) -> Result<Self, ModelError> {
        if edits.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        let mut batch = Self::default();
        for edit in edits {
            match edit {
                BatchEdit::Text {
                    target,
                    bytes,
                    value,
                } => {
                    let group = batch.text.entry(*target).or_default();
                    group
                        .try_reserve(1)
                        .map_err(|_| ModelError::ResourceLimit)?;
                    group.push((bytes.clone(), *value));
                }
                BatchEdit::Style { target, style } => {
                    if batch.styles.insert(*target, *style).is_some() {
                        return Err(match *target {
                            EditTarget::Object(_) => ModelError::InvalidLocation,
                            EditTarget::Cell(at) => ModelError::DuplicateCell(at),
                        });
                    }
                }
            }
        }
        for (&target, &style) in &batch.styles {
            if let Some(id) = style {
                model.style(id)?;
            }
            model.check_edit_target(target)?;
        }
        for (&target, group) in &mut batch.text {
            let before = target.text(model)?;
            model.check_edit_target(target)?;
            group.sort_unstable_by_key(|(range, _)| range.start);
            replacement_size(before, group)?;
        }
        Ok(batch)
    }

    fn apply(self, tx: &mut Transaction<'_>) -> Result<(), ModelError> {
        for (target, group) in self.text {
            tx.replace_utf8(target, &group)?;
        }
        // Stage each table after text replacement so styling preserves the new cell values.
        let mut tables = BTreeMap::new();
        for (target, style) in self.styles {
            match target {
                EditTarget::Object(id) => tx.set_style(id, style)?,
                EditTarget::Cell(at) => {
                    let Object::Table(table) = tx.model().object(at.table)? else {
                        return Err(ModelError::InvalidCell(at));
                    };
                    let old = table.cell(at.row, at.column);
                    if old.and_then(|cell| cell.style) == style {
                        continue;
                    }
                    let cell = Cell {
                        style,
                        ..old.cloned().unwrap_or_default()
                    };
                    tables
                        .entry(at.table)
                        .or_insert_with(|| table.clone())
                        .set(at.row, at.column, cell)
                        .map_err(|_| ModelError::InvalidCell(at))?;
                }
            }
        }
        for (id, table) in tables {
            tx.replace(id, Object::Table(table))?;
        }
        Ok(())
    }
}

impl Document {
    /// Commit a nonempty batch atomically. Disjoint ranges with distinct starts may touch.
    pub fn edit_batch(
        &self,
        expected: Version,
        edits: &[BatchEdit<'_>],
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| Batch::prepare(tx.model(), edits)?.apply(tx))
    }
}
