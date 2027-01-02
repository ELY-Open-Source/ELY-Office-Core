//! ODF 1.2 Part 1 and 1.3/1.4 Part 3 §§5.5 and 14.1–14.2.
mod comments;
mod read;
#[cfg(test)]
mod tests;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    Comment, CommentId, CommentReply, CommentTarget, CommentThread, Model, ModelError, Object,
    ObjectId, Revision, RevisionId, RevisionKind, TextFormat,
};
use roxmltree::Node;

use super::{CONTENT, OFFICE, TEXT, paragraph, pictures, properties, protected, runs, text, units};
use crate::odf::{self, LOEXT, STYLES};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result, timestamp};

const DC: &str = "http://purl.org/dc/elements/1.1/";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const META: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";

fn charge(budget: &mut usize, cost: usize) -> Result<()> {
    *budget = budget.checked_sub(cost).ok_or(Error::Limit)?;
    Ok(())
}

fn raw<'a>(n: Node<'a, '_>) -> &'a str {
    &n.document().input_text()[n.range()]
}

fn key<'a>(n: Node<'a, '_>, name: (&str, &str)) -> Result<&'a str> {
    n.attribute(name)
        .filter(|v| !v.trim().is_empty())
        .ok_or(Error::Unsupported)
}

fn supported(e: ModelError) -> Error {
    match e {
        ModelError::InvalidLocation | ModelError::InvalidComment => Error::Unsupported,
        ModelError::ResourceLimit => Error::Limit,
        _ => Error::Model(e),
    }
}

fn extended(root: Node<'_, '_>, styles: Option<Node<'_, '_>>) -> bool {
    root.attribute((OFFICE, "version")) == Some("1.4")
        && (odf::extension(root).is_some() || styles.is_some_and(|s| odf::extension(s).is_some()))
}

fn metadata(node: Node<'_, '_>, budget: &mut usize) -> Result<(String, i64)> {
    let scalar = |tag| -> Result<&str> {
        let mut items = node.children().filter(|n| n.has_tag_name((DC, tag)));
        let part = items.next().ok_or(Error::Unsupported)?;
        if items.next().is_some() || !part.children().all(|n| n.is_text()) {
            return Err(Error::Unsupported);
        }
        part.text()
            .filter(|v| !v.trim().is_empty())
            .ok_or(Error::Unsupported)
    };
    let author = scalar("creator")?;
    let date = timestamp::parse(scalar("date")?.trim()).map_err(|e| {
        if e == Error::Limit {
            e
        } else {
            Error::Unsupported
        }
    })?;
    charge(budget, author.len())?;
    Ok((author.to_owned(), date))
}

fn metadata_xml(author: &str, time: i64) -> Result<String> {
    Ok(format!(
        r#"<dc:creator xmlns:dc="{DC}">{}</dc:creator><dc:date xmlns:dc="{DC}">{}</dc:date>"#,
        escape(author)?,
        timestamp::format(time)?
    ))
}

fn marker(n: Node<'_, '_>) -> bool {
    matches!(
        (n.tag_name().namespace(), n.tag_name().name()),
        (Some(OFFICE), "annotation" | "annotation-end")
            | (Some(TEXT), "change" | "change-start" | "change-end")
    )
}

pub(super) fn present(p: Node<'_, '_>) -> bool {
    p.descendants().skip(1).any(marker)
}

#[derive(Clone)]
struct Pair<'a, 'i> {
    open: Node<'a, 'i>,
    close: Option<Node<'a, 'i>>,
    bytes: Range<usize>,
}

struct Change<'a, 'i> {
    pair: Pair<'a, 'i>,
    region: Node<'a, 'i>,
    kind: RevisionKind,
    author: String,
    time: i64,
}

struct Discussion<'a, 'i> {
    root: Comment,
    thread: CommentThread,
    marks: Vec<Pair<'a, 'i>>,
}

#[derive(Default)]
struct Parsed<'a, 'i> {
    changes: Vec<Change<'a, 'i>>,
    discussions: Vec<Discussion<'a, 'i>>,
}

pub(super) struct Reader<'a, 'i> {
    regions: BTreeMap<&'a str, Option<Node<'a, 'i>>>,
    counts: BTreeMap<(bool, &'a str), [usize; 3]>,
    restricted: Vec<Range<usize>>,
    direct: Option<properties::Direct<'a, 'i>>,
    extended: bool,
}

impl<'a, 'i> Reader<'a, 'i> {
    pub(super) fn new(body: Node<'a, 'i>, styles: Option<Node<'a, 'i>>) -> Result<Self> {
        let mut regions = BTreeMap::new();
        let mut counts = BTreeMap::new();
        let src = body.document().input_text();
        if src.contains("change-id") || src.contains("annotation") {
            if body
                .children()
                .filter(|n| n.has_tag_name((TEXT, "tracked-changes")))
                .nth(1)
                .is_some()
            {
                return Err(Error::InvalidPackage);
            }
            for n in body.descendants().filter(Node::is_element) {
                if n.has_tag_name((TEXT, "changed-region"))
                    && n.parent_element().is_some_and(|g| {
                        g.has_tag_name((TEXT, "tracked-changes"))
                            && g.parent_element() == Some(body)
                    })
                {
                    if let Some(key) = n
                        .attribute((XML, "id"))
                        .or_else(|| n.attribute((TEXT, "id")))
                    {
                        let same = n.attribute((TEXT, "id")).is_none_or(|id| id == key);
                        regions
                            .entry(key)
                            .and_modify(|v| *v = None)
                            .or_insert(same.then_some(n));
                    }
                } else if marker(n) {
                    let annotation = n.tag_name().namespace() == Some(OFFICE);
                    let attr = if annotation {
                        (OFFICE, "name")
                    } else {
                        (TEXT, "change-id")
                    };
                    let Some(key) = n.attribute(attr) else {
                        continue;
                    };
                    let part = match n.tag_name().name() {
                        "change" => 2,
                        "change-end" | "annotation-end" => 1,
                        _ => 0,
                    };
                    counts.entry((annotation, key)).or_insert([0usize; 3])[part] += 1;
                }
            }
        }
        let root = body.document().root_element();
        let direct = counts
            .values()
            .any(|v| v[2] != 0)
            .then(|| properties::Direct::new(root, styles))
            .transpose()?;
        Ok(Self {
            regions,
            counts,
            restricted: runs::restricted(body),
            direct,
            extended: extended(root, styles),
        })
    }

    pub(super) fn read(
        &self,
        p: Node<'a, 'i>,
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<bool> {
        if !present(p) {
            return Ok(false);
        }
        let mut budget = *remaining;
        let mut leaves = Vec::new();
        let parsed = self.parse(p, id, paragraph(model, id)?, &mut budget, Some(&mut leaves))?;
        let mut changes = Vec::new();
        changes
            .try_reserve_exact(parsed.changes.len())
            .map_err(|_| Error::Limit)?;
        for change in parsed.changes {
            changes.push(Revision {
                id: RevisionId::new()?,
                end: false,
                removed: Vec::new(),
                bytes: change.pair.bytes,
                author: change.author,
                created_unix_ms: Some(change.time),
                kind: change.kind,
            });
        }
        if !changes.is_empty() {
            model.record_revisions(id, changes).map_err(supported)?;
        }
        for item in parsed.discussions {
            model
                .record_comment(item.root, item.thread)
                .map_err(supported)?;
        }
        if leaves.len() > 1 && model.text_edits(id).is_none() {
            charge(&mut budget, leaves.len() * size_of::<runs::Span>())?;
            model.record_text_runs(id, &leaves)?;
        }
        *remaining = budget;
        Ok(true)
    }
}

pub(super) struct Pending {
    paragraphs: BTreeMap<usize, (ObjectId, Vec<write::Mark>)>,
    local_extension: Option<String>,
    removed: BTreeSet<String>,
}

pub(crate) use write::release;

pub(super) fn prepare(
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[(usize, ObjectId)],
) -> Result<Pending> {
    write::prepare(before, after, out, ids).map_err(output_error)
}

impl Pending {
    pub(super) fn finish(self, after: &Model, out: &mut Parts) -> Result<()> {
        write::finish(self, after, out).map_err(output_error)
    }
}

fn output_error(e: Error) -> Error {
    match e {
        Error::InvalidXml | Error::Unsupported => Error::Unrepresentable,
        _ => e,
    }
}
