use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    CommentTarget, CommentThread, Format, Model, Object, ObjectId, ParagraphFlow, Revision,
    RevisionKind, StyleId, TextFormat,
};

use crate::{Error, Result};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Discussion<'a> {
    paragraph: usize,
    start: usize,
    end: usize,
    author: &'a str,
    created: i64,
    body: &'a str,
    text: &'a str,
    thread: &'a CommentThread,
}

fn discussions(model: &Model) -> Result<Vec<Discussion<'_>>> {
    let mut all = Vec::new();
    if model.comments().next().is_none() {
        return Ok(all);
    }
    let order: BTreeMap<_, _> = model
        .order()
        .iter()
        .copied()
        .enumerate()
        .map(|(index, id)| (id, index))
        .collect();
    for (id, comment) in model.comments() {
        let CommentTarget::Text { paragraph, bytes } = &comment.target else {
            return Err(Error::Unrepresentable);
        };
        let Object::Paragraph(value) = model.object(*paragraph)? else {
            return Err(Error::Unrepresentable);
        };
        let selected = value.get(bytes.clone()).ok_or(Error::Unrepresentable)?;
        all.push(Discussion {
            paragraph: *order.get(paragraph).ok_or(Error::Unrepresentable)?,
            start: bytes.start,
            end: bytes.end,
            author: &comment.author,
            created: comment.created_unix_ms,
            body: &comment.text,
            text: selected,
            thread: model.comment_thread(id)?,
        });
    }
    all.sort_unstable();
    Ok(all)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Spot {
    Text,
    /// Text of this removal, counted within the paragraph.
    Removed(usize),
    Mark,
}

/// Text or a paragraph mark with the format it had before a change.
#[derive(PartialEq, Eq)]
struct Prior<'a> {
    spot: Spot,
    bytes: Range<usize>,
    format: Format,
    author: &'a str,
    time: Option<i64>,
}

fn holds_text(revision: &Revision) -> bool {
    !matches!(revision.kind, RevisionKind::Formatting { .. })
}

/// What the changes of format cover, whatever entries and runs they are divided into.
fn priors(revisions: &[Revision]) -> Result<Vec<Prior<'_>>> {
    let mut all: Vec<Prior<'_>> = Vec::new();
    for revision in revisions {
        let RevisionKind::Formatting {
            previous,
            removed,
            mark,
        } = &revision.kind
        else {
            continue;
        };
        let mut add = |spot, bytes: Range<usize>, format: &Format| {
            if !bytes.is_empty() {
                all.push(Prior {
                    spot,
                    bytes,
                    format: format.clone(),
                    author: &revision.author,
                    time: revision.created_unix_ms,
                });
            }
        };
        let mut spread = |spot, bytes: &Range<usize>, previous: &[TextFormat]| {
            let mut at = bytes.start;
            for run in previous {
                let start = bytes.start + run.bytes.start;
                add(spot, at..start, &Format::default());
                at = bytes.start + run.bytes.end;
                add(spot, start..at, &run.format);
            }
            add(spot, at..bytes.end, &Format::default());
        };
        spread(Spot::Text, &revision.bytes, previous);
        for part in removed {
            let mut holders = revisions.iter().filter(|r| r.kind.removed_text().is_some());
            let index = holders.position(|r| r.id == part.revision);
            let index = index.ok_or(Error::Unrepresentable)?;
            spread(Spot::Removed(index), &part.bytes, &part.previous);
        }
        if let Some(format) = mark {
            add(Spot::Mark, 0..1, format);
        }
    }
    all.sort_by_key(|prior| (prior.spot, prior.bytes.start));
    // Touching changes of one author become one entry with the time of the first.
    for index in 1..all.len() {
        let (before, after) = all.split_at_mut(index);
        let (last, next) = (&before[index - 1], &mut after[0]);
        if (last.spot, last.bytes.end, last.author) == (next.spot, next.bytes.start, next.author) {
            next.time = last.time;
        }
    }
    all.dedup_by(|next, last| {
        let same = last.spot == next.spot
            && last.bytes.end == next.bytes.start
            && last.format == next.format
            && last.author == next.author
            && last.time == next.time;
        if same {
            last.bytes.end = next.bytes.end;
        }
        same
    });
    Ok(all)
}

fn style_key(model: &Model, style: Option<StyleId>) -> Result<Option<&str>> {
    let Some(id) = style else { return Ok(None) };
    Ok(model.named_style(id)?.map(|style| style.key.as_str()))
}

/// Lists get another name when they are written, so only what they look like counts.
fn same_flow(left: &ParagraphFlow, right: &ParagraphFlow) -> bool {
    let look = |flow: &ParagraphFlow| {
        let list = flow.numbering.as_ref();
        list.map(|n| (n.levels.clone(), n.level, n.restart))
    };
    let rest = |flow: &ParagraphFlow| ParagraphFlow {
        numbering: None,
        ..flow.clone()
    };
    look(left) == look(right) && rest(left) == rest(right)
}

fn same_kind(expected: &Model, a: &RevisionKind, actual: &Model, b: &RevisionKind) -> Result<bool> {
    let (RevisionKind::Paragraph { previous: a }, RevisionKind::Paragraph { previous: b }) = (a, b)
    else {
        return Ok(a == b);
    };
    Ok(a.format == b.format
        && same_flow(&a.flow, &b.flow)
        && style_key(expected, a.style)? == style_key(actual, b.style)?)
}

/// Whether a paragraph with decided changes came back with the format that was decided.
fn same_paragraph(expected: &Model, a: ObjectId, actual: &Model, b: ObjectId) -> Result<bool> {
    let (left, right) = (
        expected.paragraph_properties(a)?,
        actual.paragraph_properties(b)?,
    );
    Ok(left.mark == right.mark
        && same_flow(&left.flow, &right.flow)
        && expected.paragraph_format(a)? == actual.paragraph_format(b)?
        && style_key(expected, expected.object_style(a)?)?
            == style_key(actual, actual.object_style(b)?)?)
}

pub(super) fn verify(expected: &Model, actual: &Model) -> Result<()> {
    actual.validate_revisions()?;
    if expected.order().len() != actual.order().len()
        || discussions(expected)? != discussions(actual)?
    {
        eprintln!(
            "stage=word_comment_verify expected={} actual={}",
            expected.comments().count(),
            actual.comments().count()
        );
        return Err(Error::Unrepresentable);
    }
    let mut mapped = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    for (&a, &b) in expected.order().iter().zip(actual.order()) {
        if !matches!(expected.object(a)?, Object::Paragraph(_)) {
            continue;
        }
        let left = expected.revisions(a)?;
        let right = actual.revisions(b)?;
        let decided = !expected.decided_revisions(a)?.is_empty();
        if left.is_empty() && right.is_empty() && !decided {
            continue;
        }
        if expected.object(a)? != actual.object(b)?
            || expected.text_formats(a)? != actual.text_formats(b)?
            || decided && !same_paragraph(expected, a, actual, b)?
        {
            eprintln!(
                "stage=word_revision_verify paragraph={a:?} expected={} actual={}",
                left.len(),
                right.len()
            );
            return Err(Error::Unrepresentable);
        }
        if priors(left)? != priors(right)? {
            eprintln!("stage=word_revision_format paragraph={a:?}");
            return Err(Error::Unrepresentable);
        }
        let mut parts = right.iter().filter(|r| holds_text(r));
        for change in left.iter().filter(|r| holds_text(r)) {
            let found = parts.next().ok_or(Error::Unrepresentable)?;
            if !same_kind(expected, &change.kind, actual, &found.kind)?
                || change.bytes != found.bytes
                || change.author != found.author
                || change.created_unix_ms != found.created_unix_ms
                || mapped
                    .insert(change.id, found.id)
                    .is_some_and(|old| old != found.id)
                || reverse
                    .insert(found.id, change.id)
                    .is_some_and(|old| old != change.id)
            {
                eprintln!(
                    "stage=word_revision_binding paragraph={a:?} revision={:?}",
                    change.id
                );
                return Err(Error::Unrepresentable);
            }
        }
        if parts.next().is_some() {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
