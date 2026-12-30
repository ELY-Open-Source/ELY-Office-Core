use std::collections::BTreeMap;

use super::{Table, TableError};

const MAX_WIDTH_BYTES: usize = 256 * 1024 * 1024;

pub(super) fn reserve_widths(count: usize) -> Result<Vec<u32>, TableError> {
    if count > MAX_WIDTH_BYTES / size_of::<u32>() {
        return Err(TableError::ResourceLimit);
    }
    let mut widths = Vec::new();
    widths
        .try_reserve_exact(count)
        .map_err(|_| TableError::ResourceLimit)?;
    Ok(widths)
}

#[derive(Clone, Copy, Default)]
struct Boundary {
    suffix: u64,
    required: u64,
}

impl Table {
    /// All widths are in twips. Each minimum covers the whole anchor including margins and nested content.
    pub fn column_widths(
        &self,
        available: u32,
        minimum: &BTreeMap<(u32, u32), u32>,
    ) -> Result<Vec<u32>, TableError> {
        let layout = self.document_layout();
        let grid = layout.map_or(&[][..], |layout| layout.widths.as_slice());
        let fixed = layout.is_some_and(|layout| layout.fixed) && !grid.is_empty();
        let mut spans = BTreeMap::new();
        for (&(row, column), &width) in minimum {
            self.check_anchor(row, column)?;
            if !fixed && width > 0 {
                let end = column + self.cell(row, column).map_or(1, |cell| cell.column_span);
                let value = spans.entry((column as usize, end as usize)).or_insert(0);
                *value = width.max(*value);
            }
        }
        let count = self.columns as usize;
        if fixed {
            let mut result = reserve_widths(count)?;
            result.extend_from_slice(grid);
            return Ok(result);
        }
        if available == 0 {
            return Err(TableError::InvalidLayout);
        }
        if count >= MAX_WIDTH_BYTES / (size_of::<Boundary>() + size_of::<u32>()) {
            return Err(TableError::ResourceLimit);
        }
        let mut widths = reserve_widths(count)?;
        let mut bounds = Vec::new();
        bounds
            .try_reserve_exact(count + 1)
            .map_err(|_| TableError::ResourceLimit)?;
        bounds.resize(count + 1, Boundary::default());

        // Each span constrains the distance between two boundaries, even across overlapping spans on different rows.
        let starting = |i| spans.range((i, 0)..=(i, count));
        for i in (0..count).rev() {
            let mut suffix = 1 + bounds[i + 1].suffix;
            for (&(_, end), &width) in starting(i) {
                suffix = suffix.max(u64::from(width) + bounds[end].suffix);
            }
            bounds[i].suffix = suffix;
        }
        let target = u64::from(available).max(bounds[0].suffix);
        let weight = |i| u64::from(grid.get(i).copied().unwrap_or(1));
        let total: u64 = (0..count).map(weight).sum();
        let mut prefix = 0;
        let mut used = 0;
        for i in 0..count {
            for (&(_, end), &width) in starting(i) {
                bounds[end].required = bounds[end].required.max(used + u64::from(width));
            }
            // Round cumulative widths once and reserve enough space on both sides of this boundary.
            prefix += weight(i);
            let ideal = (u128::from(target) * u128::from(prefix) + u128::from(total / 2))
                / u128::from(total);
            let next = bounds[i + 1];
            let capacity = (count - i - 1) as u64 * u64::from(u32::MAX);
            let low = (used + 1)
                .max(next.required)
                .max(target.saturating_sub(capacity));
            let high = (target - next.suffix).min(used + u64::from(u32::MAX));
            let at = (ideal as u64).clamp(low, high);
            widths.push((at - used) as u32);
            used = at;
        }
        Ok(widths)
    }
}
