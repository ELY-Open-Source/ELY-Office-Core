use std::sync::Arc;

use super::PivotCache;
use crate::{CellRange, Model, Transaction};

/// A report whose layout is not supported. Its cells and parts stay as they were in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct KeptPivot {
    pub output: CellRange,
    pub source: CellRange,
    /// The table or defined name that the file names instead of `source`.
    pub source_name: Option<String>,
    /// Whether the worksheet of the source is gone. `source` then names that of the report.
    pub lost: bool,
    /// The cache part in the file, which names the source.
    pub part: Arc<str>,
    /// The records the report was made from. None when they could not be read.
    pub cache: Option<Arc<PivotCache>>,
}

impl KeptPivot {
    pub(crate) fn bytes(&self) -> usize {
        let name = self.source_name.as_ref().map_or(0, String::len);
        size_of_val(self) + name + self.part.len()
    }
}

impl Model {
    pub fn kept_pivots(&self) -> &[KeptPivot] {
        self.workbook.kept.as_deref().unwrap_or_default()
    }

    pub fn set_kept_pivots(&mut self, pivots: Vec<KeptPivot>) {
        self.workbook.kept = (!pivots.is_empty()).then(|| Arc::from(pivots));
    }
}

impl Transaction<'_> {
    /// Their sources follow edits of the workbook. The reports themselves cannot change.
    pub fn set_kept_pivots(&mut self, pivots: Vec<KeptPivot>) {
        self.0.set_kept_pivots(pivots);
    }
}
