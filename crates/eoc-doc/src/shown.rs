//! The content that a view shows. Paragraph ends that it hides join the text on both sides, as in Word.

use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Affinity, ModelError, ObjectId, ReviewDecision, ShownParagraph, Snapshot};

use crate::{PrintOptions, ReviewView};

/// A state to lay out, with the way back to the paragraphs of the document.
#[derive(Clone)]
pub struct Shown {
    pub snapshot: Snapshot,
    pub options: PrintOptions,
    places: Vec<ShownParagraph>,
}

impl Shown {
    pub fn new(snapshot: &Snapshot, options: &PrintOptions) -> Result<Self, ModelError> {
        let decision = match options.review_view() {
            ReviewView::Original => Some(ReviewDecision::Reject),
            ReviewView::Final => Some(ReviewDecision::Accept),
            ReviewView::Markup => None,
        };
        let mut shown = Self {
            snapshot: snapshot.clone(),
            options: options.clone(),
            places: Vec::new(),
        };
        let Some(decision) = decision.filter(|_| snapshot.model().slides().is_empty()) else {
            return Ok(shown);
        };
        if !snapshot.model().hides_ends(decision)? {
            return Ok(shown);
        }
        shown.snapshot = snapshot.preview_generated(|tx| {
            shown.places = tx.hide_ends(decision)?;
            Ok(())
        })?;
        let mut hyphens = BTreeMap::<ObjectId, Vec<usize>>::new();
        for (&id, stops) in &options.hyphens {
            let (id, start) = shown.place(id, 0);
            if shown.snapshot.model().object(id).is_err() {
                // The row of this paragraph is hidden.
                continue;
            }
            let stops = stops.iter().map(|stop| stop + start);
            hyphens.entry(id).or_default().extend(stops);
        }
        hyphens.values_mut().for_each(|stops| stops.sort_unstable());
        shown.options.hyphens = hyphens;
        Ok(shown)
    }

    /// Where a byte of a paragraph of the document stands in this state.
    pub fn place(&self, id: ObjectId, byte: usize) -> (ObjectId, usize) {
        match self.places.iter().find(|place| place.id == id) {
            Some(place) => (place.shown, place.at + byte),
            None => (id, byte),
        }
    }

    /// The paragraph of the document that text of this state belongs to. Text of several paragraphs
    /// gives the part in the first one.
    pub fn origin(&self, id: ObjectId, bytes: Range<usize>) -> (ObjectId, Range<usize>) {
        let Some((first, end)) = self.piece(id, |at| at <= bytes.start) else {
            return (id, bytes);
        };
        let end = bytes.end.min(end);
        (first.id, bytes.start - first.at..end - first.at)
    }

    /// The same for a place between two letters. Between two paragraphs the side decides.
    pub fn stop(&self, id: ObjectId, byte: usize, affinity: Affinity) -> (ObjectId, usize) {
        let before = match affinity {
            Affinity::Before => self.piece(id, |at| at < byte),
            Affinity::After => None,
        };
        match before.or_else(|| self.piece(id, |at| at <= byte)) {
            Some((piece, _)) => (piece.id, byte - piece.at),
            None => (id, byte),
        }
    }

    /// The last piece of a shown paragraph that starts like this, and where the next one starts.
    fn piece(
        &self,
        id: ObjectId,
        starts: impl Fn(usize) -> bool,
    ) -> Option<(ShownParagraph, usize)> {
        let mut pieces = self.pieces(id).peekable();
        let mut found = None;
        while let Some(piece) = pieces.next_if(|piece| starts(piece.at)) {
            found = Some(piece);
        }
        let end = pieces.peek().map_or(usize::MAX, |piece| piece.at);
        found.map(|piece| (piece, end))
    }

    pub(crate) fn pieces(&self, id: ObjectId) -> impl Iterator<Item = ShownParagraph> + '_ {
        self.places.iter().copied().filter(move |p| p.shown == id)
    }

    /// Every paragraph whose text is joined with that of another one.
    pub(crate) fn joined(&self) -> &[ShownParagraph] {
        &self.places
    }
}
