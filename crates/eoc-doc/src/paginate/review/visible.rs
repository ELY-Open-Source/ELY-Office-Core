use std::ops::Range;

use eoc_model::TextFormat;
use eoc_text::StyledRange;

use super::super::{
    PaginationError, Result,
    runs::{Content, Piece},
};

pub(in crate::paginate) struct VisibleRange {
    pub original: Range<usize>,
    pub start: usize,
}

impl VisibleRange {
    fn clip(&self, range: &Range<usize>) -> Range<usize> {
        let a = self.original.start.max(range.start) - self.original.start;
        let b = self.original.end.min(range.end) - self.original.start;
        self.start + a..self.start + b
    }
}

impl Content {
    // Project once, before adding inline pictures, note citations or discretionary breaks.
    pub(in crate::paginate) fn filter_hidden(&mut self, show: bool) -> Result<Vec<VisibleRange>> {
        let mut kept = Vec::new();
        if show
            || !self
                .formats
                .iter()
                .any(|run| run.format.hidden == Some(true))
        {
            return Ok(kept);
        }
        let mut text = String::new();
        let mut cursor = 0;
        let end = self.text.len();
        for bytes in self
            .formats
            .iter()
            .filter(|run| run.format.hidden == Some(true))
            .map(|run| run.bytes.clone())
            .chain(std::iter::once(end..end))
        {
            if cursor < bytes.start {
                let original = cursor..bytes.start;
                let start = text.len();
                text.push_str(
                    self.text
                        .get(original.clone())
                        .ok_or(PaginationError::InvalidGeometry)?,
                );
                kept.push(VisibleRange { original, start });
            }
            cursor = bytes.end;
        }
        let pieces = std::mem::take(&mut self.pieces);
        let formats = std::mem::take(&mut self.formats);
        let styles = std::mem::take(&mut self.styles);
        let breaks = std::mem::take(&mut self.breaks);
        for range in &kept {
            let a = range.original.start;
            let b = range.original.end;
            let first = pieces.partition_point(|p| p.display.end <= a);
            for piece in pieces[first..].iter().take_while(|p| p.display.start < b) {
                let offset = a.saturating_sub(piece.display.start);
                self.pieces.push(Piece {
                    display: range.clip(&piece.display),
                    source: piece.source.map(|s| s + offset),
                    mark: piece.mark,
                    revision: piece.revision,
                });
            }
            let first = formats.partition_point(|f| f.bytes.end <= a);
            for run in formats[first..].iter().take_while(|f| f.bytes.start < b) {
                self.formats.push(TextFormat {
                    bytes: range.clip(&run.bytes),
                    format: run.format.clone(),
                });
            }
            let first = styles.partition_point(|s| s.bytes.end <= a);
            for run in styles[first..].iter().take_while(|s| s.bytes.start < b) {
                self.styles.push(StyledRange {
                    bytes: range.clip(&run.bytes),
                    style: run.style.clone(),
                });
            }
            for (&at, &kind) in breaks.range(a..b) {
                self.breaks.insert(range.start + (at - a), kind);
            }
        }
        self.text = text.into();
        Ok(kept)
    }

    pub(crate) fn bookmark(&self, bytes: &Range<usize>) -> String {
        let mut value = String::new();
        for piece in &self.pieces {
            if let Some(at) = piece.source {
                let a = bytes.start.saturating_sub(at);
                let b = bytes.end.saturating_sub(at).min(piece.display.len());
                if a < b {
                    value.push_str(&self.text[piece.display.start + a..piece.display.start + b]);
                }
            } else if piece.revision.is_some_and(|(_, at)| bytes.contains(&at)) {
                value.push_str(&self.text[piece.display.clone()]);
            }
        }
        value
    }
}
