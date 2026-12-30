//! Merge projections use the saved visibility of rows and columns, independent of edit permissions.
use std::ops::Range;

use eoc_model::{GridTracks, WorksheetGrid};
use roxmltree::Node;

use crate::odf::TABLE;
use crate::{Error, Result};

#[derive(Default)]
pub(crate) struct Axis {
    hidden: Vec<(Range<u32>, u32)>,
}

impl Axis {
    fn tracks(tracks: &GridTracks) -> Self {
        let groups = tracks
            .groups()
            .filter_map(|(range, collapsed)| collapsed.then_some(range));
        let mut spans: Vec<_> = tracks
            .hidden()
            .chain(tracks.filtered())
            .chain(groups)
            .collect();
        spans.sort_unstable_by_key(|range| range.start);
        let mut result = Self::default();
        for range in spans {
            result.hide(range);
        }
        result
    }

    // Ranges arrive in physical order. Nested or overlapping collapsed groups count only once.
    pub(crate) fn hide(&mut self, range: Range<u32>) {
        let mut before = 0;
        if let Some((last, previous)) = self.hidden.last_mut() {
            if range.start <= last.end {
                last.end = last.end.max(range.end);
                return;
            }
            before = *previous + last.end - last.start;
        }
        self.hidden.push((range, before));
    }

    fn rank(&self, at: u32) -> u32 {
        let n = self.hidden.partition_point(|(range, _)| range.start < at);
        if n == 0 {
            return at;
        }
        let (range, before) = &self.hidden[n - 1];
        at - before - (at.min(range.end) - range.start)
    }

    pub(crate) fn project(&self, range: Range<u32>) -> Range<u32> {
        self.rank(range.start)..self.rank(range.end)
    }

    pub(crate) fn source(&self, visible: u32) -> u32 {
        let n = self
            .hidden
            .partition_point(|(range, before)| range.start - before <= visible);
        if n == 0 {
            return visible;
        }
        let (range, before) = &self.hidden[n - 1];
        visible + before + (range.end - range.start)
    }

    pub(crate) fn index(&self, at: u32) -> Option<u32> {
        let n = self.hidden.partition_point(|(range, _)| range.start <= at);
        if n == 0 {
            return Some(at);
        }
        let (range, before) = &self.hidden[n - 1];
        (at >= range.end).then(|| at - before - (range.end - range.start))
    }
}

#[derive(Default)]
pub(crate) struct Projection {
    pub(crate) rows: Axis,
    pub(crate) columns: Axis,
}

impl Projection {
    pub(crate) fn new(grid: &WorksheetGrid) -> Self {
        Self {
            rows: Axis::tracks(&grid.rows),
            columns: Axis::tracks(&grid.columns),
        }
    }

    pub(crate) fn intersects(&self, rows: Range<u32>, columns: Range<u32>) -> bool {
        !self.rows.project(rows).is_empty() && !self.columns.project(columns).is_empty()
    }
}

// ODF 1.4 Part 3 §19.754 includes both explicitly collapsed and filtered tracks.
pub(crate) fn odf_visible(node: Node<'_, '_>, sheet: Node<'_, '_>) -> Result<bool> {
    let mut shown = match node.attribute((TABLE, "visibility")).map(str::trim) {
        None | Some("visible") => true,
        Some("collapse" | "filter") => false,
        _ => return Err(Error::InvalidXml),
    };
    for parent in node.ancestors().skip(1).take_while(|&n| n != sheet) {
        if matches!(
            parent.tag_name().name(),
            "table-column-group" | "table-row-group"
        ) {
            match parent.attribute((TABLE, "display")).map(str::trim) {
                None | Some("true" | "1") => {}
                Some("false" | "0") => shown = false,
                _ => return Err(Error::InvalidXml),
            }
        }
    }
    Ok(shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_and_ranges_exclude_hidden_or_collapsed_tracks_once() -> Result<()> {
        let mut tracks = GridTracks::default();
        tracks.set_hidden(0..2, true)?;
        tracks.set_hidden(4..6, true)?;
        tracks.set_group(1..4, Some(true))?;
        tracks.set_group(2..3, Some(true))?;
        tracks.set_group(8..9, Some(false))?;
        tracks.set_hidden(10..11, true)?;
        let axis = Axis::tracks(&tracks);
        let visible: Vec<_> = (0..12).filter(|&i| !tracks.is_hidden(i)).collect();
        assert_eq!(visible, [6, 7, 8, 9, 11]);
        for (index, &source) in visible.iter().enumerate() {
            assert_eq!(axis.source(index as u32), source);
        }
        for start in 0..12 {
            let index = visible.iter().position(|&i| i == start).map(|v| v as u32);
            assert_eq!(axis.index(start), index);
            for end in start..=12 {
                let count = |x| visible.iter().filter(|&&i| i < x).count() as u32;
                assert_eq!(axis.project(start..end), count(start)..count(end));
            }
        }
        Ok(())
    }
}
