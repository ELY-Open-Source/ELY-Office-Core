use std::ops::Range;
use std::sync::Arc;

use crate::{Model, ModelError, Object, ObjectId};

pub(crate) type Run = (Range<usize>, Range<usize>);

#[derive(Clone, Debug, Default)]
pub(crate) struct Runs {
    ranges: Option<Arc<[Run]>>,
    /// The length that the text had in the file, once it differs from it.
    length: Option<usize>,
    /// The paragraph is in no file.
    added: bool,
    /// Where the text in the file begins that Enter put into another paragraph.
    until: Option<usize>,
}

/// What was there before an edit does not make a difference when the text is the same again.
impl PartialEq for Runs {
    fn eq(&self, other: &Self) -> bool {
        self.ranges == other.ranges
    }
}

impl Eq for Runs {}

impl Model {
    /// Bind consecutive UTF-8 segments of a source paragraph, including splits within a grapheme.
    pub fn record_text_runs(
        &mut self,
        id: ObjectId,
        ranges: &[Range<usize>],
    ) -> Result<(), ModelError> {
        let Object::Paragraph(value) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let mut end = 0;
        for r in ranges {
            if r.start != end || r.is_empty() || value.get(r.clone()).is_none() {
                return Err(ModelError::InvalidLocation);
            }
            end = r.end;
        }
        if ranges.is_empty() || end != value.len() || self.text_edits(id).is_some() {
            return Err(ModelError::InvalidLocation);
        }
        let entry = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        entry.runs.ranges = Some(ranges.iter().map(|r| (r.clone(), r.clone())).collect());
        Ok(())
    }

    /// Each source segment's original and current UTF-8 ranges, in source order.
    pub fn text_edits(&self, id: ObjectId) -> Option<&[Run]> {
        self.objects.get(&id)?.runs.ranges.as_deref()
    }
}

impl Runs {
    pub(crate) fn ranges(&self) -> &[Run] {
        self.ranges.as_deref().unwrap_or_default()
    }

    /// Runs of a paragraph of a file.
    pub(crate) fn of(ranges: Vec<Run>) -> Self {
        Self {
            length: ranges.last().map(|(source, _)| source.end),
            ranges: Some(ranges.into()),
            added: false,
            until: None,
        }
    }

    /// The same runs at other places of the text.
    pub(crate) fn moved(&self, ranges: Vec<Run>) -> Self {
        Self {
            length: self.length.or(ranges.last().map(|(source, _)| source.end)),
            ranges: self.ranges.as_ref().map(|_| ranges.into()),
            added: self.added,
            until: None,
        }
    }

    pub(crate) fn until(&self) -> Option<usize> {
        self.until
    }

    pub(crate) fn end_at(&mut self, until: Option<usize>) {
        self.until = until;
    }

    /// The length of the text in the file. Until an edit it is the one of the text.
    pub(crate) fn source_len(&self, len: usize) -> usize {
        self.length.unwrap_or(len)
    }

    /// A paragraph that no file has.
    pub(crate) fn added() -> Self {
        Self {
            ranges: None,
            length: Some(0),
            added: true,
            until: None,
        }
    }

    pub(crate) fn is_added(&self) -> bool {
        self.added
    }

    /// The whole text is another one. Its runs are gone, but not where the paragraph comes from.
    pub(crate) fn replaced(&self, before: usize) -> Self {
        let last = self.ranges().last().map(|(source, _)| source.end);
        Self {
            ranges: None,
            length: last.or(self.length).or(Some(before)),
            added: self.added,
            until: None,
        }
    }

    /// The runs of two texts that now stand one behind the other.
    pub(crate) fn join(&self, len: usize, next: &Self, more: usize) -> Self {
        let source = |runs: &Self, len: usize| match runs.ranges().last() {
            Some((source, _)) => source.end,
            None => runs.length.unwrap_or(len),
        };
        let (left, right) = (source(self, len), source(next, more));
        let of = |runs: &Self, source: usize, len: usize| -> Vec<Run> {
            match runs.ranges() {
                [] if source > 0 => vec![(0..source, 0..len)],
                ranges => ranges.to_vec(),
            }
        };
        let mut all = of(self, left, len);
        let first = all.len();
        for (source, target) in of(next, right, more) {
            all.push((
                source.start + left..source.end + left,
                target.start + len..target.end + len,
            ));
        }
        // New text belongs to the run beside it.
        if let Some((_, target)) = all.first_mut() {
            target.start = 0;
        }
        if first == all.len()
            && let Some((_, target)) = all.last_mut()
        {
            target.end = len + more;
        }
        Self {
            ranges: (!all.is_empty()).then(|| all.into()),
            length: Some(left + right),
            added: self.added && next.added,
            until: None,
        }
    }

    pub(crate) fn rebase(&mut self, edits: &[(Range<usize>, &str)], before: &str) {
        if edits.iter().any(|(r, s)| &before[r.clone()] != *s) {
            self.length.get_or_insert(before.len());
        }
        let Some(runs) = self.ranges.as_mut() else {
            return;
        };
        let mut edge = map_edges(edits, before);
        let mut start = 0;
        for (_, r) in Arc::make_mut(runs) {
            let end = edge(r.end);
            *r = start..end;
            start = end;
        }
    }
}

// Edges must be visited in order. Insertions bind left, replacements use the first selected run.
pub(super) fn map_edges<'a>(
    edits: &'a [(Range<usize>, &'a str)],
    before: &'a str,
) -> impl FnMut(usize) -> usize + 'a {
    let mut changes = edits
        .iter()
        .filter(|(r, s)| &before[r.clone()] != *s)
        .peekable();
    let mut old = 0;
    let mut new = 0;
    move |at| {
        while let Some((removed, inserted)) = changes.next_if(|(removed, _)| {
            removed.end < at || (removed.end == at && (at != 0 || before.is_empty()))
        }) {
            new += removed.start - old + inserted.len();
            old = removed.end;
        }
        match changes.peek() {
            Some((removed, inserted)) if removed.start < at => {
                new + (removed.start - old) + inserted.len()
            }
            _ => new + (at - old),
        }
    }
}
