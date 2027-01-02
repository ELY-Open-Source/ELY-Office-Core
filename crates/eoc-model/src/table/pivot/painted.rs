use super::{PivotFieldKey, PivotItem};

/// A part of a report without regard to its items, ECMA-376 Part 1 §18.18.58.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PivotRegion {
    All,
    /// The corner above the row labels.
    Origin,
    /// The top row beside the heading of the columns.
    TopRight,
    /// The heading of a field.
    Button(PivotFieldKey),
    Cells,
}

/// Cells that somebody has formatted by hand. Their look follows the items they belong to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotPaint {
    /// The place in the list of the file, which holds the look itself.
    pub place: u32,
    pub region: PivotRegion,
    pub labels: bool,
    pub values: bool,
    /// Only the total of all rows or of all columns.
    pub grand_row: bool,
    pub grand_column: bool,
    /// Items by field. A field without items stands for all of them, new ones too.
    pub picks: Vec<(PivotFieldKey, Vec<PivotItem>)>,
    /// Places of values. Empty for all.
    pub measures: Vec<u32>,
}
