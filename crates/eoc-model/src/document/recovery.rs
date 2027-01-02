use std::collections::BTreeMap;
use std::mem;
use std::sync::Arc;

use super::{Content, ContentId, Document, Snapshot, text};
use crate::{CellAddress, CellValue, ChangeSet, Model, ModelError, Object, ObjectId};

fn replay(
    model: &mut Model,
    cells: impl IntoIterator<Item = (CellAddress, CellValue)>,
) -> Result<(), ModelError> {
    let mut sheets = BTreeMap::<ObjectId, crate::Table>::new();
    for (at, value) in cells {
        let sheet = match sheets.entry(at.table) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let Object::Table(sheet) = model.object(at.table)? else {
                    return Err(ModelError::InvalidCell(at));
                };
                entry.insert(sheet.clone())
            }
        };
        sheet
            .set_value(at.row, at.column, value)
            .map_err(|_| ModelError::InvalidCell(at))?;
    }
    for (id, sheet) in sheets {
        model.replace(id, Object::Table(sheet))?;
    }
    Ok(())
}

impl Snapshot {
    /// The cell inputs that turn `base` into this snapshot, or `None` when they alone cannot.
    pub fn cells_since(
        &self,
        base: &Snapshot,
        limit: usize,
    ) -> Result<Option<Vec<(CellAddress, CellValue)>>, ModelError> {
        if self.version.document != base.version.document {
            return Err(ModelError::WrongDocument);
        }
        let (before, after) = (base.model(), self.model());
        if before.word_settings != after.word_settings
            || before.document_language != after.document_language
            || before.document_format != after.document_format
        {
            return Ok(None);
        }
        let changes = ChangeSet::between(before, after);
        if changes.cells.len() > limit
            || changes.workbook
            || changes.theme
            || changes.protection
            || !(changes.inserted.is_empty()
                && changes.removed.is_empty()
                && changes.reordered.is_empty()
                && changes.styles.is_empty()
                && changes.slides.is_empty()
                && changes.comments.is_empty()
                && changes.external.is_empty())
        {
            return Ok(None);
        }
        let mut cells = Vec::new();
        cells
            .try_reserve_exact(changes.cells.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        for at in changes.cells.iter() {
            let Object::Table(sheet) = after.object(at.table)? else {
                return Ok(None);
            };
            cells.push((at, sheet.value(at.row, at.column)));
        }
        let mut copy = before.fork();
        if replay(&mut copy, cells.iter().cloned()).is_err()
            || !ChangeSet::between(&copy, after).is_empty()
        {
            return Ok(None);
        }
        Ok(Some(cells))
    }
}

/// Stands for a saved content of a recovered document. Even an empty one is in no file yet.
const UNSAVED: u64 = u64::MAX;

impl ContentId {
    pub(super) fn is_unsaved(self) -> bool {
        self.generation == UNSAVED
    }
}

impl Document {
    pub fn replay_cells(
        &self,
        base: &Snapshot,
        cells: Vec<(CellAddress, CellValue)>,
    ) -> Result<Snapshot, ModelError> {
        self.edit(base.version(), |tx| replay(tx.0, cells))
    }

    /// Start a new history at the recovered content, which no file holds yet.
    pub fn mark_recovered(&self) -> Result<Snapshot, ModelError> {
        self.require_write()?;
        let mut state = self.state()?;
        let current = state.current.clone();
        let nothing = Content {
            typing: None,
            paths: text::Paths::new(),
            id: ContentId {
                document: current.version.document,
                generation: UNSAVED,
            },
            model: Arc::new(Model::default()),
            held: current.content.held.next(),
        };
        let retired = (
            mem::take(&mut state.undo),
            mem::take(&mut state.redo),
            mem::replace(&mut state.saved, nothing),
        );
        drop(state);
        drop(retired);
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Table, Worksheet};

    fn book() -> (Document, ObjectId) {
        let mut model = Model::default();
        let id = model
            .insert(Object::Table(Table::new(4, 4).unwrap()))
            .unwrap();
        let sheet = Worksheet {
            name: "1".into(),
            visibility: Default::default(),
            protection: Default::default(),
        };
        model.set_sheet(id, sheet).unwrap();
        (Document::new(model).unwrap(), id)
    }

    fn write(document: &Document, at: CellAddress, value: CellValue) -> Snapshot {
        let base = document.snapshot().unwrap();
        document
            .edit(base.version(), |tx| replay(tx.0, [(at, value)]))
            .unwrap()
    }

    #[test]
    fn a_cell_delta_covers_inputs_only_and_stops_at_its_limit() {
        let (document, table) = book();
        let base = document.snapshot().unwrap();
        let at = |row, column| CellAddress { table, row, column };
        write(&document, at(0, 0), CellValue::Number(1.));
        let last = write(&document, at(2, 1), CellValue::Formula("=A1".into()));
        let cells = last.cells_since(&base, 2).unwrap().unwrap();
        assert_eq!(
            cells,
            [
                (at(0, 0), CellValue::Number(1.)),
                (at(2, 1), CellValue::Formula("=A1".into())),
            ]
        );
        assert_eq!(last.cells_since(&base, 1).unwrap(), None);
        let more = document
            .edit(last.version(), |tx| {
                tx.insert(Object::Paragraph("2".into())).map(drop)
            })
            .unwrap();
        assert_eq!(more.cells_since(&base, 2).unwrap(), None);
        let (other, _) = book();
        assert_eq!(
            other.snapshot().unwrap().cells_since(&base, 2),
            Err(ModelError::WrongDocument)
        );
    }

    #[test]
    fn recovered_content_is_unsaved_until_a_save_and_has_no_older_history() {
        let (document, table) = book();
        let at = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        write(&document, at, CellValue::Number(1.));
        let current = document.mark_recovered().unwrap();
        assert!(document.is_modified().unwrap());
        assert!(document.needs_write(&current).unwrap());
        assert!(!document.can_undo(current.version()).unwrap());
        document.mark_saved(&current).unwrap();
        assert!(!document.is_modified().unwrap());
    }

    #[test]
    fn an_empty_recovered_document_is_unsaved_too() {
        let document = Document::new(Model::default()).unwrap();
        let current = document.mark_recovered().unwrap();
        assert!(document.is_modified().unwrap());
        assert!(document.save_state().unwrap().modified);
        assert!(document.needs_write(&current).unwrap());
        document.mark_saved(&current).unwrap();
        assert!(!document.is_modified().unwrap());
    }
}
