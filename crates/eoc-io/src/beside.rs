//! Finds text that an edit put beside the marks of a paragraph: fields, links, bookmarks and notes.
use eoc_model::{ReferenceKind, TextReference};

pub(crate) struct Change<'t> {
    pub at: usize,
    pub added: &'t str,
    /// The text goes before the markup that starts the paragraph.
    pub front: bool,
}

/// The one insertion that turns the old text and references into the new ones, if it touches markup.
pub(crate) fn find<'t>(
    before: &str,
    text: &'t str,
    old: &[TextReference],
    new: &[TextReference],
) -> Option<Change<'t>> {
    let added = text.len().checked_sub(before.len()).filter(|n| *n > 0)?;
    if old.len() != new.len() || old.iter().zip(new).any(|(a, b)| a.kind != b.kind) {
        return None;
    }
    let (mut low, mut high) = (0, before.len());
    for (left, right) in old.iter().zip(new) {
        for (from, to) in [
            (left.bytes.start, right.bytes.start),
            (left.bytes.end, right.bytes.end),
        ] {
            if from == to {
                low = low.max(from);
            } else if from + added == to {
                high = high.min(from);
            } else {
                return None;
            }
        }
    }
    let fits = |at: usize| {
        low <= high
            && text
                .get(..at)
                .is_some_and(|front| before.get(..at) == Some(front))
            && text.get(at + added..) == before.get(at..)
    };
    // A mark that starts here and grows has the text inside of it, as a field with a new result.
    let grows = |(left, right): (&TextReference, &TextReference)| {
        !matches!(left.kind, ReferenceKind::Bookmark(_))
            && (left.bytes.start, right.bytes.start) == (low, low)
            && left.bytes.end != right.bytes.end
    };
    let mut pairs = old.iter().zip(new);
    if fits(low)
        && !old.iter().zip(new).any(grows)
        && pairs.any(|(left, right)| {
            let bookmark = matches!(left.kind, ReferenceKind::Bookmark(_)) && low > 0;
            left.bytes.end == low && right.bytes.end == low
                || bookmark && left.bytes.start == low && right.bytes.start == low
        })
    {
        return Some(Change {
            at: low,
            added: &text[low..low + added],
            front: false,
        });
    }
    let moved = |(left, right): (&TextReference, &TextReference)| {
        left.bytes.start == 0 && right.bytes.start == added
    };
    (high == 0 && fits(0) && old.iter().zip(new).any(moved)).then(|| Change {
        at: 0,
        added: &text[..added],
        front: true,
    })
}
