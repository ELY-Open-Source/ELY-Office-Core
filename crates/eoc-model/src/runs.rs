use std::ops::Range;
use std::sync::Arc;

use crate::{Model, ModelError, Object, ObjectId};

pub(crate) type Run = (Range<usize>, Range<usize>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Runs(Option<Arc<[Run]>>);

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
        entry.runs.0 = Some(ranges.iter().map(|r| (r.clone(), r.clone())).collect());
        Ok(())
    }

    /// Each source segment's original and current UTF-8 ranges, in source order.
    pub fn text_edits(&self, id: ObjectId) -> Option<&[Run]> {
        self.objects.get(&id)?.runs.0.as_deref()
    }
}

impl Runs {
    pub(crate) fn ranges(&self) -> &[Run] {
        self.0.as_deref().unwrap_or_default()
    }

    pub(crate) fn rebase(&mut self, edits: &[(Range<usize>, &str)], before: &str) {
        let Some(runs) = self.0.as_mut() else { return };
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
