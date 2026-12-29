use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use roxmltree::Node;

use super::{Candidate, ExternalKind, Target, drawing};
use crate::opc::Opc;
use crate::word::{content, diagnostics, prefix, set_text};
use crate::{Conformance, Error, Parts, Result, xml};

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");
const VML: &str = "urn:schemas-microsoft-com:vml";

#[derive(PartialEq, Eq)]
pub(super) struct Anchor {
    class: Conformance,
    occurrence: usize,
    simple: bool,
    instruction: String,
}

fn argument<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let input = rest.trim_start();
    let (value, tail) = if let Some(quoted) = input.strip_prefix('"') {
        let (value, tail) = quoted.split_once('"')?;
        if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
            return None;
        }
        (value, tail)
    } else {
        input.split_at(input.find(char::is_whitespace).unwrap_or(input.len()))
    };
    *rest = tail;
    (!value.trim().is_empty()
        && !value.contains(['"', '{', '}'])
        && !value.chars().any(char::is_control)
        && (!value.starts_with('\\') || value.starts_with(r"\\")))
    .then_some(value)
}

fn literal(instruction: &str) -> Option<(&str, ExternalKind)> {
    let (command, mut rest) = instruction.trim_start().split_once(char::is_whitespace)?;
    let kind = if command.eq_ignore_ascii_case("INCLUDEPICTURE") {
        ExternalKind::Image
    } else if command.eq_ignore_ascii_case("INCLUDETEXT") {
        ExternalKind::Field
    } else if command.eq_ignore_ascii_case("LINK") {
        argument(&mut rest)?; // Class name precedes the source.
        ExternalKind::Field
    } else {
        return None;
    };
    let source = argument(&mut rest)?;
    if rest.contains(['{', '}']) || !rest.matches('"').count().is_multiple_of(2) {
        return None;
    }
    Some((source, kind))
}

fn active(node: Node<'_, '_>, w: &str) -> bool {
    xml::selected(node)
        && !node
            .ancestors()
            .any(|n| n.has_tag_name((w, "del")) || n.has_tag_name((w, "moveFrom")))
}

fn paragraph(mut node: Node<'_, '_>, w: &str) -> bool {
    if !node.has_tag_name((w, "p")) || !active(node, w) {
        return false;
    }
    while let Some(parent) = xml::parent(node) {
        if parent.tag_name().namespace() != Some(w) {
            return false;
        }
        match parent.tag_name().name() {
            "body" | "hdr" | "ftr" | "footnote" | "endnote" | "comment" | "txbxContent" => {
                return true;
            }
            "sdt" | "sdtContent" | "tbl" | "tr" | "tc" | "customXml" | "ins" | "moveTo" => {
                node = parent;
            }
            _ => return false,
        }
    }
    false
}

fn items<'a, 'i>(root: Node<'a, 'i>, w: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    let mut skip = 0;
    root.descendants().skip(1).filter(move |node| {
        if node.range().start < skip {
            return false;
        }
        if !node.is_element() {
            return node.is_text() && node.text().is_some_and(|s| !s.trim().is_empty());
        }
        if !xml::selected(*node) {
            skip = node.range().end;
            return false;
        }
        let tag = node.tag_name();
        if tag.namespace() == Some(MC)
            && matches!(tag.name(), "AlternateContent" | "Choice" | "Fallback")
        {
            return false;
        }
        if tag.namespace() == Some(w) {
            match tag.name() {
                "r" | "hyperlink" | "ins" | "moveTo" | "sdt" | "sdtContent" | "smartTag"
                | "customXml" | "dir" | "bdo" => return false,
                "pPr" | "rPr" | "sdtPr" | "sdtEndPr" | "del" | "moveFrom" => {
                    skip = node.range().end;
                    return false;
                }
                _ => {}
            }
        }
        skip = node.range().end;
        true
    })
}

struct Field<'a, 'i> {
    anchor: Anchor,
    start: Node<'a, 'i>,
    end: Option<Node<'a, 'i>>,
    separated: bool,
    result: Vec<Node<'a, 'i>>,
}

impl<'a, 'i> Field<'a, 'i> {
    fn new(class: Conformance, occurrence: usize, node: Node<'a, 'i>) -> Self {
        let w = class.word();
        let simple = node.has_tag_name((w, "fldSimple"));
        let instruction = if simple {
            node.attribute((w, "instr")).unwrap_or_default().to_owned()
        } else {
            String::new()
        };
        Self {
            anchor: Anchor {
                class,
                occurrence,
                simple,
                instruction,
            },
            start: node,
            end: None,
            separated: simple,
            result: Vec::new(),
        }
    }

    fn push(&mut self, node: Node<'a, 'i>) -> bool {
        let w = self.anchor.class.word();
        if node.has_tag_name((w, "instrText")) && !self.separated {
            if !xml::parent(node).is_some_and(|p| p.has_tag_name((w, "r"))) {
                return false;
            }
            for child in node.children() {
                if child.is_element() {
                    return false;
                }
                if child.is_text() {
                    self.anchor
                        .instruction
                        .push_str(child.text().unwrap_or_default());
                }
            }
            true
        } else if !self.separated
            || (node.tag_name().namespace() == Some(w)
                && matches!(
                    node.tag_name().name(),
                    "instrText" | "delInstrText" | "fldSimple" | "fldChar"
                ))
        {
            false
        } else {
            self.result.push(node);
            true
        }
    }
}

fn scan<'a, 'i>(
    root: Node<'a, 'i>,
    class: Conformance,
    mut visit: impl FnMut(Field<'a, 'i>) -> Result<()>,
) -> Result<()> {
    let w = class.word();
    let mut occurrence = 0;
    let source = root.document().input_text();
    if !source.contains("fldSimple") && !source.contains("fldChar") {
        return Ok(());
    }
    for p in root.descendants().filter(|p| paragraph(*p, w)) {
        let mut pending: Option<Field<'a, 'i>> = None;
        let mut depth = 0usize;
        for node in items(p, w) {
            if node.has_tag_name((w, "fldSimple")) {
                if depth != 0 || xml::parent(node).is_some_and(|r| r.has_tag_name((w, "r"))) {
                    pending = None;
                    continue;
                }
                let mut field = Field::new(class, occurrence, node);
                occurrence += 1;
                if literal(&field.anchor.instruction).is_some()
                    && items(node, w).all(|item| field.push(item))
                {
                    visit(field)?;
                }
            } else if node.has_tag_name((w, "fldChar")) {
                if !xml::parent(node).is_some_and(|r| r.has_tag_name((w, "r"))) {
                    pending = None;
                    continue;
                }
                match node.attribute((w, "fldCharType")) {
                    Some("begin") => {
                        depth += 1;
                        pending = (depth == 1).then(|| Field::new(class, occurrence, node));
                        occurrence += 1;
                    }
                    Some("separate") => {
                        pending = pending
                            .filter(|f| !f.separated && literal(&f.anchor.instruction).is_some());
                        if let Some(field) = &mut pending {
                            field.separated = true;
                        }
                    }
                    Some("end") => {
                        depth = depth.saturating_sub(1);
                        if let Some(mut field) = pending.take() {
                            field.end = Some(node);
                            visit(field)?;
                        }
                    }
                    _ => pending = None,
                }
            } else if let Some(field) = &mut pending
                && !field.push(node)
            {
                pending = None;
            }
        }
    }
    Ok(())
}

fn text_item(node: Node<'_, '_>, w: &str) -> bool {
    node.tag_name().namespace() == Some(w)
        && matches!(
            node.tag_name().name(),
            "t" | "tab" | "br" | "cr" | "noBreakHyphen" | "softHyphen"
        )
        && xml::parent(node).is_some_and(|r| r.has_tag_name((w, "r")))
}

fn text_cache(result: &[Node<'_, '_>], w: &str) -> Option<Arc<[u8]>> {
    let mut text = String::new();
    let mut present = false;
    for &node in result {
        if !text_item(node, w) {
            continue;
        }
        present = true;
        match node.tag_name().name() {
            "tab" => text.push('\t'),
            "br" | "cr" => text.push('\n'),
            "noBreakHyphen" => text.push('\u{2011}'),
            "softHyphen" => text.push('\u{ad}'),
            _ => {
                let mut value = String::new();
                for child in node.children() {
                    if child.is_element() {
                        return None;
                    }
                    if child.is_text() {
                        value.push_str(child.text()?);
                    }
                }
                let preserve =
                    node.ancestors().find_map(|n| n.attribute(SPACE)) == Some("preserve");
                text.push_str(if preserve {
                    &value
                } else {
                    value.trim_matches([' ', '\t', '\r', '\n'])
                });
            }
        }
    }
    present.then(|| Arc::from(text.as_bytes()))
}

enum Picture<'a, 'i> {
    DrawingLink,
    Embedded(Node<'a, 'i>, String),
    Missing,
}

fn picture<'a, 'i>(book: &Opc<'_>, part: &str, result: &[Node<'a, 'i>]) -> Picture<'a, 'i> {
    let rel = book.class.rel();
    let mut embedded = None;
    let mut ambiguous = false;
    for node in result.iter().flat_map(|n| n.descendants()) {
        let (link, embed) = if node.has_tag_name((book.class.drawing(), "blip")) {
            ("link", "embed")
        } else if node.has_tag_name((VML, "imagedata")) {
            ("href", "id")
        } else {
            continue;
        };
        if !active(node, book.class.word()) {
            continue;
        }
        let id = node.attribute((rel, embed)).unwrap_or_default();
        let reference = node.attribute((rel, link)).unwrap_or(id);
        if book
            .links
            .get(part)
            .and_then(|links| links.get(reference))
            .is_some_and(|r| r.external && r.matches(book.class, "image"))
        {
            return Picture::DrawingLink;
        }
        ambiguous |= embedded.replace((node, id)).is_some();
    }
    if let Some((node, id)) = embedded
        && !ambiguous
        && let Ok(path) = book.related(part, id, "image")
    {
        Picture::Embedded(node, path)
    } else {
        Picture::Missing
    }
}

pub(super) fn read(parts: &Parts, book: &Opc<'_>, out: &mut Vec<Candidate>) -> Result<()> {
    let w = book.class.word();
    let main = xml::parse(parts.text(book.main)?)?;
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let mut images = BTreeMap::<String, Arc<[u8]>>::new();
    let mut collect = |part: &str, root: Node<'_, '_>, ids: Option<&BTreeSet<&str>>| {
        scan(root, book.class, |field| {
            let Some((source, kind)) = literal(&field.anchor.instruction) else {
                return Ok(());
            };
            if let Some(ids) = ids
                && !field
                    .start
                    .ancestors()
                    .find(|n| xml::parent(*n) == Some(root))
                    .and_then(|n| n.attribute((w, "id")))
                    .is_some_and(|id| ids.contains(id))
            {
                return Ok(());
            }
            let cache = if kind == ExternalKind::Image {
                match picture(book, part, &field.result) {
                    Picture::DrawingLink => return Ok(()),
                    Picture::Embedded(_, path) => {
                        let data = parts.bytes(&path)?;
                        Some(
                            images
                                .entry(path)
                                .or_insert_with(|| Arc::from(data))
                                .clone(),
                        )
                    }
                    Picture::Missing => None,
                }
            } else {
                let cache = text_cache(&field.result, w);
                if cache.is_none() && field.result.iter().any(|n| n.has_tag_name((w, "object"))) {
                    return Ok(());
                }
                cache
            };
            Candidate::reserve(
                out,
                &mut remaining,
                &[source.len(), part.len(), field.anchor.instruction.len()],
            )?;
            out.push(Candidate {
                source: source.to_owned(),
                part: part.to_owned(),
                kind,
                cache,
                target: Target::Word(field.anchor),
            });
            Ok(())
        })
    };
    collect(book.main, main.root_element(), None)?;
    let mut seen = BTreeSet::new();
    for node in main.descendants().filter(|n| {
        n.tag_name().namespace() == Some(w)
            && matches!(n.tag_name().name(), "headerReference" | "footerReference")
            && active(*n, w)
    }) {
        let (kind, tag) = if node.has_tag_name((w, "headerReference")) {
            ("header", "hdr")
        } else {
            ("footer", "ftr")
        };
        if let Some(id) = node.attribute((book.class.rel(), "id"))
            && let Ok(path) = book.related(book.main, id, kind)
            && seen.insert(path.clone())
        {
            let story = xml::parse(parts.text(&path)?)?;
            if story.root_element().has_tag_name((w, tag)) {
                collect(&path, story.root_element(), None)?;
            }
        }
    }
    for (reference, kind) in [
        ("footnoteReference", "footnotes"),
        ("endnoteReference", "endnotes"),
        ("commentReference", "comments"),
    ] {
        let ids = main
            .descendants()
            .filter(|n| n.has_tag_name((w, reference)) && active(*n, w))
            .filter_map(|n| n.attribute((w, "id")))
            .collect::<BTreeSet<_>>();
        if !ids.is_empty()
            && let Ok(Some(path)) = book.single_related(book.main, kind)
            && seen.insert(path.clone())
        {
            let story = xml::parse(parts.text(&path)?)?;
            if story.root_element().has_tag_name((w, kind)) {
                collect(&path, story.root_element(), Some(&ids))?;
            }
        }
    }
    Ok(())
}

fn check_field(field: &Field<'_, '_>) -> Result<()> {
    let w = field.anchor.class.word();
    if field.start.ancestors().any(|n| diagnostics::locked(n, w)) {
        return Err(Error::ReadOnly);
    }
    let p = field
        .start
        .ancestors()
        .find(|n| n.has_tag_name((w, "p")))
        .ok_or(Error::Unrepresentable)?;
    let first = field.start.range().start;
    let last = field.end.unwrap_or(field.start).range().end;
    let overlapping = p
        .descendants()
        .filter(|n| n.range().start < last && first < n.range().end);
    for node in p.ancestors().chain(overlapping) {
        if node
            .attribute((w, "fldLock"))
            .is_some_and(|v| !matches!(v, "false" | "off" | "0"))
        {
            return Err(Error::ReadOnly);
        }
        if node.has_tag_name((MC, "AlternateContent"))
            || node.tag_name().namespace() == Some(w)
                && matches!(
                    node.tag_name().name(),
                    "ins" | "moveTo" | "del" | "moveFrom" | "sdt" | "customXml" | "smartTag"
                )
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn replace_picture(
    parts: &mut Parts,
    book: &Opc<'_>,
    part: &str,
    field: &Field<'_, '_>,
    value: &[u8],
) -> Result<()> {
    let w = book.class.word();
    let [container] = field.result.as_slice() else {
        return Err(Error::Unrepresentable);
    };
    let Picture::Embedded(node, _) = picture(book, part, &field.result) else {
        return Err(Error::Unrepresentable);
    };
    let drawingml =
        container.has_tag_name((w, "drawing")) && node.has_tag_name((book.class.drawing(), "blip"));
    let vml = container.has_tag_name((w, "pict")) && node.has_tag_name((VML, "imagedata"));
    if !(drawingml || vml)
        || !xml::parent(*container).is_some_and(|r| r.has_tag_name((w, "r")))
        || node
            .attributes()
            .any(|a| matches!(a.name(), "link" | "href" | "src"))
        || container.descendants().any(|n| {
            let nested = n.tag_name().namespace() == Some(w)
                && matches!(
                    n.tag_name().name(),
                    "fldSimple" | "fldChar" | "instrText" | "object" | "control" | "txbxContent"
                );
            nested
                || n != node
                    && n.attributes().any(|a| {
                        a.namespace() == Some(book.class.rel())
                            && (matches!(a.name(), "embed" | "link" | "href")
                                || book
                                    .links
                                    .get(part)
                                    .and_then(|links| links.get(a.value()))
                                    .is_some_and(|link| link.matches(book.class, "image")))
                    })
        })
    {
        return Err(Error::Unrepresentable);
    }
    drawing::replace_preview(parts, book, part, node, value)
}

fn replace_text(field: &Field<'_, '_>, value: &str, edits: &mut xml::Edits) -> Result<()> {
    let w = field.anchor.class.word();
    if !field.result.iter().all(|&n| text_item(n, w)) {
        return Err(Error::Unrepresentable);
    }
    if let Some((&first, rest)) = field.result.split_first() {
        set_text(first, w, value, edits)?;
        for &node in rest {
            set_text(node, w, "", edits)?;
        }
        if !value.is_empty() || field.result.iter().any(|n| n.has_tag_name((w, "t"))) {
            return Ok(());
        }
    }
    let container = match field.end {
        Some(end) => end.parent_element().ok_or(Error::Unrepresentable)?,
        None => field.start,
    };
    let name = prefix(container, w)?;
    let text = if value.is_empty() {
        format!("<{name}t/>")
    } else {
        content(&name, value)?
    };
    if let Some(end) = field.end {
        let separator = if field.separated {
            String::new()
        } else {
            format!(r#"<w:fldChar xmlns:w="{w}" w:fldCharType="separate"/>"#)
        };
        let at = end.range().start;
        edits.replace(at..at, format!("{separator}{text}"));
        Ok(())
    } else {
        edits.append(container, format!("<{name}r>{text}</{name}r>"))
    }
}

pub(super) fn write(parts: &mut Parts, part: &str, anchor: &Anchor, value: &[u8]) -> Result<()> {
    let before = parts.clone();
    let book = Opc::open(&before)?;
    if diagnostics::protected(&book)? {
        return Err(Error::ReadOnly);
    }
    let original = before.text(part)?;
    let doc = xml::parse(original)?;
    let mut found = None;
    scan(doc.root_element(), book.class, |field| {
        if &field.anchor == anchor && found.replace(field).is_some() {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    })?;
    let field = found.ok_or(Error::Unrepresentable)?;
    check_field(&field)?;
    match literal(&field.anchor.instruction) {
        Some((_, ExternalKind::Image)) => replace_picture(parts, &book, part, &field, value),
        Some((_, ExternalKind::Field)) => {
            let value = std::str::from_utf8(value).map_err(|_| Error::Unrepresentable)?;
            let mut edits = xml::Edits::default();
            replace_text(&field, value, &mut edits)?;
            parts.set(part, edits.apply(original)?)
        }
        _ => Err(Error::Unrepresentable),
    }
}

#[cfg(test)]
mod tests;
