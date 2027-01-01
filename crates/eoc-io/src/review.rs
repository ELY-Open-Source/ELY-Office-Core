use std::collections::BTreeMap;

use eoc_model::{CommentTarget, CommentThread, Model, Object, Revision, RevisionKind, TextFormat};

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

/// Changes of format that touch and belong together, whatever runs the file divides them into.
fn joined(revisions: &[Revision]) -> Vec<Revision> {
    let mut all: Vec<Revision> = Vec::new();
    for revision in revisions {
        let RevisionKind::Formatting { previous } = &revision.kind else {
            all.push(revision.clone());
            continue;
        };
        let offset = match all.last() {
            Some(last)
                if matches!(last.kind, RevisionKind::Formatting { .. })
                    && last.bytes.end == revision.bytes.start
                    && last.author == revision.author
                    && last.created_unix_ms == revision.created_unix_ms =>
            {
                last.bytes.len()
            }
            _ => {
                all.push(Revision {
                    bytes: revision.bytes.start..revision.bytes.start,
                    kind: RevisionKind::Formatting {
                        previous: Vec::new(),
                    },
                    ..revision.clone()
                });
                0
            }
        };
        let Some(last) = all.last_mut() else { continue };
        last.bytes.end = revision.bytes.end;
        let RevisionKind::Formatting { previous: runs } = &mut last.kind else {
            continue;
        };
        for run in previous {
            let bytes = offset + run.bytes.start..offset + run.bytes.end;
            match runs.last_mut() {
                Some(last) if last.bytes.end == bytes.start && last.format == run.format => {
                    last.bytes.end = bytes.end;
                }
                _ => runs.push(TextFormat {
                    bytes,
                    format: run.format.clone(),
                }),
            }
        }
    }
    all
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
        if left.is_empty() && right.is_empty() {
            continue;
        }
        if expected.object(a)? != actual.object(b)?
            || expected.text_formats(a)? != actual.text_formats(b)?
        {
            eprintln!(
                "stage=word_revision_verify paragraph={a:?} expected={} actual={}",
                left.len(),
                right.len()
            );
            return Err(Error::Unrepresentable);
        }
        let (left, right) = (joined(left), joined(right));
        let mut parts = right.iter();
        for change in &left {
            let found = parts.next().ok_or(Error::Unrepresentable)?;
            if change.kind != found.kind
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
