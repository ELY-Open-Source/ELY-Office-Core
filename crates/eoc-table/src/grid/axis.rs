use std::ops::Range;

use eoc_model::{GridTracks, Model, Table};
use eoc_render::{MAX_EMU, RenderError};

use super::{ColumnMetrics, Result, RowLines};

#[derive(Clone, Copy, Debug)]
struct Run {
    first: u32,
    end: u32,
    ordinal: u32,
    offset: u64,
    end_emu: u64,
    size: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Axis {
    runs: Vec<Run>,
    count: u32,
    pub(super) extent: u64,
}

impl Axis {
    pub(crate) fn new(length: u32, tracks: &GridTracks, default_size: u64) -> Result<Self> {
        Self::sized(length, tracks, default_size, |size| size)
    }

    /// Stored sizes pass through the metrics. The default size is already a shown one.
    pub(crate) fn columns(
        model: &Model,
        table: &Table,
        tracks: &GridTracks,
        default_size: u64,
        metrics: &ColumnMetrics,
    ) -> Result<Self> {
        let counted = model.character_widths();
        Self::sized(table.columns(), tracks, default_size, |size| {
            metrics.width(size, counted)
        })
    }

    /// Rows follow the fonts where the metrics know them.
    pub(crate) fn rows(
        length: u32,
        tracks: &GridTracks,
        default_size: u64,
        lines: Option<&RowLines>,
    ) -> Result<Self> {
        let Some(lines) = lines else {
            return Self::new(length, tracks, default_size);
        };
        let fitted = lines.tracks(tracks)?;
        Self::sized(length, &fitted, lines.standard(), |size| lines.height(size))
    }

    fn sized(
        length: u32,
        tracks: &GridTracks,
        default_size: u64,
        shown: impl Fn(u64) -> u64,
    ) -> Result<Self> {
        if default_size == 0 || default_size > MAX_EMU {
            return Err(RenderError::InvalidGrid);
        }
        let mut edges = vec![(0, 0), (length, 0)];
        for (range, _) in tracks.sizes() {
            edges.extend([(range.start, 0), (range.end, 0)]);
        }
        for range in tracks.hidden().chain(tracks.filtered()).chain(
            tracks
                .groups()
                .filter_map(|(s, collapsed)| collapsed.then_some(s)),
        ) {
            edges.extend([(range.start, 1), (range.end, -1)]);
        }
        edges.sort_unstable_by_key(|&(at, _)| at);
        edges.dedup_by(|next, previous| {
            let same = next.0 == previous.0;
            previous.1 += if same { next.1 } else { 0 };
            same
        });
        let mut runs = Vec::new();
        runs.try_reserve(edges.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        let mut first = 0;
        let mut hidden = 0;
        let mut count = 0;
        let mut offset = 0_u64;
        for (end, delta) in edges {
            if hidden == 0 && end > first {
                let size = tracks.size(first).map_or(default_size, &shown);
                let end_emu = u64::from(end - first)
                    .checked_mul(size)
                    .and_then(|v| offset.checked_add(v))
                    .filter(|&v| v <= MAX_EMU)
                    .ok_or(RenderError::InvalidGeometry)?;
                runs.push(Run {
                    first,
                    end,
                    ordinal: count,
                    offset,
                    end_emu,
                    size,
                });
                count += end - first;
                offset = end_emu;
            }
            first = end;
            hidden += delta;
        }
        Ok(Self {
            runs,
            count,
            extent: offset,
        })
    }

    /// The tracks as Excel 16.0.20625 prints them at a percentage: each one takes whole units of
    /// 1/600 inch there. The sizes stay those of a page at full size. See excel_glyph_scale.ps1.
    pub(crate) fn printed(&self, percent: u16) -> Self {
        const UNIT: u64 = 914_400 / 600;
        let percent = u64::from(percent.max(1));
        let mut offset = 0;
        let runs = self.runs.iter().map(|run| {
            let units = (run.size * percent + 50 * UNIT) / (100 * UNIT);
            let size = (units.max(1) * UNIT * 100 + percent / 2) / percent;
            let start = offset;
            offset += u64::from(run.end - run.first) * size;
            Run {
                offset: start,
                end_emu: offset,
                size,
                ..*run
            }
        });
        let runs = runs.collect();
        Self {
            runs,
            count: self.count,
            extent: offset,
        }
    }

    pub(crate) fn edge(&self, index: u32) -> u64 {
        let i = self.runs.partition_point(|run| run.end <= index);
        self.runs.get(i).map_or(self.extent, |run| {
            run.offset + u64::from(index.saturating_sub(run.first)) * run.size
        })
    }

    /// The track at a coordinate, or the one after the last shown track.
    pub(crate) fn at(&self, coordinate: u64) -> u32 {
        let ordinal = self.through(coordinate);
        if ordinal < self.count {
            self.index(ordinal)
        } else {
            self.runs.last().map_or(0, |run| run.end)
        }
    }

    pub(crate) fn shown(&self) -> u32 {
        self.count
    }

    pub(crate) fn through(&self, coordinate: u64) -> u32 {
        let i = self.runs.partition_point(|run| run.end_emu <= coordinate);
        self.runs.get(i).map_or(self.count, |run| {
            run.ordinal + ((coordinate - run.offset) / run.size) as u32
        })
    }

    fn ordinal(&self, coordinate: f64) -> u32 {
        self.through(coordinate as u64)
    }

    pub(crate) fn before(&self, index: u32) -> u32 {
        let i = self.runs.partition_point(|run| run.end <= index);
        self.runs.get(i).map_or(self.count, |run| {
            run.ordinal + index.saturating_sub(run.first)
        })
    }

    // Ordinals skip whole hidden ranges, including when prefetching in reverse.
    pub(crate) fn index(&self, ordinal: u32) -> u32 {
        let i = self.runs.partition_point(|run| run.ordinal <= ordinal);
        let run = self.runs[i - 1];
        run.first + (ordinal - run.ordinal)
    }

    pub(super) fn hit(&self, coordinate: f64) -> Option<u32> {
        if !(0.0..self.extent as f64).contains(&coordinate) {
            return None;
        }
        Some(self.index(self.ordinal(coordinate)))
    }

    pub(super) fn window(&self, interval: Range<f64>, domain: Range<u32>) -> Window {
        let domain = self.before(domain.start)..self.before(domain.end);
        let first = self.ordinal(interval.start).clamp(domain.start, domain.end);
        let end = self
            .ordinal(interval.end.next_down())
            .saturating_add(1)
            .clamp(first, domain.end);
        Window {
            visible: first..end,
            domain,
        }
    }
}

#[derive(Clone)]
pub(super) struct Window {
    pub(super) visible: Range<u32>,
    domain: Range<u32>,
}

impl Window {
    pub(super) fn expand(&self, count: u32) -> Range<u32> {
        if self.visible.is_empty() {
            return self.visible.clone();
        }
        self.visible
            .start
            .saturating_sub(count)
            .max(self.domain.start)
            ..self.visible.end.saturating_add(count).min(self.domain.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_tracks_take_the_units_of_excel_at_every_scale() {
        const UNIT: u64 = 914_400 / 600;
        let answers = include_str!("../../../../tests/excel/look/scaled_tracks.tsv");
        let mut compared = 0;
        for answer in answers.lines().skip(1) {
            let fields: Vec<_> = answer.split('\t').collect();
            let [percent, full, printed] = [1, 2, 3].map(|i| fields[i].parse::<u64>().unwrap());
            let mut tracks = GridTracks::default();
            tracks.set_hidden(2..4, true).unwrap();
            let axis = Axis::new(200, &tracks, full * UNIT).unwrap();
            let page = axis.printed(percent as u16);
            // Rounding adds up to half an EMU for each track.
            let scaled = (page.edge(104) * percent + 50) / 100;
            assert!(scaled.abs_diff(102 * printed * UNIT) <= 102, "{answer}");
            assert_eq!((page.before(104), page.shown()), (102, 198));
            assert_eq!(page.through(page.edge(104)), 102);
            compared += 1;
        }
        assert!(compared > 80, "{compared}");
    }
}
