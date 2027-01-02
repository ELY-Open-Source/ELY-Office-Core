use std::collections::BTreeMap;

use eoc_model::{
    CommentTarget, CommentThread, Format, Model, Object, ObjectId, ParagraphFlow, PriorParagraph,
    ReviewMark, RevisionId, RevisionKind, StyleId, TextFormat, review_end, review_parts,
};

use crate::{Error, Result};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Discussion<'a> {
    paragraph: usize,
    start: usize,
    end: usize,
    /// Its edges among removed text, and whether a removal holds its reference.
    spot: Option<([usize; 2], bool)>,
    author: &'a str,
    created: i64,
    body: &'a str,
    text: &'a str,
    thread: &'a CommentThread,
}

fn discussions(
    model: &Model,
    blocks: impl Iterator<Item = ObjectId>,
) -> Result<Vec<Discussion<'_>>> {
    let mut all = Vec::new();
    if model.comments().next().is_none() {
        return Ok(all);
    }
    let order: BTreeMap<_, _> = blocks.enumerate().map(|(index, id)| (id, index)).collect();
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
            spot: model.comment_spot(id).map(|spot| (spot.hidden, spot.held)),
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

/// Who made a change. A move is checked by the pairs of ids, which differ between two models.
#[derive(Clone, PartialEq, Eq)]
struct Who {
    author: String,
    time: Option<i64>,
    moved: bool,
}

impl Who {
    fn of(mark: &ReviewMark) -> Self {
        Self {
            author: mark.author.clone(),
            time: mark.time,
            moved: mark.moved,
        }
    }
}

/// Text with one format on which the same changes lie.
#[derive(Clone, PartialEq, Eq)]
struct Stretch {
    text: String,
    format: Format,
    inserted: Option<Who>,
    /// The move whose text this was inserted into.
    within: Option<Who>,
    removed: Option<Who>,
    changed: Option<(Who, Format)>,
}

type Pairs = Vec<RevisionId>;

fn first_format(formats: &[TextFormat], len: usize) -> (Format, usize) {
    match formats.first() {
        Some(run) if run.bytes.start == 0 => (run.format.clone(), run.bytes.end.min(len)),
        Some(run) => (Format::default(), run.bytes.start.min(len)),
        None => (Format::default(), len),
    }
}

/// Touching changes of one author are one entry with the time of the first, as in Word.
fn same_time(last: Option<Who>, next: &mut Option<Who>) {
    if let (Some(last), Some(next)) = (last, next)
        && last.author == next.author
        && !last.moved
        && !next.moved
    {
        next.time = last.time;
    }
}

/// The text with all changes, whatever entries and runs they are divided into.
fn stretches(model: &Model, id: ObjectId) -> Result<(Vec<Stretch>, Pairs)> {
    let Object::Paragraph(text) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    let mut all: Vec<Stretch> = Vec::new();
    let mut moves = Pairs::new();
    let mut who = |mark: &Option<ReviewMark>| {
        mark.as_ref().map(|mark| {
            if mark.moved && moves.last() != Some(&mark.id) {
                moves.push(mark.id);
            }
            Who::of(mark)
        })
    };
    for mut part in review_parts(text, model.text_formats(id)?, model.revisions(id)?) {
        while !part.text.is_empty() {
            let (format, mut end) = first_format(&part.formats, part.text.len());
            let mut old = None;
            if let Some((mark, previous)) = &part.changed {
                let (format, stop) = first_format(previous, end);
                end = stop;
                old = Some((who(&Some(mark.clone())), format));
            }
            let rest = part.split(end);
            let front = std::mem::replace(&mut part, rest);
            let mut next = Stretch {
                inserted: who(&front.inserted),
                within: who(&front.within),
                removed: who(&front.removed),
                changed: old.and_then(|(who, format)| Some((who?, format))),
                text: front.text,
                format,
            };
            if let Some(last) = all.last_mut() {
                same_time(last.inserted.clone(), &mut next.inserted);
                same_time(last.removed.clone(), &mut next.removed);
                if let (Some((last, _)), Some((next, _))) = (&last.changed, &mut next.changed)
                    && last.author == next.author
                {
                    next.time = last.time;
                }
                let joined = Stretch {
                    text: last.text.clone(),
                    ..next.clone()
                };
                if joined == *last {
                    last.text.push_str(&next.text);
                    continue;
                }
            }
            all.push(next);
        }
    }
    Ok((all, moves))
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

/// The changes of the paragraph itself and of its mark.
fn same_outside(expected: &Model, a: ObjectId, actual: &Model, b: ObjectId) -> Result<bool> {
    let paragraph = |model: &Model, id| -> Result<Option<(String, Option<i64>, PriorParagraph)>> {
        Ok(model.revisions(id)?.iter().find_map(|r| match &r.kind {
            RevisionKind::Paragraph { previous } => {
                Some((r.author.clone(), r.created_unix_ms, (**previous).clone()))
            }
            _ => None,
        }))
    };
    let mark = |model: &Model, id| -> Result<Option<(String, Format)>> {
        Ok(model.revisions(id)?.iter().find_map(|r| match &r.kind {
            RevisionKind::Formatting { mark, .. } => Some((r.author.clone(), mark.clone()?)),
            _ => None,
        }))
    };
    let end = |model: &Model, id| -> Result<[Option<Who>; 2]> {
        let end = review_end(model.revisions(id)?);
        Ok([end.inserted, end.removed].map(|mark| mark.as_ref().map(Who::of)))
    };
    if mark(expected, a)? != mark(actual, b)? || end(expected, a)? != end(actual, b)? {
        return Ok(false);
    }
    match (paragraph(expected, a)?, paragraph(actual, b)?) {
        (None, None) => Ok(true),
        (Some(a), Some(b)) => Ok((a.0, a.1) == (b.0, b.1)
            && a.2.format == b.2.format
            && same_flow(&a.2.flow, &b.2.flow)
            && style_key(expected, a.2.style)? == style_key(actual, b.2.style)?),
        _ => Ok(false),
    }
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

pub(super) fn verify(
    expected: &Model,
    actual: &Model,
    blocks: &[(ObjectId, ObjectId)],
) -> Result<()> {
    actual.validate_revisions()?;
    let before = discussions(expected, blocks.iter().map(|&(id, _)| id))?;
    if before != discussions(actual, blocks.iter().map(|&(_, id)| id))? {
        eprintln!(
            "stage=word_comment_verify expected={} actual={}",
            expected.comments().count(),
            actual.comments().count()
        );
        return Err(Error::Unrepresentable);
    }
    let mut mapped = BTreeMap::new();
    let mut reverse = BTreeMap::new();
    for &(a, b) in blocks {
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
        let (left, right) = (stretches(expected, a)?, stretches(actual, b)?);
        if left.0 != right.0
            || left.1.len() != right.1.len()
            || !same_outside(expected, a, actual, b)?
        {
            eprintln!("stage=word_revision_format paragraph={a:?}");
            return Err(Error::Unrepresentable);
        }
        for (old, new) in left.1.into_iter().zip(right.1) {
            if mapped.insert(old, new).is_some_and(|known| known != new)
                || reverse.insert(new, old).is_some_and(|known| known != old)
            {
                eprintln!("stage=word_revision_binding paragraph={a:?} revision={old:?}");
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}
