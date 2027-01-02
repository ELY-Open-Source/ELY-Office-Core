mod threads;
mod vml;
mod write;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CellAddress, CellPoint, Comment, CommentId, CommentTarget, CommentThread, Model, NoteBox,
    ObjectId,
};
use roxmltree::{Document, Node};

use super::{
    COLUMNS, ROWS, address, child, children, constraints, number, reference, root, strings,
};
use crate::opc::{self, Opc, relationship};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use threads::{fresh_ids, rename_ids};
pub(super) use write::{discard, link, write};

pub(crate) const COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml";
const VML: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const THREADS: &str = "application/vnd.ms-excel.threadedcomments+xml";
const PERSONS: &str = "application/vnd.ms-excel.person+xml";
pub(crate) const EXTRA: &str = "urn:elyoffice:spreadsheet:note:1";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

type Cell = (u32, u32);

#[derive(Clone, Copy)]
struct Item<'a> {
    cell: Cell,
    data: &'a Comment,
    thread: &'a CommentThread,
    /// Threads have no box of their own to show.
    visible: Option<bool>,
    place: Option<NoteBox>,
    /// The comment itself and the one that it was first copied from.
    ids: [CommentId; 2],
}

/// The corners of the box of a note, or of the one that new notes get.
fn corners(cell: Cell, place: Option<NoteBox>) -> [CellPoint; 2] {
    if let Some(place) = place {
        return place.at(cell);
    }
    let (row, column) = cell;
    let from = CellPoint {
        row: row.saturating_sub(1).min(ROWS - 5),
        column: (column + 1).min(COLUMNS - 3),
        offset: [0; 2],
    };
    let to = CellPoint {
        row: from.row + 4,
        column: from.column + 2,
        offset: [0; 2],
    };
    [from, to]
}

struct Change<'a> {
    previous: Item<'a>,
    next: Option<Item<'a>>,
    transfer: bool,
}

/// A note as the source file holds it, for its place on another sheet or for a copy.
struct Carried<'a> {
    previous: Item<'a>,
    comment: String,
    shape: Option<String>,
}

#[derive(Default)]
struct Plan<'a> {
    changes: BTreeMap<Cell, Change<'a>>,
    added: BTreeMap<Cell, Item<'a>>,
    carried: BTreeMap<Cell, Carried<'a>>,
}

fn push(out: &mut String, text: &str) -> Result<()> {
    if text.len() > MAX_EXPANDED_BYTES.saturating_sub(out.len()) {
        return Err(Error::Limit);
    }
    out.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    out.push_str(text);
    Ok(())
}

/// The markup of an element with the names that its ancestors declare.
fn standalone(node: Node<'_, '_>) -> Result<String> {
    let text = &node.document().input_text()[node.range()];
    let mut ignorable = None;
    for outer in node.ancestors() {
        ignorable = ignorable.or(outer.attribute((MC, "Ignorable")));
    }
    let ignorable = ignorable.filter(|_| !node.has_attribute((MC, "Ignorable")));
    let start = &text[..text.find('>').ok_or(Error::InvalidXml)?];
    let mut extra = String::new();
    for ns in node.namespaces() {
        let (name, used) = match ns.name() {
            None => ("xmlns".to_owned(), true),
            Some("xml") => continue,
            Some(prefix) => (
                format!("xmlns:{prefix}"),
                text.contains(&format!("{prefix}:"))
                    || text.contains(&format!(r#"Requires="{prefix}""#))
                    || ignorable.is_some() && ns.uri() == MC
                    || ignorable.is_some_and(|list| {
                        list.split_ascii_whitespace().any(|name| name == prefix)
                    }),
            ),
        };
        if used && !start.contains(&format!("{name}=")) {
            extra.push_str(&format!(r#" {name}="{}""#, xml::escape(ns.uri())?));
        }
        if let (Some(list), Some(prefix), true) = (ignorable, ns.name(), ns.uri() == MC)
            && !extra.contains(":Ignorable=")
        {
            extra.push_str(&format!(r#" {prefix}:Ignorable="{}""#, xml::escape(list)?));
        }
    }
    let at = text
        .find([' ', '\t', '\r', '\n', '>', '/'])
        .ok_or(Error::InvalidXml)?;
    Ok(format!("{}{extra}{}", &text[..at], &text[at..]))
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

/// The link to the shapes of the notes. Excel keeps it in a branch for VML in strict workbooks.
fn legacy_drawing<'a, 'i>(sheet: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let ns = sheet.tag_name().namespace();
    let for_vml = |n: Node<'_, '_>| {
        n.has_tag_name((MC, "Choice"))
            && n.attribute("Requires").is_some_and(|list| {
                list.split_ascii_whitespace()
                    .all(|p| n.lookup_namespace_uri(Some(p)) == Some(vml::V))
            })
    };
    let mut found = sheet.descendants().filter(|n| {
        n.tag_name().name() == "legacyDrawing"
            && n.tag_name().namespace() == ns
            && (xml::selected(*n) || n.parent_element().is_some_and(for_vml))
    });
    let node = found.next();
    if found.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(node)
}

struct Sources {
    comments: Option<String>,
    threads: Option<String>,
    shapes: Option<String>,
}

/// Takes the link `name` to a drawing out of a worksheet.
pub(super) fn detach_drawing(source: String, ns: &str, name: &'static str) -> Result<String> {
    crate::xml::blocks::in_frame(source, |source| remove_drawing(source, ns, name))
}

fn remove_drawing(source: String, ns: &str, name: &'static str) -> Result<String> {
    let doc = xml::parse(&source)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let node = match name {
        "legacyDrawing" => legacy_drawing(sheet)?,
        _ => child(sheet, name)?,
    };
    if let Some(node) = node {
        if node.has_children() || node.attributes().len() != 1 {
            return Err(Error::Unrepresentable);
        }
        let only = |n: &Node<'_, '_>| n.children().filter(Node::is_element).count() == 1;
        let outer = node
            .ancestors()
            .skip(1)
            .take_while(|n| n.tag_name().namespace() == Some(MC) && only(n))
            .last()
            .unwrap_or(node);
        let mut edits = Edits::default();
        edits.replace(outer.range(), String::new());
        return edits.apply(&source);
    }
    Ok(source)
}

impl Sources {
    /// True for notes whose shapes were in a part that is missing. Threads are shown by parts of their own.
    fn shapeless(&self, book: &Opc<'_>) -> bool {
        self.threads.is_none()
            && self
                .shapes
                .as_ref()
                .is_some_and(|shapes| book.parts.absent(shapes))
    }

    fn find(book: &Opc<'_>, path: &str, sheet: Node<'_, '_>) -> Result<Self> {
        let comments = book.single_related(path, "comments")?;
        let threads = book.single_related(path, "threadedComment")?;
        let shapes = legacy_drawing(sheet)?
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
        shapes: &BTreeMap<Cell, vml::Shown>,
        boxes: &BTreeMap<String, [CellPoint; 2]>,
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
            let shape = shapes.get(&at);
            let note = model.record_cell_note(
                Comment {
                    target: target(id, at),
                    author: name.clone(),
                    created_unix_ms: created,
                    text,
                },
                shape.map_or(visible, |shape| shape.visible),
            )?;
            // The drawing of a strict workbook states the box more finely than the older shape.
            let number = node.attribute("shapeId").unwrap_or_default();
            let place = boxes.get(number).copied();
            let place = place.or(shape.and_then(|shape| shape.corners));
            let place = place.and_then(|corners| NoteBox::new(at, corners));
            model.record_cell_note_box(note, place)?;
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
            !links.values().any(|link| {
                ["comments", "threadedComment"]
                    .iter()
                    .any(|kind| link.matches(book.class, kind))
            })
        }) {
            return Ok(());
        }
        let sources = Sources::find(book, path, sheet)?;
        // Excel drops the notes of a sheet when the part with their shapes is missing.
        if sources.shapeless(book) {
            if let Some(hidden) = &sources.comments
                && !book.parts.absent(hidden)
            {
                book.parts.note_unlinked(hidden, "");
            }
            return Ok(());
        }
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
                Some(name) => vml::shown(&part(book, name, VML)?)?,
                None => BTreeMap::new(),
            };
            let drawing = super::drawings::part(book, path, sheet)?;
            let boxes = match drawing.filter(|_| book.class == Conformance::Strict) {
                Some(drawing) => super::drawings::note_boxes(book, &drawing)?,
                None => BTreeMap::new(),
            };
            legacy.read(model, id, &shapes, &boxes, remaining)?;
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
