use super::{PivotFunction, PivotItem};

/// A field of a layout: its source field and, for a group beside that field, the name of the group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotFieldKey {
    pub field: u32,
    pub name: Option<String>,
}

/// The line of a base field that the others are compared with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PivotBase {
    Item(PivotItem),
    Previous,
    Next,
}

/// How a value is shown in relation to others of its report, ECMA-376 Part 1 §18.18.70 and MS-XLSX §2.6.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PivotShow {
    PercentOfRow,
    PercentOfColumn,
    PercentOfTotal,
    Index,
    PercentOfParentRow,
    PercentOfParentColumn,
    PercentOfParent(PivotFieldKey),
    Running(PivotFieldKey),
    PercentOfRunning(PivotFieldKey),
    RankAscending(PivotFieldKey),
    RankDescending(PivotFieldKey),
    Difference(PivotFieldKey, PivotBase),
    PercentOf(PivotFieldKey, PivotBase),
    PercentDifference(PivotFieldKey, PivotBase),
}

impl PivotShow {
    pub fn base_mut(&mut self) -> Option<&mut PivotFieldKey> {
        match self {
            Self::PercentOfParent(key)
            | Self::Running(key)
            | Self::PercentOfRunning(key)
            | Self::RankAscending(key)
            | Self::RankDescending(key)
            | Self::Difference(key, _)
            | Self::PercentOf(key, _)
            | Self::PercentDifference(key, _) => Some(key),
            Self::PercentOfRow
            | Self::PercentOfColumn
            | Self::PercentOfTotal
            | Self::Index
            | Self::PercentOfParentRow
            | Self::PercentOfParentColumn => None,
        }
    }

    /// The field whose lines are compared with each other.
    pub fn base(&self) -> Option<&PivotFieldKey> {
        match self {
            Self::PercentOfParent(key)
            | Self::Running(key)
            | Self::PercentOfRunning(key)
            | Self::RankAscending(key)
            | Self::RankDescending(key)
            | Self::Difference(key, _)
            | Self::PercentOf(key, _)
            | Self::PercentDifference(key, _) => Some(key),
            Self::PercentOfRow
            | Self::PercentOfColumn
            | Self::PercentOfTotal
            | Self::Index
            | Self::PercentOfParentRow
            | Self::PercentOfParentColumn => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotMeasure {
    pub field: u32,
    pub function: PivotFunction,
    pub caption: String,
    /// None shows the value itself. Anything else needs a layout with a `report`.
    pub show: Option<PivotShow>,
    /// The number format of the values. None leaves the cells as they are.
    pub format: Option<String>,
}

impl PivotMeasure {
    pub fn new(field: u32, function: PivotFunction, caption: impl Into<String>) -> Self {
        Self {
            field,
            function,
            caption: caption.into(),
            show: None,
            format: None,
        }
    }
}
