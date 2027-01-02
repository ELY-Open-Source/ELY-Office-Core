//! ECMA-376-1 §§17.3.1, 17.3.3.1 and 17.9, with the paragraph aliases of ECMA-376-4.
mod decoration;
mod frame;
mod numbering;
mod paragraph;
mod style_numbers;

use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Break, DiagnosticKind, Location, Model, ObjectId, ParagraphFlow, Theme, UnreadContent,
    UnreadKind, UnreadPlace,
};
use roxmltree::{Document, Node};

use self::numbering::Catalog;
use super::sections::one;
use crate::opc::Opc;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use decoration::{drawn, page_border_block, page_borders};
pub(super) use paragraph::{read_style, repeatable, write_style};
pub(super) use style_numbers::same_style;

fn definitions<'a>(book: &Opc<'a>) -> Result<Option<Document<'a>>> {
    book.single_related(book.main, "numbering")?
        .map(|path| xml::parse(book.xml(&path)?))
        .transpose()
}

/// The label of a list is text of the page, so no output may leave it out without saying so.
fn record_label(
    model: &mut Model,
    id: ObjectId,
    part: &Arc<str>,
    bytes: Range<usize>,
) -> Result<()> {
    Ok(model.record_unread(UnreadContent {
        kind: UnreadKind::Text,
        place: UnreadPlace::Inside(id),
        part: Arc::clone(part),
        bytes,
        size: [0; 2],
        flows: false,
    })?)
}

fn kind(node: Node<'_, '_>, w: &str) -> Result<Option<Break>> {
    if !node.has_tag_name((w, "br")) {
        return Ok(None);
    }
    match node.attribute((w, "type")) {
        None | Some("textWrapping") => Ok(None),
        Some("page") => Ok(Some(Break::Page)),
        Some("column") => Ok(Some(Break::Column)),
        _ => Err(Error::InvalidPackage),
    }
}

fn has_breaks(p: Node<'_, '_>, w: &str) -> bool {
    p.descendants()
        .any(|n| n.has_tag_name((w, "br")) && n.has_attribute((w, "type")))
}

pub(super) fn read_breaks(
    segments: &[super::Segment<'_, '_>],
    w: &str,
    model: &mut Model,
    id: ObjectId,
    budget: &mut usize,
) -> Result<()> {
    let mut breaks = Vec::new();
    for segment in segments {
        if let Some(value) = kind(segment.node, w)? {
            *budget = budget
                .checked_sub(size_of::<(usize, Break)>())
                .ok_or(Error::Limit)?;
            breaks.push((segment.bytes.start, value));
        }
    }
    if !breaks.is_empty() {
        let mut properties = model.paragraph_properties(id)?.clone();
        properties.breaks = breaks;
        model.set_paragraph_properties(id, properties)?;
    }
    Ok(())
}

fn read_properties(
    pr: Option<Node<'_, '_>>,
    w: &str,
    theme: Option<&Theme>,
) -> Result<ParagraphFlow> {
    pr.map(|node| read_style(node, w, theme))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn is_paragraph_change(revision: &eoc_model::Revision) -> bool {
    matches!(revision.kind, eoc_model::RevisionKind::Paragraph { .. })
}

pub(super) fn read(
    book: &Opc<'_>,
    body: Node<'_, '_>,
    w: &str,
    paragraphs: &[(usize, ObjectId)],
    model: &mut Model,
    styles: Option<Node<'_, '_>>,
) -> Result<()> {
    let doc = definitions(book)?;
    let mut catalog = Catalog::new(doc.as_ref().map(Document::root_element), book.class.word())?;
    let lost = style_numbers::read(book, styles, model, &mut catalog)?;
    if paragraphs.is_empty() {
        return Ok(());
    }
    let mut next = paragraphs.iter().copied().peekable();
    let part: Arc<str> = Arc::from(book.main);
    for (index, p) in super::paragraphs(body, book.class.word()).enumerate() {
        if next.peek().is_none() {
            break;
        }
        let pr = one(p, w, "pPr")?;
        let num = pr.map(|pr| one(pr, w, "numPr")).transpose()?.flatten();
        let key = num
            .map(|node| numbering::key(node, w))
            .transpose()?
            .flatten();
        // An override applies to the first use of that level in the entire document, not every batch.
        let Some((_, id)) = next.next_if(|(i, _)| *i == index) else {
            if let Some(key) = key {
                catalog.note(key);
            }
            continue;
        };
        let mut flow = read_properties(pr, w, model.theme())?;
        if let (Some(node), Some(key)) = (num, key) {
            match catalog.bind(key) {
                Ok(number) => flow.numbering = Some(number),
                Err(Error::Unsupported) => {
                    model.report(
                        DiagnosticKind::UnsupportedObject,
                        Location::Source {
                            part: Arc::clone(&part),
                            bytes: node.range(),
                            object: Some(id),
                        },
                    )?;
                    record_label(model, id, &part, node.range())?;
                }
                Err(error) => return Err(error),
            }
        }
        let prior = match pr.map(|pr| one(pr, w, "pPrChange")).transpose()?.flatten() {
            Some(change) if model.revisions(id)?.iter().any(is_paragraph_change) => {
                one(change, w, "pPr")?
            }
            _ => None,
        };
        if let Some(node) = prior.map(|pr| one(pr, w, "numPr")).transpose()?.flatten()
            && let Some(key) = numbering::key(node, w)?
        {
            match catalog.peek(key) {
                Ok(number) => model.record_prior_numbering(id, number)?,
                Err(Error::Unsupported) => model.report(
                    DiagnosticKind::UnsupportedObject,
                    Location::Source {
                        part: Arc::clone(&part),
                        bytes: node.range(),
                        object: Some(id),
                    },
                )?,
                Err(error) => return Err(error),
            }
        }
        if num.is_none() && !lost.is_empty() {
            let mut style = model.object_style(id)?;
            while let Some(key) = style {
                if let Some((_, part, bytes)) = lost.iter().find(|(id, _, _)| *id == key) {
                    record_label(model, id, part, bytes.clone())?;
                    break;
                }
                let own = model.named_style(key)?.map(|name| &name.flow);
                if own.is_some_and(|f| f.numbering.is_some() || f.suppress_numbering) {
                    break;
                }
                style = model.style(key)?.parent;
            }
        }
        if flow != ParagraphFlow::default() {
            let mut properties = model.paragraph_properties(id)?.clone();
            properties.flow = flow;
            model.set_paragraph_properties(id, properties)?;
        }
    }
    if next.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(())
}

fn type_name(value: Break) -> &'static str {
    match value {
        Break::Page => "page",
        Break::Column => "column",
    }
}

fn write_breaks(
    p: Node<'_, '_>,
    w: &str,
    target: &[(usize, Break)],
    edits: &mut Edits,
) -> Result<()> {
    if target.is_empty() && !has_breaks(p, w) {
        return Ok(());
    }
    let data = super::collect(p, w)?;
    let mut pending = target;
    for segment in data.segments {
        let node = segment.node;
        let bytes = segment.bytes;
        let count = pending.partition_point(|(at, _)| *at < bytes.end);
        let (here, later) = pending.split_at(count);
        pending = later;
        if here.first().is_some_and(|(at, _)| *at < bytes.start) {
            return Err(Error::Unrepresentable);
        }
        if node.has_tag_name((w, "br")) {
            let desired = here.first().map(|&(_, value)| value);
            if kind(node, w)? != desired {
                paragraph::break_type(node, w, desired.map(type_name), edits)?;
            }
        } else if !here.is_empty() {
            if !super::simple_content(node, w)
                || !(node.has_tag_name((w, "cr")) || node.has_tag_name((w, "t")))
            {
                return Err(Error::Unrepresentable);
            }
            let parent = node.parent_element().ok_or(Error::InvalidXml)?;
            let declaration = paragraph::namespace(parent, w);
            let prefix = super::prefix(parent, w)?;
            let mut start = bytes.start;
            let mut replacement = String::new();
            for &(at, value) in here {
                if data.text.as_bytes().get(at) != Some(&b'\n') {
                    return Err(Error::Unrepresentable);
                }
                replacement.push_str(&super::content(&prefix, &data.text[start..at])?);
                replacement.push_str(&format!(
                    r#"<w:br{declaration} w:type="{}"/>"#,
                    type_name(value)
                ));
                if replacement.len() > MAX_EXPANDED_BYTES {
                    return Err(Error::Limit);
                }
                start = at + 1;
            }
            replacement.push_str(&super::content(&prefix, &data.text[start..bytes.end])?);
            edits.replace(node.range(), replacement);
        }
    }
    if !pending.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn lists_changed(before: &Model, after: &Model) -> Result<bool> {
    if !before.walk_text().eq(after.walk_text()) {
        return Ok(true);
    }
    for id in after.walk_text() {
        if matches!(after.object(id)?, eoc_model::Object::Paragraph(_)) {
            let old = &before.paragraph_properties(id)?.flow;
            let new = &after.paragraph_properties(id)?.flow;
            if old.numbering != new.numbering || old.suppress_numbering != new.suppress_numbering {
                return Ok(true);
            }
        }
    }
    style_numbers::changed(before, after)
}

pub(super) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let ids = super::paragraph_ids(book, out, after)?;
    let mut ids = ids.into_iter().peekable();
    let w = book.class.word();
    let source = out.text(book.main)?;
    let document = xml::parse(source)?;
    let body = super::body(document.root_element(), book.class)?;
    let numbers = definitions(book)?;
    let mut catalog = Catalog::new(numbers.as_ref().map(Document::root_element), w)?;
    let mut definitions = numbering::Writer::new(&catalog);
    let renumber = lists_changed(before, after)?;
    let style_edits = if renumber {
        style_numbers::write(out, before, after, &mut catalog, &mut definitions)?
    } else {
        None
    };
    let mut edits = Edits::default();
    for (index, p) in super::paragraphs(body, w).enumerate() {
        let Some((_, id)) = ids.next_if(|(i, _)| *i == index) else {
            continue;
        };
        let target = after.paragraph_properties(id)?;
        let pr = one(p, w, "pPr")?;
        let old = read_properties(pr, w, before.theme())?;
        let mut binding = (None, None);
        if renumber
            && let Some(node) = pr.map(|pr| one(pr, w, "numPr")).transpose()?.flatten()
            && let Some(key) = numbering::key(node, w)?
        {
            match catalog.bind(key) {
                Ok(number) => {
                    binding.0 = Some(key);
                    if let Some(new) = &target.flow.numbering {
                        binding.1 =
                            Some(definitions.assign(&catalog, Some((key, &number)), new)?);
                    }
                }
                Err(Error::Unsupported) if target.flow.numbering.is_none() => {}
                Err(error) => return Err(error),
            }
        }
        if renumber
            && binding.0.is_none()
            && let Some(new) = &target.flow.numbering
        {
            binding.1 = Some(definitions.assign(&catalog, None, new)?);
        }
        paragraph::write(p, pr, w, &old, &target.flow, binding, &mut edits)?;
        write_breaks(p, w, &target.breaks, &mut edits)?;
    }
    if ids.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let updated = edits.apply(source)?;
    if updated != source {
        out.set(book.main, updated)?;
    }
    definitions.finish(book, out)?;
    if let Some((path, updated)) = style_edits {
        if out.text(&path)? != updated {
            out.set(&path, updated)?;
        }
        style_numbers::verify(out, after)?;
    }
    Ok(())
}
