use super::PivotLayout;
use crate::CellRange;

/// What stays of a source whose worksheet is gone. The report goes on with its records.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotLost {
    /// The name of the worksheet. None when only the name of a table or of cells is known.
    pub sheet: Option<String>,
    /// The file also links to another workbook for it. A worksheet here with its name is not the source.
    pub linked: bool,
    /// The number formats of the source columns, which slicers show.
    pub formats: Vec<Option<String>>,
}

impl PivotLayout {
    /// Whether two reports read the same cells, also when these are gone.
    pub fn same_source(&self, other: &Self) -> bool {
        let place = |layout: &Self| CellRange {
            table: self.source.table,
            ..layout.source
        };
        let same = match (&self.lost, &other.lost) {
            (None, None) => self.source == other.source,
            (Some(a), Some(b)) => {
                (&a.sheet, a.linked) == (&b.sheet, b.linked) && place(self) == place(other)
            }
            _ => false,
        };
        same && self.source_name == other.source_name
    }
}
