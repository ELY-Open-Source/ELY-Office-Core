use super::*;
use eoc_model::memory::{Category, Stage};

// Reserve ahead while a large workbook is indexed, instead of once at the end.
const BLOCK: usize = 4096;
pub(super) const RETAINED_TEXT: usize = 64 * 1024;

impl Calculator {
    fn footprint(&self) -> u64 {
        let cells =
            self.dirty.len() + self.volatile.len() + self.tables.len() + 2 * self.owners.len();
        let spills = self.spills.len() * size_of::<(Address, CellRange)>();
        let bytes = self.formulas.bytes() + self.trees + self.index.bytes();
        (bytes + cells * size_of::<Address>() + spills) as u64
    }

    pub(super) fn settle(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        let bytes = self.footprint();
        if let Some(scope) = snapshot.scope()
            && bytes > self.room.bytes()
        {
            let more = scope.reserve(Category::Index, bytes - self.room.bytes());
            self.room.merge(more.map_err(ModelError::Memory)?);
        }
        self.room.shrink(bytes);
        Ok(())
    }

    pub(super) fn settle_block(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        if self.formulas.len().is_multiple_of(BLOCK) {
            self.settle(snapshot)?;
        }
        Ok(())
    }

    pub(super) fn reset(&mut self) {
        *self = Self {
            mode_override: self.mode_override,
            parallelism: self.parallelism,
            block_size: self.block_size,
            iteration: self.iteration,
            locale_override: self.locale_override,
            code_page_override: self.code_page_override,
            file: self.file.take(),
            watch: self.watch.take(),
            scenario_document: self.scenario_document,
            temporary_tables: std::mem::take(&mut self.temporary_tables),
            scenarios: std::mem::take(&mut self.scenarios),
            ..Self::default()
        };
    }

    /// Drop the parsed formulas and dependencies. The next calculation rebuilds them from the workbook.
    pub fn release(&mut self) {
        let dirty = std::mem::take(&mut self.dirty);
        self.reset();
        self.dirty = dirty;
    }

    pub(super) fn trim(&mut self, snapshot: &Snapshot) {
        self.fill_buffer.clear();
        self.fill_buffer.shrink_to(RETAINED_TEXT);
        let pressure = snapshot.scope().and_then(|s| s.ledger().pressure());
        if pressure >= Some(Stage::RebuildableCaches) {
            self.release();
        } else {
            self.room.shrink(self.footprint());
        }
    }
}
