use super::{PivotFieldKey, PivotItem};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PivotTest {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    /// Both ends included.
    Between,
    NotBetween,
    Begins,
    NotBegins,
    Ends,
    NotEnds,
    Contains,
    NotContains,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PivotTop {
    /// So many items, and all that are equal to the last of them.
    Count,
    /// Items until their sum reaches this percentage of their group.
    Percent,
    /// Items until their sum reaches this amount.
    Sum,
}

/// Which items of a field a report shows, ECMA-376 Part 1 §18.18.59. Amounts are numbers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PivotRule {
    /// Compares the labels as texts without case. `*` and `?` stand for other characters.
    Labels {
        test: PivotTest,
        first: String,
        second: String,
    },
    /// Compares whole days, given as serials of the workbook.
    Dates {
        test: PivotTest,
        first: i32,
        second: i32,
    },
    /// 1 to 4, in every year.
    Quarter(u8),
    /// 1 to 12, in every year.
    Month(u8),
    Values {
        measure: u32,
        test: PivotTest,
        first: PivotItem,
        second: PivotItem,
    },
    Top {
        measure: u32,
        kind: PivotTop,
        bottom: bool,
        amount: PivotItem,
    },
}

impl PivotRule {
    /// The value whose totals the rule compares.
    pub fn measure(&self) -> Option<u32> {
        match self {
            Self::Values { measure, .. } | Self::Top { measure, .. } => Some(*measure),
            _ => None,
        }
    }

    pub(super) fn valid(&self, measures: usize) -> bool {
        use PivotTest::*;
        let ordered = |test: &PivotTest| {
            !matches!(
                test,
                Begins | NotBegins | Ends | NotEnds | Contains | NotContains
            )
        };
        match self {
            Self::Labels { .. } => true,
            Self::Dates { test, .. } => ordered(test),
            Self::Quarter(part) => (1..=4).contains(part),
            Self::Month(part) => (1..=12).contains(part),
            Self::Values {
                measure,
                test,
                first,
                second,
            } => {
                (*measure as usize) < measures
                    && ordered(test)
                    && first.as_number().is_some()
                    && second.as_number().is_some()
            }
            Self::Top {
                measure, amount, ..
            } => (*measure as usize) < measures && amount.as_number().is_some_and(|n| n >= 0.),
        }
    }
}

/// A rule for the items of a field in the rows or columns.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotLimit {
    pub field: PivotFieldKey,
    pub rule: PivotRule,
}

/// Sorts the items of a field by their totals of a value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotSortKey {
    pub measure: u32,
    /// The line of the other axis that holds the totals, by its items. Empty for the grand total.
    pub line: Vec<(PivotFieldKey, PivotItem)>,
}
