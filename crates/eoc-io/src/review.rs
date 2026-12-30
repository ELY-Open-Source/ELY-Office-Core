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

fn matches_format(
    change: &Revision,
    previous: &[TextFormat],
    found: &mut std::slice::Iter<'_, Revision>,
) -> bool {
    let mut at = change.bytes.start;
    let mut runs: Vec<TextFormat> = Vec::new();
    while at < change.bytes.end {
        let Some(part) = found.next() else {
            return false;
        };
        let RevisionKind::Formatting { previous: prior } = &part.kind else {
            return false;
        };
        if part.bytes.start != at
            || part.bytes.end > change.bytes.end
            || part.author != change.author
            || part.created_unix_ms != change.created_unix_ms
        {
            return false;
        }
        let offset = at - change.bytes.start;
        for run in prior {
            let bytes = offset + run.bytes.start..offset + run.bytes.end;
            if let Some(last) = runs.last_mut()
                && last.bytes.end == bytes.start
                && last.format == run.format
            {
                last.bytes.end = bytes.end;
            } else {
                runs.push(TextFormat {
                    bytes,
                    format: run.format.clone(),
                });
            }
        }
        at = part.bytes.end;
    }
    runs == previous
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
        let mut parts = right.iter();
        for change in left {
            if let RevisionKind::Formatting { previous } = &change.kind {
                if !matches_format(change, previous, &mut parts) {
                    eprintln!(
                        "stage=word_revision_format paragraph={a:?} revision={:?}",
                        change.id
                    );
                    return Err(Error::Unrepresentable);
                }
                continue;
            }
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
