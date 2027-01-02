use std::ops::Range;

use crate::{
    Document, EditTarget, Format, Model, ModelError, ObjectId, ReferenceKind, Snapshot, TextFormat,
    Transaction, Version, formatting::append,
};

use super::sequence::Sequence;
use super::{Revision, RevisionId, RevisionKind, install, metadata, overlaps, paragraph};

pub(super) fn copy_formats(
    result: &mut Vec<TextFormat>,
    formats: &[TextFormat],
    source: Range<usize>,
    destination: usize,
) {
    let first = formats.partition_point(|run| run.bytes.end <= source.start);
    for run in formats[first..]
        .iter()
        .take_while(|r| r.bytes.start < source.end)
    {
        let start = run.bytes.start.max(source.start) - source.start;
        let end = run.bytes.end.min(source.end) - source.start;
        append(result, destination + start..destination + end, &run.format);
    }
}

fn selected_formats(
    model: &Model,
    id: ObjectId,
    bytes: Range<usize>,
) -> Result<Vec<TextFormat>, ModelError> {
    let mut result = Vec::new();
    copy_formats(&mut result, model.text_formats(id)?, bytes, 0);
    Ok(result)
}

/// Puts saved runs in place of the formats that text of this length has in the patched ranges.
pub(super) fn patched(
    old: &[TextFormat],
    len: usize,
    patches: &[(Range<usize>, &[TextFormat])],
) -> Result<Vec<TextFormat>, ModelError> {
    let mut cursor = 0;
    let mut restored = Vec::new();
    for (range, saved) in patches {
        if range.start < cursor || range.end > len {
            return Err(ModelError::InvalidLocation);
        }
        copy_formats(&mut restored, old, cursor..range.start, cursor);
        copy_formats(&mut restored, saved, 0..range.len(), range.start);
        cursor = range.end;
    }
    copy_formats(&mut restored, old, cursor..len, cursor);
    Ok(restored)
}

// Replace the exact saved runs, including gaps and imported splits inside graphemes.
pub(super) fn restore_formats(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    patches: &[(Range<usize>, &[TextFormat])],
) -> Result<(), ModelError> {
    if patches.is_empty() {
        return Ok(());
    }
    let model = tx.model();
    model.check_edit_target(EditTarget::Object(id))?;
    let props = model.paragraph_properties(id)?;
    let text = paragraph(model, id)?;
    for (range, _) in patches {
        if text.get(range.clone()).is_none() {
            return Err(ModelError::InvalidLocation);
        }
        props.check_content(id, range)?;
    }
    let restored = patched(model.text_formats(id)?, text.len(), patches)?;
    tx.0.objects
        .get_mut(&id)
        .ok_or(ModelError::MissingObject(id))?
        .formats = (!restored.is_empty()).then(|| restored.into());
    Ok(())
}

// Deleted text stores direct formatting only. Never discard embedded structures with the text.
fn check_removal(
    model: &Model,
    id: ObjectId,
    bytes: &Range<usize>,
    replacement: &str,
) -> Result<(), ModelError> {
    let props = model.paragraph_properties(id)?;
    props.check_content(id, bytes)?;
    let revisions = model.revisions(id)?;
    let hidden = |at| {
        let first = revisions.partition_point(|r| r.bytes.start < at);
        revisions[first..]
            .iter()
            .take_while(|r| r.bytes == (at..at))
            .any(|r| r.kind.removed_text().is_some())
    };
    let affected = |range: &Range<usize>| {
        overlaps(bytes, range) || bytes.start == 0 && bytes.end == range.start
    };
    if props.breaks.iter().any(|(at, _)| bytes.contains(at))
        || props.characters.iter().any(|s| affected(&s.bytes))
        || props.controls.iter().any(|c| affected(&c.bytes))
        || props.references.iter().any(|r| {
            if !matches!(r.kind, ReferenceKind::Bookmark(_)) {
                return affected(&r.bytes);
            }
            if replacement.is_empty() {
                return affected(&r.bytes)
                    || bytes.start == r.bytes.end
                    || bytes.end == r.bytes.start;
            }
            // The two bookmark edges survive a contained, nonempty replacement in either direction.
            if r.bytes.start <= bytes.start && bytes.end <= r.bytes.end {
                return r.bytes.start == bytes.start && hidden(bytes.start)
                    || r.bytes.end == bytes.end && hidden(bytes.end);
            }
            affected(&r.bytes)
        })
    {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

fn position(model: &Model, id: ObjectId, byte: usize) -> Result<usize, ModelError> {
    let revisions = model.revisions(id)?;
    let next = revisions
        .iter()
        .position(|r| r.bytes.end > byte || r.only_mark() || r.end);
    Ok(next.unwrap_or(revisions.len()))
}

fn insert(
    model: &mut Model,
    id: ObjectId,
    at: usize,
    revision: Revision,
) -> Result<(), ModelError> {
    let mut revisions = model.revisions(id)?.to_vec();
    if at > revisions.len() {
        return Err(ModelError::InvalidLocation);
    }
    revisions.insert(at, revision);
    install(model, id, revisions)
}

/// Letters around a selection that lies in one word, with the spaces behind them.
fn word_around(text: &str, bytes: &Range<usize>) -> Option<Range<usize>> {
    let letter = |c: char| c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}');
    let (head, tail) = (&text[..bytes.start], &text[bytes.start..]);
    let start = head.trim_end_matches(letter).len();
    let behind = tail.trim_start_matches(letter);
    let letters = text.len() - behind.len();
    let end = text.len() - behind.trim_start_matches(' ').len();
    (bytes.start < letters && bytes.end <= end).then_some(start..end)
}

/// Makes the text, the formats and the list of changes those of a sequence.
pub(super) fn publish(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    sequence: &Sequence,
) -> Result<(), ModelError> {
    let len = paragraph(tx.model(), id)?.len();
    let remarks = tx.0.lift_comments(id, 0)?;
    let entry = tx.0.objects.get_mut(&id);
    entry.ok_or(ModelError::MissingObject(id))?.revisions = None;
    let edits = sequence.edits(len);
    if !edits.is_empty() {
        let edits: Vec<_> = edits
            .iter()
            .map(|(r, text)| (r.clone(), text.as_str()))
            .collect();
        tx.replace_utf8(EditTarget::Object(id), &edits)?;
    }
    restore_formats(tx, id, &sequence.patches())?;
    install(tx.0, id, sequence.revisions()?)?;
    let gone = tx.0.settle_comments(id, remarks, sequence)?;
    tx.0.drop_comments(gone);
    tx.0.relink_changes(id)
}

pub(super) fn sequence(model: &Model, id: ObjectId) -> Result<Sequence, ModelError> {
    let (text, formats) = (paragraph(model, id)?, model.text_formats(id)?);
    Ok(Sequence::new(text, formats, model.revisions(id)?))
}

impl Transaction<'_> {
    /// Replaces text with tracking, marked exactly as given. Returns where the new text stands.
    /// Text that the same author inserted goes away without a mark.
    pub fn track_text(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        value: &str,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Range<usize>, ModelError> {
        self.replace_tracked(id, bytes, value, (author, created_unix_ms), false)
    }

    /// Like `track_text`, but marks the whole word when the selection lies in one, as typing does.
    pub(crate) fn retype_text(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        value: &str,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Range<usize>, ModelError> {
        self.replace_tracked(id, bytes, value, (author, created_unix_ms), true)
    }

    fn replace_tracked(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        value: &str,
        (author, time): (&str, Option<i64>),
        typed: bool,
    ) -> Result<Range<usize>, ModelError> {
        metadata(author, time)?;
        let model = self.model();
        model.check_edit_target(EditTarget::Object(id))?;
        let text = paragraph(model, id)?;
        let original = text.get(bytes.clone()).ok_or(ModelError::InvalidLocation)?;
        let start = bytes.start;
        if original == value {
            self.replace_utf8(EditTarget::Object(id), &[(bytes.clone(), value)])?;
            return Ok(bytes);
        }
        if !original.is_empty() {
            check_removal(model, id, &bytes, value)?;
        }
        let word = word_around(text, &bytes).filter(|_| typed && !bytes.is_empty());
        let mut sequence = sequence(model, id)?;
        let first = sequence.cut(start)?;
        let plain = sequence
            .parts
            .get(first)
            .is_some_and(|p| p.inserted.is_none());
        match word.filter(|_| plain && !value.is_empty()) {
            Some(word) => sequence.retype(&word, &bytes, value, author, time)?,
            None => sequence.track(&bytes, value, author, time)?,
        }
        publish(self, id, &sequence)?;
        let text = paragraph(self.model(), id)?;
        let end = crate::document::text::boundaries(text)
            .find(|&stop| stop >= start + value.len())
            .ok_or(ModelError::InvalidLocation)?;
        Ok(start..end)
    }

    /// Changes the format of text with tracking. Going back to the first format leaves no mark.
    pub fn track_format(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        format: Format,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<(), ModelError> {
        metadata(author, created_unix_ms)?;
        let model = self.model();
        paragraph(model, id)?
            .get(bytes.clone())
            .ok_or(ModelError::InvalidLocation)?;
        let previous = selected_formats(model, id, bytes.clone())?;
        let mut sequence = sequence(model, id)?;
        self.set_text_format(id, bytes.clone(), format.clone())?;
        if previous == selected_formats(self.model(), id, bytes.clone())? {
            return Ok(());
        }
        sequence.reformat(&bytes, &format, author, created_unix_ms)?;
        install(self.0, id, sequence.revisions()?)
    }
}

impl Document {
    pub fn track_split(
        &self,
        expected: Version,
        id: ObjectId,
        at: usize,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| {
            tx.track_split(id, at, author, created_unix_ms).map(drop)
        })
    }

    /// Removes everything between two places, which can lie in different paragraphs.
    pub fn track_removal(
        &self,
        expected: Version,
        from: (ObjectId, usize),
        to: (ObjectId, usize),
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| {
            tx.track_removal(from, to, author, created_unix_ms)
                .map(drop)
        })
    }

    /// Replacements create adjacent deletion and insertion marks that can be decided independently.
    pub fn track_text(
        &self,
        expected: Version,
        id: ObjectId,
        bytes: Range<usize>,
        value: &str,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| {
            tx.track_text(id, bytes, value, author, created_unix_ms)
                .map(drop)
        })
    }

    pub fn track_format(
        &self,
        expected: Version,
        id: ObjectId,
        bytes: Range<usize>,
        format: Format,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| {
            tx.track_format(id, bytes, format, author, created_unix_ms)
        })
    }

    /// Both ranges refer to the supplied version, before removing the source text.
    pub fn track_move(
        &self,
        expected: Version,
        id: ObjectId,
        bytes: Range<usize>,
        destination: (ObjectId, usize),
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| {
            metadata(author, created_unix_ms)?;
            let (target, at) = destination;
            if bytes.is_empty() || id == target && (bytes.start..=bytes.end).contains(&at) {
                return Err(ModelError::InvalidLocation);
            }
            let model = tx.model();
            paragraph(model, target)?;
            let inside = |r: &Revision| r.bytes.start < at && at < r.bytes.end;
            if model
                .revisions(id)?
                .iter()
                .any(|r| overlaps(&bytes, &r.bytes))
                || model.revisions(target)?.iter().any(inside)
            {
                return Err(ModelError::InvalidLocation);
            }
            let text = paragraph(model, id)?
                .get(bytes.clone())
                .ok_or(ModelError::InvalidLocation)?
                .to_owned();
            check_removal(model, id, &bytes, "")?;
            if model
                .paragraph_properties(target)?
                .references
                .iter()
                .any(|r| {
                    matches!(r.kind, ReferenceKind::Bookmark(_))
                        && r.bytes.start <= at
                        && at <= r.bytes.end
                })
            {
                return Err(ModelError::InvalidLocation);
            }
            let formats = selected_formats(model, id, bytes.clone())?;
            let index = position(model, id, bytes.start)?;
            let start = bytes.start;
            let len = text.len();
            let source = EditTarget::Object(id);
            let (from, to) = if id != target {
                tx.replace_utf8(source, &[(bytes, "")])?;
                tx.replace_utf8(EditTarget::Object(target), &[(at..at, &text)])?;
                (start, at)
            } else if at < start {
                tx.replace_utf8(source, &[(at..at, &text), (bytes, "")])?;
                (start + len, at)
            } else {
                tx.replace_utf8(source, &[(bytes, ""), (at..at, &text)])?;
                (start, at - len)
            };
            let destination = to..to + len;
            restore_formats(tx, target, &[(destination.clone(), &formats)])?;
            let key = RevisionId::new()?;
            insert(
                tx.0,
                id,
                index,
                Revision {
                    id: key,
                    bytes: from..from,
                    end: false,
                    removed: Vec::new(),
                    author: author.to_owned(),
                    created_unix_ms,
                    kind: RevisionKind::MoveFrom { text, formats },
                },
            )?;
            let index = position(tx.model(), target, to)?;
            insert(
                tx.0,
                target,
                index,
                Revision {
                    id: key,
                    bytes: destination,
                    end: false,
                    removed: Vec::new(),
                    author: author.to_owned(),
                    created_unix_ms,
                    kind: RevisionKind::MoveTo,
                },
            )
        })
    }
}
