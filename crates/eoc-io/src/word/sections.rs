//! ECMA-376-1 §§17.6, 17.10, 17.15, 17.16. The XML marker ends a section, the model anchors its start.
mod headers;
mod notes;
mod page;
mod settings;
mod write;

use eoc_model::{Model, ObjectId, Section};
use roxmltree::Node;

use self::settings::Flags;
use crate::opc::Opc;
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(crate) use headers::{
    RunningLine, RunningText, texts as running_texts, write_lines as write_running_lines,
};
pub(super) use notes::footnote_columns;
pub(super) use page::measure;
pub(super) use settings::{read_settings, source as settings_source};
pub(super) use write::{attributes, write};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    Paragraph(usize),
    Body,
}

struct Source<'a, 'i> {
    paragraphs: Vec<Node<'a, 'i>>,
    /// The last one has no element when the text ends without section properties.
    markers: Vec<(Site, Option<Node<'a, 'i>>)>,
}

impl Source<'_, '_> {
    fn empty_tail(&self) -> bool {
        let empty =
            |n: Node<'_, '_>| n.attributes().len() == 0 && n.children().all(super::whitespace);
        matches!(self.markers.as_slice(), [(Site::Body, node)] if node.is_none_or(empty))
    }
}

pub(super) fn one<'a, 'i>(
    parent: Node<'a, 'i>,
    w: &str,
    key: &str,
) -> Result<Option<Node<'a, 'i>>> {
    let mut values = xml::children(parent).filter(|child| child.has_tag_name((w, key)));
    let node = values.next();
    if values.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(node)
}

pub(super) fn on(value: Option<&str>, default: bool) -> Result<bool> {
    match value {
        None => Ok(default),
        Some("true" | "on" | "1") => Ok(true),
        Some("false" | "off" | "0") => Ok(false),
        _ => Err(Error::InvalidPackage),
    }
}

pub(super) fn decimal(value: Option<&str>) -> Result<Option<i32>> {
    value
        .map(|s| s.trim_ascii().parse().map_err(|_| Error::InvalidPackage))
        .transpose()
}

fn flag(parent: Node<'_, '_>, w: &str, name: &str) -> Result<bool> {
    match one(parent, w, name)? {
        Some(node) => on(node.attribute((w, "val")), true),
        None => Ok(false),
    }
}

fn source<'a, 'i>(body: Node<'a, 'i>, w: &'static str) -> Result<Source<'a, 'i>> {
    let mut paragraphs = Vec::new();
    let mut markers = Vec::new();
    for p in super::blocks(body, w).filter(|n| n.has_tag_name((w, "p"))) {
        if let Some(properties) = one(p, w, "pPr")?
            && let Some(section) = one(properties, w, "sectPr")?
        {
            markers.push((Site::Paragraph(paragraphs.len()), Some(section)));
        }
        paragraphs.push(p);
    }
    let last = one(body, w, "sectPr")?;
    let ended = match markers.last() {
        Some(&(Site::Paragraph(index), _)) => index + 1,
        _ => 0,
    };
    if last.is_some() || ended < paragraphs.len() {
        markers.push((Site::Body, last));
    }
    Ok(Source {
        paragraphs,
        markers,
    })
}

pub(super) fn read(
    book: &Opc<'_>,
    body: Node<'_, '_>,
    w: &str,
    paragraphs: &[(usize, ObjectId)],
    model: &mut Model,
    shared: &super::Shared<'_, '_, '_>,
) -> Result<()> {
    if paragraphs.is_empty() {
        return Ok(());
    }
    let source = source(body, book.class.word())?;
    if source.markers.is_empty() {
        return Ok(());
    }
    let flags = Flags::read(book)?;
    let mut headers = headers::Catalog::new(book)?.measured(super::unread::line_height(model));
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut start = 0;
    let mut fields = None;
    for (site, node) in source.markers {
        let end = match site {
            Site::Paragraph(index) => index + 1,
            Site::Body => source.paragraphs.len(),
        };
        let position = paragraphs.partition_point(|(index, _)| *index < start);
        let candidate = paragraphs.get(position).filter(|(index, _)| *index < end);
        let previous = start;
        start = end;
        let Some(&(index, id)) = candidate else {
            continue;
        };
        // An earlier batch may contain a normal paragraph or just standalone graphics.
        let mut first = true;
        for &p in &source.paragraphs[previous..index] {
            let fields = fields.get_or_insert_with(|| super::runs::fields(body, w));
            let objects = super::inline(p, book.class, fields, &mut remaining)?;
            if !super::standalone(p, &objects) {
                first = false;
                break;
            }
        }
        if !first {
            continue;
        }
        remaining = remaining
            .checked_sub(size_of::<Section>())
            .ok_or(Error::Limit)?;
        let mut section = match node {
            Some(node) => page::read(node, w, flags, model.theme())?,
            None => page::implied(flags),
        };
        if let Some(node) = node {
            headers.load(book, node, &mut section, &mut remaining)?;
        }
        let mut properties = model.paragraph_properties(id)?.clone();
        properties.section = Some(Box::new(section));
        model.set_paragraph_properties(id, properties)?;
        if let Some(node) = node {
            headers.stories(book, node, id, model, shared, &mut remaining)?;
            super::undrawn::section(model, &book.main.into(), node, w, id)?;
        }
    }
    Ok(())
}
