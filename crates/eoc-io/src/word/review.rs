//! ECMA-376-1 §§17.13.4 and 17.13.5. The model uses final-text byte offsets.
mod changes;
mod comments;
mod earlier;
mod joined;
mod place;
mod render;
mod rows;
mod weave;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    Comment, CommentId, CommentReply, CommentSpot, CommentTarget, CommentThread, DiagnosticKind,
    Format, Location, Model, ModelError, Object, ObjectId, PriorParagraph, ReviewEnd, ReviewMark,
    ReviewPart, Revision, RevisionId, RevisionKind, StyleId, TextFormat, review_end, review_list,
    review_parts,
};
use roxmltree::Node;

use super::{Segment, collect, model_text, properties, references::note_run, whitespace};
use crate::opc::Opc;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use changes::tracked;
pub(super) use earlier::write as write_earlier;
pub(crate) use joined::join_source;
pub(super) use place::carried;
pub(super) use rows::{closed, ends_marked};
pub(super) use write::{defer, write};

pub(super) fn comment_marks(ns: &str, keys: &[i64]) -> (String, String) {
    (place::start(ns, keys), place::end(ns, keys))
}

fn charge(remaining: &mut usize, amount: usize) -> Result<()> {
    *remaining = remaining.checked_sub(amount).ok_or(Error::Limit)?;
    Ok(())
}

/// The only child with this name.
fn child<'a, 'i>(parent: Node<'a, 'i>, w: &str, tag: &str) -> Result<Option<Node<'a, 'i>>> {
    changes::one(parent, w, tag).map_err(|_| Error::Unrepresentable)
}

fn attr(value: &str) -> Result<String> {
    Ok(xml::escape(value)?
        .replace('\t', "&#9;")
        .replace('\n', "&#10;"))
}

fn number(n: Node<'_, '_>, w: &str) -> Result<i64> {
    n.attribute((w, "id"))
        .and_then(|s| s.trim().parse().ok())
        .ok_or(Error::Unsupported)
}

fn metadata<'a>(n: Node<'a, '_>, w: &str) -> Result<(&'a str, Option<i64>)> {
    let author = n
        .attribute((w, "author"))
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Unsupported)?;
    Ok((author, created(n, w)?))
}

fn created(n: Node<'_, '_>, w: &str) -> Result<Option<i64>> {
    n.attribute((w, "date"))
        .map(crate::timestamp::parse)
        .transpose()
        .map_err(|_| Error::Unsupported)
}

fn edge(segments: &[Segment<'_, '_>], position: usize) -> usize {
    let i = segments.partition_point(|s| s.node.range().start < position);
    if i == 0 { 0 } else { segments[i - 1].bytes.end }
}

fn append(out: &mut String, text: &str, budget: &mut usize) -> Result<()> {
    charge(budget, text.len())?;
    out.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    out.push_str(text);
    Ok(())
}

#[derive(Default)]
struct Ids {
    used: BTreeSet<i64>,
    next: i64,
}

impl Ids {
    fn reserve(&mut self, root: Node<'_, '_>, w: &str) {
        self.used
            .extend(root.descendants().filter_map(|n| number(n, w).ok()));
    }

    fn allocate(&mut self) -> Result<i64> {
        while !self.used.insert(self.next) {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        }
        Ok(self.next)
    }
}

#[derive(Default)]
pub(super) struct Reader<'a> {
    comments: comments::Reader<'a>,
    moves: Option<changes::Moves>,
    style: Option<StyleId>,
}

impl<'a> Reader<'a> {
    /// The style is the one of paragraphs that name none.
    pub(super) fn new(style: Option<StyleId>) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    pub(super) fn read(
        &mut self,
        book: &Opc<'a>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        match self.paragraph(book, p, segments, id, model, remaining) {
            Err(
                Error::Unsupported
                | Error::Model(ModelError::InvalidLocation | ModelError::InvalidComment),
            ) => {
                model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
                Ok(())
            }
            result => result,
        }
    }

    fn paragraph(
        &mut self,
        book: &Opc<'a>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let w = book.class.word();
        if p.descendants()
            .any(|n| changes::tracked(n, w) && xml::selected(n) && !super::boxes::inside(n, p))
        {
            let text = model_text(model, id)?;
            let source = (&*model, self.style, text);
            let revisions = changes::read(book, p, segments, source, &mut self.moves, remaining)?;
            model.record_revisions(id, revisions)?;
        }
        self.comments.read(book, p, segments, id, model, remaining)
    }
}

#[cfg(test)]
mod tests;
