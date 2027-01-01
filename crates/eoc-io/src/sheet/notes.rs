mod threads;
mod vml;
mod write;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellAddress, Comment, CommentTarget, Model, ObjectId};
use roxmltree::{Document, Node};

use super::{
    COLUMNS, ROWS, address, child, children, constraints, number, reference, root, strings,
};
use crate::opc::{self, Opc, relationship};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use write::write;

pub(crate) const COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml";
const VML: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const THREADS: &str = "application/vnd.ms-excel.threadedcomments+xml";
const PERSONS: &str = "application/vnd.ms-excel.person+xml";
const THREAD_REL: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";
pub(super) const PERSON_REL: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/person";
pub(crate) const EXTRA: &str = "urn:elyoffice:spreadsheet:note:1";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

type Cell = (u32, u32);

#[derive(Clone, Copy)]
struct Item<'a> {
    cell: Cell,
    data: &'a Comment,
    visible: Option<bool>,
}

struct Change<'a> {
    previous: Item<'a>,
    next: Option<Item<'a>>,
    transfer: bool,
}

#[derive(Default)]
struct Plan<'a> {
    changes: BTreeMap<Cell, Change<'a>>,
    added: BTreeMap<Cell, Item<'a>>,
    copy: bool,
}

fn push(out: &mut String, text: &str) -> Result<()> {
    if text.len() > MAX_EXPANDED_BYTES.saturating_sub(out.len()) {
        return Err(Error::Limit);
    }
    out.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    out.push_str(text);
    Ok(())
}

fn target(table: ObjectId, (row, column): Cell) -> CommentTarget {
    CommentTarget::Cell(CellAddress { table, row, column })
}

fn required<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name).ok_or(Error::InvalidXml)
}

fn one<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> Result<Node<'a, 'i>> {
    child(node, name)?.ok_or(Error::InvalidXml)
}

fn part<'a>(book: &Opc<'a>, path: &str, ty: &str) -> Result<Document<'a>> {
    let types = xml::parse(book.xml(opc::TYPES)?)?;
    if opc::declaration(types.root_element(), path)?.attribute("ContentType") != Some(ty) {
        return Err(Error::InvalidPackage);
    }
    xml::parse(book.xml(path)?)
}

fn related(book: &Opc<'_>, from: &str, kind: &str) -> Result<Option<String>> {
    let mut matches = book
        .links
        .get(from)
        .into_iter()
        .flat_map(|s| s.values())
        .filter(|r| r.kind == kind);
    let Some(link) = matches.next() else {
        return Ok(None);
    };
    if link.external || matches.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(Some(relationship::resolve(from, &link.target)?))
}

struct Sources {
    comments: Option<String>,
    threads: Option<String>,
    shapes: Option<String>,
}

pub(super) fn allowed(
    book: &Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    before: &Model,
    id: ObjectId,
) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    if before.cell_comments(id).next().is_none() {
        return Ok(ids);
    }
    let sources = Sources::find(book, path, sheet)?;
    if let Some(vml) = &sources.shapes
        && (book.links.contains_key(vml) || !vml::only_notes(&part(book, vml, VML)?)?)
    {
        return Err(Error::Unrepresentable);
    }
    let drawing =
        child(sheet, "legacyDrawing")?.and_then(|n| n.attribute((book.class.rel(), "id")));
    if let Some(links) = book.links.get(path) {
        for (id, link) in links {
            if link.matches(book.class, "comments") && sources.comments.is_some()
                || link.kind == THREAD_REL && sources.threads.is_some()
                || link.matches(book.class, "vmlDrawing") && drawing == Some(id.as_str())
            {
                ids.insert(id.clone());
            }
        }
    }
    Ok(ids)
}

pub(super) fn detach_drawing(source: String, ns: &str) -> Result<String> {
    crate::xml::blocks::in_frame(source, |source| remove_drawing(source, ns))
}

fn remove_drawing(source: String, ns: &str) -> Result<String> {
    let doc = xml::parse(&source)?;
    if let Some(node) = child(root(&doc, ns, "worksheet")?, "legacyDrawing")? {
        if node.parent() != Some(doc.root_element())
            || node.has_children()
            || node.attributes().len() != 1
        {
            return Err(Error::Unrepresentable);
        }
        let mut edits = Edits::default();
        edits.replace(node.range(), String::new());
        return edits.apply(&source);
    }
    Ok(source)
}

impl Sources {
    fn find(book: &Opc<'_>, path: &str, sheet: Node<'_, '_>) -> Result<Self> {
        let comments = book.single_related(path, "comments")?;
        let threads = related(book, path, THREAD_REL)?;
        let shapes = child(sheet, "legacyDrawing")?
            .map(|node| {
                let id = node
                    .attribute((book.class.rel(), "id"))
                    .ok_or(Error::InvalidXml)?;
                book.related(path, id, "vmlDrawing")
            })
            .transpose()?;
        Ok(Self {
            comments,
            threads,
            shapes,
        })
    }
}

struct Legacy<'a, 'i> {
    authors: Node<'a, 'i>,
    names: Vec<String>,
    list: Node<'a, 'i>,
    entries: BTreeMap<Cell, Node<'a, 'i>>,
    placeholders: BTreeMap<String, Cell>,
}

impl<'a, 'i> Legacy<'a, 'i> {
    fn parse(doc: &'a Document<'i>, ns: &str) -> Result<Self> {
        let comments = root(doc, ns, "comments")?;
        let authors = one(comments, "authors")?;
        let names = children(authors, "author")
            .map(strings::value)
            .collect::<Result<Vec<_>>>()?;
        let markers = names
            .iter()
            .map(|s| threads::marker(s))
            .collect::<Result<Vec<_>>>()?;
        let list = one(comments, "commentList")?;
        let mut entries = BTreeMap::new();
        let mut placeholders = BTreeMap::new();
        for node in children(list, "comment") {
            let at = address(required(node, "ref")?)?;
            if entries.insert(at, node).is_some() {
                return Err(Error::InvalidXml);
            }
            let author = number(required(node, "authorId")?)? as usize;
            if let Some(marker) = markers.get(author).ok_or(Error::InvalidXml)?
                && placeholders.insert(marker.clone(), at).is_some()
            {
                return Err(Error::Unsupported);
            }
        }
        Ok(Self {
            authors,
            names,
            list,
            entries,
            placeholders,
        })
    }

    fn read(
        &self,
        model: &mut Model,
        id: ObjectId,
        shapes: &BTreeMap<Cell, bool>,
        remaining: &mut usize,
    ) -> Result<()> {
        let threaded: BTreeSet<_> = self.placeholders.values().copied().collect();
        for (&at, &node) in &self.entries {
            if threaded.contains(&at) {
                continue;
            }
            let index = number(required(node, "authorId")?)? as usize;
            let name = self.names.get(index).ok_or(Error::InvalidXml)?;
            let text = legacy_text(one(node, "text")?)?;
            spend(remaining, name, &text)?;
            let created = node
                .attribute((EXTRA, "created"))
                .map(crate::timestamp::parse)
                .transpose()?
                .unwrap_or(0);
            let visible = match node.attribute((EXTRA, "visible")) {
                Some("1" | "true") => true,
                Some("0" | "false") | None => false,
                Some(_) => return Err(Error::InvalidXml),
            };
            model.record_cell_note(
                Comment {
                    target: target(id, at),
                    author: name.clone(),
                    created_unix_ms: created,
                    text,
                },
                shapes.get(&at).copied().unwrap_or(visible),
            )?;
        }
        Ok(())
    }
}

fn legacy_text(text: Node<'_, '_>) -> Result<String> {
    if let Some(t) = child(text, "t")? {
        if children(text, "r").next().is_some() {
            return Err(Error::InvalidXml);
        }
        return strings::value(t);
    }
    let mut value = String::new();
    for run in children(text, "r") {
        value.push_str(&strings::value(one(run, "t")?)?);
    }
    Ok(value)
}

fn spend(remaining: &mut usize, name: &str, text: &str) -> Result<()> {
    *remaining = remaining
        .checked_sub(size_of::<Comment>() + name.len() + text.len())
        .ok_or(Error::Limit)?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Reader {
    people: Option<BTreeMap<String, String>>,
    parts: BTreeSet<String>,
    ids: BTreeSet<String>,
}

impl Reader {
    pub(super) fn read(
        &mut self,
        book: &Opc<'_>,
        path: &str,
        sheet: Node<'_, '_>,
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        if book.links.get(path).is_none_or(|links| {
            !links
                .values()
                .any(|link| link.matches(book.class, "comments") || link.kind == THREAD_REL)
        }) {
            return Ok(());
        }
        let sources = Sources::find(book, path, sheet)?;
        for source in [&sources.comments, &sources.threads, &sources.shapes]
            .into_iter()
            .flatten()
        {
            if !self.parts.insert(source.clone()) {
                return Err(Error::InvalidPackage);
            }
        }
        let mut placeholders = BTreeMap::new();
        if let Some(name) = &sources.comments {
            let comments = part(book, name, COMMENTS)?;
            let legacy = Legacy::parse(&comments, book.class.sheet())?;
            let shapes = match &sources.shapes {
                Some(name) => vml::visibility(&part(book, name, VML)?)?,
                None => BTreeMap::new(),
            };
            legacy.read(model, id, &shapes, remaining)?;
            placeholders = legacy.placeholders;
        }
        if let Some(name) = &sources.threads {
            let people = match &self.people {
                Some(p) => p,
                None => self.people.insert(threads::people(book)?),
            };
            let doc = part(book, name, THREADS)?;
            let threads = threads::index(&doc, &placeholders, &mut self.ids)?;
            threads::read(threads, people, id, model, remaining)?;
        } else if !placeholders.is_empty() {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}
