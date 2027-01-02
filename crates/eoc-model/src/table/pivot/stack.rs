use super::{PivotAxis, PivotForm, PivotLayout};

/// Several values that stand on an axis like the items of a field, ECMA-376 Part 1 §18.10.1.73.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PivotStack {
    /// Rows or columns.
    pub axis: PivotAxis,
    /// How many fields of the axis stand outside the values.
    pub position: u32,
    /// Applies to rows, as the form of a field does.
    pub form: PivotForm,
}

impl PivotLayout {
    /// Where the values stand like a field. None when each column has one column for every value.
    pub fn stack(&self) -> Option<PivotStack> {
        // A single value needs no place.
        self.stack.filter(|_| self.values.len() > 1)
    }

    pub(super) fn stack_fits(&self) -> bool {
        let Some(stack) = self.stack else { return true };
        let position = stack.position as usize;
        self.report.is_some()
            && match stack.axis {
                PivotAxis::Rows => position <= self.rows.len(),
                // Behind all column fields is the usual place.
                PivotAxis::Columns => position < self.columns.len(),
                PivotAxis::Pages => false,
            }
    }
}
