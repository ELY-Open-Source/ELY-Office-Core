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
    preferred_suffix: u64,
    required: u64,
    preferred: Option<u64>,
    planned: u64,
}

#[derive(Clone, Copy, Default)]
struct Span {
    minimum: u32,
    preferred: u32,
}

fn share(width: u64, weight: u64, total: u64) -> u64 {
    let denominator = u128::from(total);
    ((u128::from(width) * u128::from(weight) + denominator / 2) / denominator) as u64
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
        let fixed = layout.is_some_and(|layout| layout.fixed);
        let count = self.columns as usize;
        let specified = layout
            .and_then(|l| l.preferred_width)
            .and_then(|w| w.resolve(available))
            .filter(|&w| w > 0);
        let missing = count - grid.iter().filter(|&&n| n != 0).count();
        let mut spans = BTreeMap::<(usize, usize), Span>::new();
        let extent = |row, column| {
            let end = column + self.cell(row, column).map_or(1, |cell| cell.column_span);
            (column as usize, end as usize)
        };
        for (&(row, column), &width) in minimum {
            self.check_anchor(row, column)?;
            if !fixed && width > 0 {
                let entry = spans.entry(extent(row, column)).or_default();
                entry.minimum = entry.minimum.max(width);
            }
        }
        if fixed
            && missing == 0
            && specified.is_none()
            && layout.is_none_or(|l| l.cells.values().all(|cell| cell.preferred_width.is_none()))
        {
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
        let known: u64 = grid.iter().map(|&w| u64::from(w)).sum();
        let mut target = specified.map_or_else(
            || {
                if fixed && missing == 0 {
                    known
                } else {
                    u64::from(available)
                }
            },
            u64::from,
        );
        if fixed && missing > 0 && specified.is_none() {
            for (i, &width) in grid.iter().enumerate().filter(|&(_, &w)| w > 0) {
                spans.insert(
                    (i, i + 1),
                    Span {
                        minimum: width,
                        preferred: width,
                    },
                );
            }
        }
        let mut widths = reserve_widths(count)?;
        let mut bounds = Vec::new();
        bounds
            .try_reserve_exact(count + 1)
            .map_err(|_| TableError::ResourceLimit)?;
        bounds.resize(count + 1, Boundary::default());

        // First determine the minimum feasible table width. Cell percentages use this table, not the page.
        for i in (0..count).rev() {
            let mut suffix = 1 + bounds[i + 1].suffix;
            for (&(_, end), span) in spans.range((i, 0)..=(i, count)) {
                suffix = suffix.max(u64::from(span.minimum) + bounds[end].suffix);
            }
            bounds[i].suffix = suffix;
        }
        target = target.max(bounds[0].suffix);
        if let Some(layout) = layout {
            let basis = u32::try_from(target).unwrap_or(u32::MAX);
            for (&(row, column), cell) in &layout.cells {
                if let Some(width) = cell
                    .preferred_width
                    .and_then(|w| w.resolve(basis))
                    .filter(|&w| w > 0)
                {
                    let span = spans.entry(extent(row, column)).or_default();
                    span.preferred = span.preferred.max(width);
                }
            }
        }
        let starting = |i| spans.range((i, 0)..=(i, count));
        for i in (0..count).rev() {
            let mut suffix = 1 + bounds[i + 1].preferred_suffix;
            for (&(_, end), span) in starting(i) {
                let width = u64::from(span.minimum.max(span.preferred));
                suffix = suffix.max(width + bounds[end].preferred_suffix);
            }
            bounds[i].preferred_suffix = suffix;
        }
        // Interpolating every boundary by the same fraction preserves crossing span constraints.
        let requested = bounds[0].preferred_suffix - bounds[0].suffix;
        let free = (target - bounds[0].suffix).min(requested);
        let interpolate = |low: u64, high: u64| {
            low + (u128::from(high - low) * u128::from(free) / u128::from(requested.max(1))) as u64
        };
        for b in &mut bounds {
            b.suffix = if requested == 0 {
                b.preferred_suffix
            } else {
                interpolate(b.suffix, b.preferred_suffix)
            };
        }
        let unspecified = (target.saturating_sub(known) / (missing.max(1) as u64)).max(1);
        let weight = |i| {
            grid.get(i)
                .copied()
                .filter(|&w| w > 0)
                .map_or(unspecified, u64::from)
        };
        let total: u64 = (0..count).map(weight).sum();
        let resolve = |span: &Span| {
            let min = u64::from(span.minimum);
            let desired = u64::from(span.minimum.max(span.preferred));
            if requested == 0 {
                desired
            } else {
                interpolate(min, desired)
            }
        };
        // Reserve disjoint preferred spans before distributing slack, including a narrow last column.
        let preferences = || spans.iter().filter(|(_, span)| span.preferred != 0);
        let mut previous = 0;
        let mut reserved = 0;
        let mut flexible = total;
        for (&(start, end), span) in preferences() {
            if start < previous {
                flexible = 0;
                break;
            }
            previous = end;
            reserved += resolve(span);
            flexible -= (start..end).map(weight).sum::<u64>();
        }
        if flexible > 0 && reserved > 0 && reserved < target {
            let mut fixed_width = 0;
            let mut automatic = 0;
            let mut next = 0;
            for (&(start, end), span) in preferences() {
                for i in next..start {
                    automatic += weight(i);
                    bounds[i + 1].planned =
                        fixed_width + share(target - reserved, automatic, flexible);
                }
                let left = fixed_width + share(target - reserved, automatic, flexible);
                let span_weight = (start..end).map(weight).sum();
                let width = resolve(span);
                let mut partial = 0;
                for i in start..end {
                    partial += weight(i);
                    bounds[i + 1].planned = left + share(width, partial, span_weight);
                }
                fixed_width += width;
                next = end;
            }
        }
        let (mut prefix, mut used, mut origin, mut assigned) = (0_u64, 0_u64, 0_u64, 0_u64);
        for i in 0..count {
            for (&(_, end), span) in starting(i) {
                let size = resolve(span);
                bounds[end].required = bounds[end].required.max(used + size);
                if span.preferred != 0 {
                    bounds[end].preferred =
                        Some(bounds[end].preferred.unwrap_or(0).max(used + size));
                }
            }
            prefix += weight(i);
            let next = bounds[i + 1];
            let ideal = if i + 1 == count {
                target
            } else if next.planned != 0 {
                next.planned
            } else if let Some(at) = next.preferred {
                at
            } else {
                assigned + share(target - assigned, prefix - origin, total - origin)
            };
            let capacity = (count - i - 1) as u64 * u64::from(u32::MAX);
            let low = (used + 1)
                .max(next.required)
                .max(target.saturating_sub(capacity));
            let high = (target - next.suffix).min(used + u64::from(u32::MAX));
            if low > high {
                return Err(TableError::InvalidLayout);
            }
            let at = ideal.clamp(low, high);
            widths.push((at - used) as u32);
            if next.preferred.is_some() {
                origin = prefix;
                assigned = at;
            }
            used = at;
        }
        Ok(widths)
    }
}
