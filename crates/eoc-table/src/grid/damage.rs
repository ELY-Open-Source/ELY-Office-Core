use super::{GridCell, GridLayout, Result};
use eoc_model::ChangeSet;

impl GridLayout<'_> {
    /// Indexes of the visible cells whose pixels can differ from `base`, for the same fonts and text style.
    /// `None` means that the whole view has to be painted.
    pub fn changed_since(&self, base: &GridLayout<'_>) -> Result<Option<Vec<usize>>> {
        if !self.same_view(base) || !self.same_sheet(base)? {
            return Ok(None);
        }
        let changed = self.visible.iter().zip(&base.visible).enumerate();
        Ok(Some(
            changed
                .filter(|(_, (cell, old))| !self.same_look(base, cell, old))
                .map(|(index, _)| index)
                .collect(),
        ))
    }

    fn same_view(&self, base: &GridLayout<'_>) -> bool {
        let placed = |cell: &GridCell, old: &GridCell| {
            cell.address == old.address
                && cell.pane == old.pane
                && cell.bounds == old.bounds
                && cell.clip == old.clip
        };
        self.snapshot.origin() == base.snapshot.origin()
            && self.sheet == base.sheet
            && self.viewport == base.viewport
            && self.scale == base.scale
            && self.split == base.split
            && self.locale == base.locale
            && self.date_system == base.date_system
            && self.visible.len() == base.visible.len()
            && self
                .visible
                .iter()
                .zip(&base.visible)
                .all(|(cell, old)| placed(cell, old))
    }

    /// Formatting that cells share. A change there is not traced to single cells.
    fn same_sheet(&self, base: &GridLayout<'_>) -> Result<bool> {
        let (new, old) = (self.snapshot.model(), base.snapshot.model());
        if new.object_style(self.sheet)? != old.object_style(self.sheet)?
            || new.text_formats(self.sheet)? != old.text_formats(self.sheet)?
            || self.table.document_layout() != base.table.document_layout()
        {
            return Ok(false);
        }
        let changes = ChangeSet::between(old, new);
        Ok(!changes.theme && changes.styles.is_empty())
    }

    fn same_look(&self, base: &GridLayout<'_>, cell: &GridCell, old: &GridCell) -> bool {
        let at = cell.address;
        let (row, column) = (at.row, at.column);
        let (table, before) = (self.table, base.table);
        let bold = |grid: Option<&eoc_model::WorksheetGrid>| {
            grid.is_some_and(|grid| grid.is_bold(row, column))
        };
        let look = |grid: Option<&eoc_model::WorksheetGrid>| {
            grid.and_then(|grid| grid.look(row, column)).cloned()
        };
        cell == old
            && table.cell(row, column) == before.cell(row, column)
            && table.same_value(before, row, column)
            && table.number_format(row, column) == before.number_format(row, column)
            && bold(table.grid()) == bold(before.grid())
            && look(table.grid()) == look(before.grid())
            && table.rich_text(row, column) == before.rich_text(row, column)
            // A formula shows its result, or the cached one of its file while none is known.
            && self.snapshot.result(at) == base.snapshot.result(at)
            && self.snapshot.model().formula_cache(at) == base.snapshot.model().formula_cache(at)
    }
}
