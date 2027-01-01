use std::ops::Range;

use crate::render::DevicePoint;
use crate::text::{Boundary, Cluster, LineBox, Position, boundary};

/// Four corners in device pixels, clockwise from the start of the text above its line.
pub type Quad = [DevicePoint; 4];

/// One painted line of a cell or a slide's text box and its place in the view.
pub(super) struct Row {
    pub line: LineBox,
    /// Where the byte ranges of the line begin in the edited text.
    pub base: usize,
    /// Device position of the line's start at its top edge.
    pub origin: [f64; 2],
    /// Device pixels for one EMU along the text and across its lines.
    pub along: [f64; 2],
    pub down: [f64; 2],
}

impl Row {
    fn at(&self, [u, v]: [f64; 2]) -> DevicePoint {
        let [x, y] = std::array::from_fn(|i| self.origin[i] + self.along[i] * u + self.down[i] * v);
        DevicePoint { x, y }
    }

    pub fn quad(&self, from: f64, to: f64) -> Quad {
        let height = self.line.thickness as f64;
        [[from, 0.], [to, 0.], [to, height], [from, height]].map(|at| self.at(at))
    }

    /// EMUs along and across this line, or `None` for a line without an area.
    fn local(&self, point: DevicePoint) -> Option<[f64; 2]> {
        let (x, y) = (point.x - self.origin[0], point.y - self.origin[1]);
        let ([a, c], [b, d]) = (self.along, self.down);
        let area = a * d - b * c;
        let local = [(x * d - y * b) / area, (y * a - x * c) / area];
        local.iter().all(|v| v.is_finite()).then_some(local)
    }

    fn edge(&self, text: &str, cluster: &Cluster, at: usize) -> Option<f64> {
        let data = text.get(self.base + cluster.bytes.start..self.base + cluster.bytes.end)?;
        let index = boundary(data, Position::Utf8(at - cluster.bytes.start))?.grapheme;
        let share = index as f64 / cluster.graphemes.len().max(1) as f64;
        let share = if cluster.rtl { 1. - share } else { share };
        Some(cluster.start as f64 + cluster.advance as f64 * share)
    }

    fn spans(&self, text: &str, bytes: &Range<usize>) -> Vec<Quad> {
        let clusters = self.line.clusters.iter().filter(|c| c.advance > 0);
        clusters
            .filter_map(|cluster| {
                let from = bytes.start.max(self.base + cluster.bytes.start) - self.base;
                let to = bytes.end.min(self.base + cluster.bytes.end);
                let to = to.checked_sub(self.base).filter(|&to| from < to)?;
                let edges = [
                    self.edge(text, cluster, from)?,
                    self.edge(text, cluster, to)?,
                ];
                Some(self.quad(edges[0].min(edges[1]), edges[0].max(edges[1])))
            })
            .collect()
    }

    /// The byte whose stop lies nearest to a distance along the line.
    fn byte(&self, text: &str, along: f64) -> usize {
        let distance = |cluster: &&Cluster| {
            let start = cluster.start as f64;
            (start - along)
                .max(along - start - cluster.advance as f64)
                .max(0.)
        };
        let nearest = self
            .line
            .clusters
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)));
        let Some(cluster) = nearest else {
            return self.base + self.line.bytes.start;
        };
        let start = self.base + cluster.bytes.start;
        let data = &text[start..self.base + cluster.bytes.end];
        let stops = crate::text::boundaries(data).filter_map(|stop: Boundary| {
            let at = self.edge(text, cluster, cluster.bytes.start + stop.utf8)?;
            Some(((at - along).abs(), start + stop.utf8))
        });
        stops
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(start, |(_, byte)| byte)
    }
}

/// A caret of the given width before a byte. At a wrap it goes to the start of the next line.
pub(super) fn caret(rows: &[Row], text: &str, byte: usize, width: f64) -> Option<Quad> {
    let found = |inside: bool| {
        rows.iter().find_map(|row| {
            let at = byte.checked_sub(row.base)?;
            let line = &row.line;
            let along = if line.clusters.is_empty() {
                (at == line.bytes.start).then_some(0.)?
            } else {
                let cluster = line.clusters.iter().find(|c| {
                    if inside {
                        c.bytes.contains(&at)
                    } else {
                        c.bytes.end == at
                    }
                })?;
                row.edge(text, cluster, at)?
            };
            Some(row.quad(along, along + width))
        })
    };
    found(true).or_else(|| found(false))
}

pub(super) fn selected(rows: &[Row], text: &str, bytes: &Range<usize>) -> Vec<Quad> {
    rows.iter().flat_map(|row| row.spans(text, bytes)).collect()
}

/// Whether a point lies on a line or at most this many device pixels beside one.
pub(super) fn near(rows: &[Row], point: DevicePoint, reach: f64) -> bool {
    rows.iter().any(|row| {
        let spare = reach / row.along[0].hypot(row.along[1]);
        let on = |at: f64, length: i64| (-spare..=length as f64 + spare).contains(&at);
        row.local(point).is_some_and(|[along, across]| {
            on(along, row.line.advance) && on(across, row.line.thickness)
        })
    })
}

/// The byte nearest to a point: first the closest line, then the closest stop on it.
pub(super) fn hit(rows: &[Row], text: &str, point: DevicePoint) -> Option<usize> {
    let away = |row: &&Row| {
        let Some([along, across]) = row.local(point) else {
            return [f64::INFINITY; 2];
        };
        let beyond = |at: f64, length: i64| (-at).max(at - length as f64).max(0.);
        [
            beyond(across, row.line.thickness),
            beyond(along, row.line.advance),
        ]
    };
    let row = rows.iter().min_by(|a, b| {
        let (a, b) = (away(a), away(b));
        a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))
    })?;
    Some(row.byte(text, row.local(point)?[0]))
}
