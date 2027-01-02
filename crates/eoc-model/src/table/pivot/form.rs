use super::{PivotAxis, PivotFunction, PivotLayout, valid_label};

/// How a row field shares rows and columns with the field below it, ECMA-376 Part 1 §18.10.1.69.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PivotForm {
    /// Each item has a heading row and the next field continues in the same column.
    #[default]
    Compact,
    /// Each item has a heading row and the next field has its own column.
    Outline,
    /// The first member stands on the row of its item.
    Tabular,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PivotSort {
    #[default]
    Ascending,
    Descending,
    /// The stored order. Keys that appear later follow at the end.
    Manual,
}

/// Texts of an Excel report layout. A text that is None leaves its cell empty.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PivotReport {
    /// Several values without a column field have a heading row of their own.
    pub values_row: bool,
    /// Dates inside the label of a subtotal count from 1904.
    pub excel1904: bool,
    pub rows: Option<String>,
    pub columns: Option<String>,
    pub values: Option<String>,
    /// Used where the layout has no `grand_total_caption`.
    pub grand_total: Option<String>,
    pub blank: Option<String>,
    /// Shown by a report filter without a selection.
    pub all: Option<String>,
    /// Shown by a report filter with several selected items.
    pub several: Option<String>,
    /// Texts before and after the item in the label of its subtotal.
    pub subtotal: Option<[String; 2]>,
    /// The heading of a grand total column for the value with this caption.
    pub totals: Vec<(String, String)>,
    /// The words for chosen subtotals. A function that is not here has its English one.
    pub functions: Vec<(PivotFunction, String)>,
    /// What follows the item in the chosen subtotals of stacked values, by the place of the value.
    pub stacked: Vec<(PivotFunction, u32, String)>,
}

impl PivotReport {
    pub(super) fn valid(&self, layout: &PivotLayout) -> bool {
        let texts = [
            &self.rows,
            &self.columns,
            &self.values,
            &self.grand_total,
            &self.blank,
            &self.all,
            &self.several,
        ];
        let stacked = layout
            .stack()
            .is_some_and(|stack| stack.axis == PivotAxis::Rows);
        (!layout.rows.is_empty() || stacked)
            && !layout.values.is_empty()
            && texts.into_iter().flatten().all(|s| valid_label(s))
            && self.totals.iter().all(|(_, text)| valid_label(text))
            && self.functions.iter().all(|(_, text)| valid_label(text))
            && self.stacked.iter().all(|(.., text)| valid_label(text))
            && !self
                .subtotal
                .iter()
                .flatten()
                .any(|s| s.contains('\0') || s.len() > 32_767)
    }
}
