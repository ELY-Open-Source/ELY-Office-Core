//! Shaped lines of body paragraphs, kept while the same document is edited.
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use eoc_model::{Model, ObjectId};
use eoc_text::{Cluster, FontId, Glyph, LineMetrics, Paragraph, StyledRange, TextStyle};

use super::runs::{Content, Measured, Piece};

/// Pages share the clusters of most lines, so this bounds what a long document adds at most.
const CLUSTER_BYTES: usize = 256 * 1024 * 1024;
/// Widths and starting bytes kept for one paragraph.
const VARIANTS: usize = 8;

/// Every input of shaping that can change while fonts, options and settings stay the same.
struct Shape {
    text: Arc<str>,
    from: usize,
    graphemes: usize,
    styles: Vec<StyledRange>,
    seams: Vec<usize>,
    mark_style: Option<TextStyle>,
    marker: Option<(LineMetrics, Option<FontId>)>,
    paragraph: Paragraph,
    lines: VecDeque<Measured>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct Shapes {
    known: HashMap<ObjectId, Vec<Shape>>,
    bytes: usize,
    /// Paragraphs that had to be shaped.
    pub made: usize,
}

fn seams(pieces: &[Piece]) -> impl Iterator<Item = usize> + '_ {
    pieces.iter().map(|piece| piece.display.start)
}

impl Shape {
    fn fits(&self, content: &Content, from: usize, graphemes: usize, p: &Paragraph) -> bool {
        self.from == from
            && self.graphemes == graphemes
            && self.paragraph == *p
            && self.styles == content.styles
            && self.mark_style == content.mark_style
            && self.marker == content.marker
            && self.seams.iter().copied().eq(seams(&content.pieces))
    }
}

impl Shapes {
    /// `paragraph` leaves out the printer, which the options fix for a whole layout.
    pub fn find(
        &mut self,
        content: &Content,
        from: usize,
        graphemes: usize,
        paragraph: &Paragraph,
    ) -> Option<VecDeque<Measured>> {
        let known = self.known.get_mut(&content.object)?;
        known.retain(|shape| {
            let current = shape.text == content.text;
            if !current {
                self.bytes -= shape.bytes;
            }
            current
        });
        let found = known
            .iter()
            .find(|shape| shape.fits(content, from, graphemes, paragraph))?;
        Some(found.lines.clone())
    }

    pub fn keep(
        &mut self,
        content: &Content,
        from: usize,
        graphemes: usize,
        paragraph: Paragraph,
        lines: &VecDeque<Measured>,
    ) {
        let bytes = lines
            .iter()
            .flat_map(|measured| &measured.line.clusters)
            .map(|cluster| size_of::<Cluster>() + cluster.glyphs.len() * size_of::<Glyph>())
            .sum::<usize>();
        if bytes > CLUSTER_BYTES - self.bytes {
            return;
        }
        let known = self.known.entry(content.object).or_default();
        if known.len() == VARIANTS {
            self.bytes -= known.remove(0).bytes;
        }
        known.push(Shape {
            text: content.text.clone(),
            from,
            graphemes,
            styles: content.styles.clone(),
            seams: seams(&content.pieces).collect(),
            mark_style: content.mark_style.clone(),
            marker: content.marker,
            paragraph,
            lines: lines.clone(),
            bytes,
        });
        self.bytes += bytes;
    }

    /// Forget paragraphs that left the document, once they outnumber what it holds.
    pub fn trim(&mut self, model: &Model, count: usize) {
        if self.known.len() <= count {
            return;
        }
        self.known.retain(|&id, shapes| {
            let present = model.object(id).is_ok();
            if !present {
                self.bytes -= shapes.iter().map(|shape| shape.bytes).sum::<usize>();
            }
            present
        });
    }
}
