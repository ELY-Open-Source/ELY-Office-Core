//! Paragraphs of a file that were divided since it was read, so that both halves keep its markup.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use crate::runs::{Run, Runs};
use crate::{
    Entry, Model, ModelError, NEXT_ID, Object, ObjectId, ParagraphProperties, Place, ReferenceKind,
    RevisionId, Transaction, allocate,
};

/// Where the text of a new paragraph stood in a paragraph of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Divided {
    from: ObjectId,
    /// Runs of the file with their places in the text that the paragraph has now.
    runs: Runs,
    /// Entries of the list of changes that go on here under another id.
    renamed: Vec<(RevisionId, RevisionId)>,
}

/// A part of a paragraph of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Division {
    /// The paragraph that this text belongs to now.
    pub id: ObjectId,
    /// Bytes of the text in the file. Where the place of the cut is not in it any more, the run that
    /// was cut belongs to both parts.
    pub bytes: Range<usize>,
}

impl Divided {
    pub(crate) fn rebase(&mut self, edits: &[(Range<usize>, &str)], before: &str) {
        self.runs.rebase(edits, before);
    }

    /// Where its text begins in the file.
    pub(crate) fn start(&self) -> Option<usize> {
        self.runs.ranges().first().map(|(source, _)| source.start)
    }

    pub(crate) fn runs_mut(&mut self) -> &mut Runs {
        &mut self.runs
    }

    pub(crate) fn bind(&mut self, runs: Runs) {
        self.runs = runs;
    }

    pub(crate) fn size(&self) -> usize {
        size_of_val(self.runs.ranges()) + size_of_val(self.renamed.as_slice())
    }

    pub(crate) fn rename(&mut self, old: RevisionId, new: RevisionId) {
        let known = self.renamed.iter_mut().find(|(_, now)| *now == old);
        match known {
            Some((_, now)) => *now = new,
            None => self.renamed.push((old, new)),
        }
    }
}

fn whole(runs: &Runs, len: usize) -> Vec<Run> {
    match runs.ranges() {
        [] => vec![(0..runs.source_len(len), 0..len)],
        runs => runs.to_vec(),
    }
}

/// The runs behind a byte of a paragraph, if it comes from a file.
pub(crate) fn behind(entry: &Entry, id: ObjectId, at: usize, len: usize) -> Option<Arc<Divided>> {
    let (from, runs, renamed) = match &entry.divided {
        Some(divided) => (divided.from, &divided.runs, divided.renamed.clone()),
        None if entry.runs.is_added() || entry.source.is_some() => return None,
        None => (id, &entry.runs, Vec::new()),
    };
    let rest = whole(runs, len).into_iter().filter(|(_, now)| now.end > at);
    let rest: Vec<_> = rest
        .map(|(source, now)| (source, now.start.max(at) - at..now.end - at))
        .collect();
    if rest.iter().any(|(source, _)| source.is_empty()) {
        return None;
    }
    let until = runs.until();
    let mut runs = Runs::of(rest);
    runs.end_at(until);
    Some(Arc::new(Divided {
        from,
        runs,
        renamed,
    }))
}

/// The runs of a paragraph that gets the text back that was cut off behind it.
pub(crate) fn rejoined(
    (front, id, at): (&Entry, ObjectId, usize),
    rear: &Entry,
    more: usize,
) -> Option<Runs> {
    let back = rear.divided.as_ref()?;
    let (from, runs) = match &front.divided {
        Some(divided) => (divided.from, &divided.runs),
        None if front.runs.is_added() => return None,
        None => (id, &front.runs),
    };
    if from != back.from {
        return None;
    }
    let mut all = whole(runs, at);
    let first = back.runs.ranges().first()?.0.start;
    let index = all.iter().position(|(source, _)| source.start == first)?;
    if all[index..].len() != back.runs.ranges().len()
        || all[index + 1..].iter().any(|(_, now)| *now != (at..at))
    {
        return None;
    }
    for ((_, now), (_, next)) in all[index..].iter_mut().zip(back.runs.ranges()) {
        now.end = next.end + at;
        now.start = now.start.max(next.start + at).min(now.end);
    }
    let start = if index == 0 { 0 } else { all[index - 1].1.end };
    all[index].1.start = start;
    (all.last()?.1.end == at + more).then(|| {
        let mut runs = runs.moved(all);
        runs.end_at(back.runs.until());
        runs
    })
}

impl Model {
    /// This state as if one paragraph had been read with its present text in these runs, with or
    /// without its open changes.
    pub fn read_with(
        &self,
        id: ObjectId,
        runs: &[Range<usize>],
        changes: bool,
    ) -> Result<Self, ModelError> {
        let mut model = self.fork();
        let entry = model.objects.get_mut(&id);
        let entry = entry.ok_or(ModelError::MissingObject(id))?;
        entry.runs = match runs {
            [] | [_] => Runs::default(),
            runs => Runs::of(runs.iter().map(|r| (r.clone(), r.clone())).collect()),
        };
        if !changes {
            entry.revisions = None;
            entry.decided = None;
        }
        Ok(model)
    }

    /// Whether paragraphs of this state were divided until the other one.
    pub fn has_divided(&self, after: &Self) -> bool {
        let mut entries = after.objects.iter();
        entries.any(|(id, entry)| match &entry.divided {
            Some(divided) => self.entry(divided.from).is_ok(),
            None => entry.runs.until().is_some() && self.entry(*id).is_ok(),
        })
    }

    /// The state of the file and the present one as if the file had its paragraphs divided where
    /// they are now. None when nothing of it was divided. `divides` gets the parts of each paragraph,
    /// or none where the halves cannot be found in it, and a paragraph that it refuses stays whole.
    pub fn divided_since(
        &self,
        after: &Self,
        mut divides: impl FnMut(ObjectId, Option<&[Division]>) -> bool,
    ) -> Result<Option<(Self, Self)>, ModelError> {
        let mut found = BTreeMap::<ObjectId, Vec<(usize, ObjectId)>>::new();
        for id in after.walk() {
            let entry = after.entry(id)?;
            if let Some(divided) = &entry.divided
                && self.entry(id).is_err()
                && self.entry(divided.from).is_ok()
                && let Some((source, _)) = divided.runs.ranges().first()
            {
                let rear = found.entry(divided.from).or_default();
                rear.push((source.start, id));
            } else if entry.runs.until().is_some() && self.entry(id).is_ok() {
                // The other halves can all be gone.
                found.entry(id).or_default();
            }
        }
        let mut result: Option<(Self, Self)> = None;
        for (from, mut rear) in found {
            rear.sort_unstable();
            let known = result.as_ref();
            let (before, now) = known.map_or((self, after), |(before, now)| (before, now));
            let parts = parts(before, now, from, &rear)?;
            if parts.as_ref().is_some_and(|parts| parts.len() < 2) {
                continue;
            }
            let (mut before, mut now) = (before.fork(), now.fork());
            let fits = match &parts {
                Some(parts) => {
                    before.cut_parts(now.entries(), parts).is_ok() && now.bind_parts(parts)?
                }
                None => false,
            };
            if fits && divides(from, parts.as_deref()) {
                result = Some((before, now));
            } else if !fits && !rear.is_empty() {
                divides(from, None);
            }
        }
        Ok(result)
    }

    fn entries(&self) -> impl Fn(ObjectId) -> Option<Arc<Divided>> + '_ {
        |id| self.entry(id).ok()?.divided.clone()
    }

    fn cut_parts(
        &mut self,
        divided: impl Fn(ObjectId) -> Option<Arc<Divided>>,
        parts: &[Division],
    ) -> Result<(), ModelError> {
        // From the last to the first, so that the places in the front stay right.
        for pair in parts.windows(2).rev() {
            let (front, rear) = (&pair[0], &pair[1]);
            let renamed = divided(rear.id).map(|d| d.renamed.clone());
            let cut = (front.bytes.end, rear.bytes.start);
            self.change(|tx| tx.cut_as(parts[0].id, cut, rear.id, &renamed.unwrap_or_default()))?;
        }
        let count = |runs: &Runs| runs.ranges().len();
        let recorded = count(&self.entry(parts[0].id)?.runs) > 0;
        for part in parts {
            let entry = self.objects.get_mut(&part.id);
            let entry = entry.ok_or(ModelError::MissingObject(part.id))?;
            if !recorded || count(&entry.runs) < 2 {
                entry.runs = Runs::default();
            }
        }
        Ok(())
    }

    /// Gives the parts their runs as if they had been read like that. False when the text of a part
    /// has more runs than the part.
    fn bind_parts(&mut self, parts: &[Division]) -> Result<bool, ModelError> {
        for (index, part) in parts.iter().enumerate() {
            let Ok(entry) = self.entry(part.id) else {
                continue;
            };
            let Object::Paragraph(text) = entry.object.as_ref() else {
                return Ok(false);
            };
            let runs = match (&entry.divided, index) {
                (Some(divided), 1..) => &divided.runs,
                _ => &entry.runs,
            };
            let inside = |source: &Range<usize>| {
                part.bytes.start < source.end && source.start < part.bytes.end
            };
            let (own, rest): (Vec<_>, Vec<_>) = whole(runs, text.len())
                .into_iter()
                .partition(|(source, _)| inside(source));
            if own.is_empty() || rest.iter().any(|(_, now)| !now.is_empty()) {
                return Ok(false);
            }
            let (start, end) = (part.bytes.start, part.bytes.end);
            let own = own.into_iter();
            let own: Vec<_> = own
                .map(|(source, now)| {
                    (
                        source.start.max(start) - start..source.end.min(end) - start,
                        now,
                    )
                })
                .collect();
            let runs = if own.len() > 1 {
                Runs::of(own)
            } else {
                Runs::default()
            };
            let entry = self.objects.get_mut(&part.id);
            let entry = entry.ok_or(ModelError::MissingObject(part.id))?;
            entry.runs = runs;
            entry.divided = None;
        }
        Ok(true)
    }
}

/// The parts of one paragraph of the file, or None when its runs are not those of the file any more.
fn parts(
    before: &Model,
    after: &Model,
    from: ObjectId,
    rear: &[(usize, ObjectId)],
) -> Result<Option<Vec<Division>>, ModelError> {
    let entry = before.entry(from)?;
    let Object::Paragraph(text) = entry.object.as_ref() else {
        return Ok(None);
    };
    let source = whole(&entry.runs, text.len());
    // A paragraph with changes or comments is never taken out of a file as a whole.
    let bare =
        entry.revisions.is_none() && before.comments.paragraph_comments(from).next().is_none();
    let mut parts = Vec::new();
    for (index, &(start, id)) in std::iter::once(&(0, from)).chain(rear).enumerate() {
        let next = rear.get(index).map_or(text.len(), |&(start, _)| start);
        let mut until = next;
        let used = match after.entry(id) {
            Ok(entry) => {
                let runs = match (&entry.divided, index) {
                    (Some(divided), 1..) => &divided.runs,
                    (Some(_), _) => return Ok(None),
                    (None, _) => &entry.runs,
                };
                if runs.is_added() && index == 0 {
                    return Ok(None);
                }
                let Object::Paragraph(text) = entry.object.as_ref() else {
                    return Ok(None);
                };
                until = runs
                    .until()
                    .filter(|_| bare)
                    .map_or(next, |until| until.min(next));
                whole(runs, text.len())
            }
            Err(_) => Vec::new(),
        };
        let first = source.iter().position(|(bytes, _)| bytes.start == start);
        let Some(first) = first.filter(|_| {
            let mut used = used.iter();
            used.all(|(bytes, _)| source.iter().any(|(own, _)| own == bytes))
        }) else {
            return Ok(None);
        };
        let held = used.iter().filter(|(_, now)| !now.is_empty());
        let held = held.map(|(bytes, _)| bytes.end).max();
        // A paragraph without any run would lose the markup of its text.
        let end = held.unwrap_or(source[first].0.end).max(until);
        parts.push(Division {
            id,
            bytes: start..end,
        });
        if until < next {
            // This text went with a paragraph that is not there any more.
            parts.push(Division {
                id: ObjectId(allocate(&NEXT_ID)?),
                bytes: until..next.max(end),
            });
        }
    }
    place_cuts(after, text, &source, &mut parts)?;
    Ok(Some(parts))
}

/// Cuts runs where their text was divided, as far as the front part still begins like the run.
fn place_cuts(
    after: &Model,
    text: &str,
    source: &[Run],
    parts: &mut [Division],
) -> Result<(), ModelError> {
    for index in 1..parts.len() {
        let (front, rear) = (&parts[index - 1], &parts[index]);
        if front.bytes.end <= rear.bytes.start {
            continue;
        }
        let run = source.iter().find(|(run, _)| run.end == front.bytes.end);
        let Some((run, _)) = run else { continue };
        let Ok(entry) = after.entry(front.id) else {
            continue;
        };
        let Object::Paragraph(now) = entry.object.as_ref() else {
            continue;
        };
        let runs = match &entry.divided {
            Some(divided) => &divided.runs,
            None => &entry.runs,
        };
        let held = whole(runs, now.len())
            .into_iter()
            .find(|(own, _)| own == run);
        let held = held.and_then(|(_, place)| now.get(place));
        let start = run.start.max(front.bytes.start);
        let (Some(held), Some(old)) = (held, text.get(start..run.end)) else {
            continue;
        };
        let same = held.chars().zip(old.chars()).take_while(|(a, b)| a == b);
        let same = same.map(|(letter, _)| letter.len_utf8()).sum::<usize>();
        if 0 < same && same < old.len() {
            parts[index - 1].bytes.end = start + same;
            parts[index].bytes.start = start + same;
        }
    }
    Ok(())
}

impl Transaction<'_> {
    /// Divides a paragraph as the file would have it: nothing of its look changes, and a run that
    /// was cut stands in both parts.
    fn cut_as(
        &mut self,
        id: ObjectId,
        (end, start): (usize, usize),
        new: ObjectId,
        renamed: &[(RevisionId, RevisionId)],
    ) -> Result<(), ModelError> {
        let model = self.model();
        let entry = model.entry(id)?;
        let Object::Paragraph(text) = entry.object.as_ref() else {
            return Err(ModelError::InvalidLocation);
        };
        let (size, runs) = (text.len(), entry.runs.clone());
        let (style, format) = (model.object_style(id)?, model.paragraph_format(id)?);
        let mut from = model.paragraph_properties(id)?.clone();
        let (front, rear) = model.cut_changes(id, (end, start), renamed)?;
        let piece = crate::body::Piece::behind(model, id, start)?;
        let mut props = ParagraphProperties {
            mark: from.mark.clone(),
            flow: from.flow.clone(),
            ..ParagraphProperties::default()
        };
        if let Some(list) = &mut props.flow.numbering {
            list.restart = None;
        }
        let pictures = crate::body::pictures(model, id)?;
        let kept = pictures.iter().filter(|(_, byte)| *byte <= start).count();
        let place = match model.place(id)? {
            Place::Body(index) => Place::Body(index + 1 + kept),
            Place::Story { story, index } => Place::Story {
                story,
                index: index + 1 + kept,
            },
            place => place,
        };
        self.0.record_changes(id, Vec::new())?;
        self.0
            .insert_as(new, Object::Paragraph(piece.text().to_owned()), place)?;
        self.set_style(new, style)?;
        self.set_paragraph_format(new, format)?;
        let formats = piece.marks(&mut props, 0);
        // What starts with a run that was cut starts before the cut.
        let cut = end > start;
        let starts = |r: &crate::TextReference| {
            r.bytes.start == 0
                && !r.bytes.is_empty()
                && matches!(r.kind, ReferenceKind::Bookmark(_))
        };
        props.references.retain(|r| !(cut && starts(r)));
        self.0.install_formats(new, formats)?;
        self.set_paragraph_properties(new, props)?;
        self.0.move_comments(id, |bytes| {
            if bytes.start > start || bytes.start == start && !cut {
                Some((new, bytes.start - start..bytes.end - start))
            } else {
                (bytes.end > end).then_some((id, bytes.start..end))
            }
        })?;
        for &(picture, byte) in &pictures[kept..] {
            self.set_picture_anchor(picture, new, byte - start)?;
        }
        self.replace_utf8(crate::EditTarget::Object(id), &[(end..size, "")])?;
        from.characters.retain(|span| span.bytes.start < end);
        from.references.retain(|r| {
            r.bytes.start < start
                || r.bytes.end <= start
                || r.bytes.start < end
                    && matches!(
                        r.kind,
                        ReferenceKind::Hyperlink(_) | ReferenceKind::Bookmark(_)
                    )
        });
        from.controls.retain(|c| c.bytes.start < start);
        from.breaks.retain(|(byte, _)| *byte < end);
        let spans = from.characters.iter_mut().map(|s| &mut s.bytes);
        for bytes in spans.chain(from.references.iter_mut().map(|r| &mut r.bytes)) {
            bytes.end = bytes.end.min(end);
        }
        self.set_paragraph_properties(id, from)?;
        self.0.record_changes(id, front)?;
        self.0.record_changes(new, rear)?;
        for (id, bytes) in [(id, 0..end), (new, start..size)] {
            let own = whole(&runs, size).into_iter();
            let own = own.filter(|(own, _)| bytes.start < own.end && own.start < bytes.end);
            let own = own.map(|(own, _)| {
                own.start.max(bytes.start) - bytes.start..own.end.min(bytes.end) - bytes.start
            });
            let own = own.map(|bytes| (bytes.clone(), bytes)).collect();
            let entry = self.0.objects.get_mut(&id);
            entry.ok_or(ModelError::MissingObject(id))?.runs = Runs::of(own);
        }
        Ok(())
    }
}
