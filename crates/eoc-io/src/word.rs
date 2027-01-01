pub(crate) mod diagnostics;
mod equations;
mod fonts;
use properties::styles;
mod controls;
mod flow;
pub(crate) mod theme;
pub(crate) fn repeatable_numbering(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "numPr")) && flow::repeatable(node, w)
}
pub(crate) mod order;
mod picture;
mod properties;
mod references;
pub(crate) use references::Lists;
mod review;
mod runs;
mod sections;
mod table;
mod unread;

use std::ops::Range;

use eoc_model::{Equation, Model, Object, ObjectId};
use roxmltree::Node;

use crate::opc::{Builder, Opc};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

pub(crate) fn blank(b: &mut Builder) -> Result<()> {
    let ns = b.class.word();
    let kind = b.class.as_str();
    b.main(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="{ns}" w:conformance="{kind}"><w:body><w:p/></w:body></w:document>"#
        ),
    )?;
    Ok(())
}

pub(crate) fn read(
    book: &Opc<'_>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let body = body(book.tree().root_element(), book.class)?;
    let w = book.class.word();
    let index = diagnostics::Index::new(book, body, model)?;
    let mut unread = unread::Recorder::body(book.main, body, w);
    let fields = runs::fields(body, w);
    let mut images = if range == (0..usize::MAX) {
        picture::Images::of(book, body)?
    } else {
        picture::Images::default()
    };
    let sheet = book.styles()?;
    sections::read_settings(book, model, remaining)?;
    let theme_faces = theme::read(book, model)?;
    let default = styles::read(
        sheet.as_ref().map(|d| d.root_element()),
        w,
        model,
        remaining,
    )?;
    let table_styles = table::Styles::new(sheet.as_ref().map(|d| d.root_element()), book.class)?
        .with_theme(model.theme());
    let fonts = fonts::Styles::new(sheet.as_ref().map(|doc| doc.root_element()), w, theme_faces);
    model.set_default_fonts(fonts.default_fonts(w)?);
    let mut total: usize = 0;
    let mut paragraph_index = 0;
    let mut refs = references::Reader::default();
    refs.separators(book, model, remaining)?;
    let mut review = review::Reader::default();
    let mut paragraphs = Vec::new();
    for p in blocks(body, w) {
        let held = range.contains(&total.saturating_sub(1));
        unread.gap(model, p.range().start, w, held)?;
        if p.has_tag_name((w, "tbl")) {
            if range.contains(&total) {
                book.load_images(book.main, p)?;
                let mut budget = *remaining;
                let grid = if unread::hides(p) {
                    Err(Error::Unsupported)
                } else {
                    table_styles.read(p, &mut budget)
                };
                match grid {
                    Ok(grid) => {
                        *remaining = budget;
                        let id = model.insert(Object::Table(grid))?;
                        index.object(model, p, w, id)?;
                        let i = fields.partition_point(|r| r.end <= p.range().start);
                        if fields.get(i).is_some_and(|r| r.start < p.range().end) {
                            model.report(
                                eoc_model::DiagnosticKind::UnsupportedObject,
                                eoc_model::Location::Object(id),
                            )?;
                        }
                    }
                    Err(Error::Unsupported) => {
                        index.block(model, p, w)?;
                        unread.table(model, p, w)?;
                    }
                    Err(error) => return Err(error),
                }
            }
            total += 1;
            continue;
        }
        if !p.has_tag_name((w, "p")) {
            if held {
                index.block(model, p, w)?;
                unread.block(model, p, w)?;
            }
            continue;
        }
        if range.contains(&total) {
            book.load_images(book.main, p)?;
            let objects = inline(p, book.class, &fields, remaining)?;
            let mut owner = None;
            if !standalone(p, &objects) {
                let Paragraph { text, segments } = collect(p, w)?;
                *remaining = remaining
                    .checked_sub(text.len() + size_of::<Object>())
                    .ok_or(Error::Limit)?;
                let id = model.insert(Object::Paragraph(text))?;
                paragraphs.push((paragraph_index, id));
                let format = properties::paragraph(p, w);
                if format != Default::default() {
                    model.set_paragraph_format(id, format)?;
                }
                runs::record(model, id, &segments, remaining)?;
                properties::record(model, id, p, &segments, w, default, remaining)?;
                flow::read_breaks(&segments, w, model, id, remaining)?;
                owner = Some((id, segments));
            }
            for item in &objects {
                match item {
                    Inline::Picture(frame) => {
                        let id = model.insert(frame.read(book, &mut images, remaining)?)?;
                        let layout = frame.layout(book.class)?;
                        *remaining = remaining
                            .checked_sub(
                                size_of::<eoc_model::PictureLayout>()
                                    + layout.contour.len() * size_of::<(i32, i32)>(),
                            )
                            .ok_or(Error::Limit)?;
                        model.set_picture_layout(id, layout)?;
                        if let Some(layer) = frame.layer(book.class)? {
                            model.set_picture_layer(id, layer)?;
                        }
                        if let Some(style) = frame.style() {
                            *remaining = remaining
                                .checked_sub(size_of::<eoc_model::DrawingStyle>())
                                .ok_or(Error::Limit)?;
                            model.set_drawing_style(id, style)?;
                        }
                        if let Some((paragraph, segments)) = &owner {
                            let byte = picture::byte_at(segments, frame.node);
                            model.set_picture_anchor(id, *paragraph, byte)?;
                        }
                        index.picture(book, model, frame.node, id)?;
                    }
                    Inline::Equation(node, value) => {
                        let id = model.insert(Object::Equation(value.clone()))?;
                        index.object(model, *node, w, id)?;
                    }
                }
            }
            if let Some((id, segments)) = owner {
                // Content locks reject later reference changes, including those of the source itself.
                refs.read(book, p, &segments, id, model, remaining)?;
                controls::read(p, &segments, w, id, model)?;
                review.read(book, p, &segments, id, model, remaining)?;
                for ctl in &model.paragraph_properties(id)?.controls {
                    *remaining = remaining
                        .checked_sub(
                            size_of::<eoc_model::ContentControl>()
                                + ctl.tag.len()
                                + ctl.alias.as_ref().map_or(0, String::len),
                        )
                        .ok_or(Error::Limit)?;
                }
                index.paragraph(book, model, p, id, &objects)?;
                unread.paragraph(model, p, w, id, &objects)?;
                fonts.record(model, id, p, &segments, w)?;
            }
        }
        total += 1;
        paragraph_index += 1;
    }
    unread.gap(
        model,
        usize::MAX,
        w,
        range.contains(&total.saturating_sub(1)),
    )?;
    flow::read(
        book,
        body,
        w,
        &paragraphs,
        model,
        sheet.as_ref().map(|doc| doc.root_element()),
    )?;
    sections::read(book, body, w, &paragraphs, model)?;
    Ok(total)
}

enum Inline<'a, 'i> {
    Picture(picture::Frame<'a, 'i>),
    Equation(Node<'a, 'i>, Equation),
}

impl<'a, 'i> Inline<'a, 'i> {
    fn node(&self) -> Node<'a, 'i> {
        match self {
            Self::Picture(frame) => frame.node,
            Self::Equation(node, _) => *node,
        }
    }
}

fn inline<'a, 'i>(
    p: Node<'a, 'i>,
    class: Conformance,
    fields: &[Range<usize>],
    remaining: &mut usize,
) -> Result<Vec<Inline<'a, 'i>>> {
    let mut items: Vec<_> = picture::frames(p, class, fields)?
        .into_iter()
        .map(Inline::Picture)
        .collect();
    equations::collect(p, class, fields, remaining, &mut items)?;
    items.sort_unstable_by_key(|item| item.node().range().start);
    Ok(items)
}

fn standalone(p: Node<'_, '_>, items: &[Inline<'_, '_>]) -> bool {
    match items {
        [Inline::Picture(frame)] => picture::standalone(p, std::slice::from_ref(frame)),
        [Inline::Equation(node, _)] => {
            p.attributes().len() == 0 && p.children().all(|n| n == *node || whitespace(n))
        }
        _ => false,
    }
}

fn wrapper(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace()
        == Some("http://schemas.openxmlformats.org/markup-compatibility/2006")
        && matches!(
            node.tag_name().name(),
            "AlternateContent" | "Choice" | "Fallback"
        )
}

pub(crate) fn blocks<'a, 'i>(
    body: Node<'a, 'i>,
    w: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    body.descendants().skip(1).filter(move |node| {
        if !node.is_element() || wrapper(*node) || !xml::selected(*node) {
            return false;
        }
        let mut parent = xml::parent(*node);
        while let Some(content) = parent.filter(|p| p.has_tag_name((w, "sdtContent"))) {
            let Some(control) = xml::parent(content).filter(|p| p.has_tag_name((w, "sdt"))) else {
                return false;
            };
            parent = xml::parent(control);
        }
        parent == Some(body)
    })
}

pub(crate) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let original = book.xml(book.main)?;
    let updated = encode(book, before, after, out)?;
    if updated != original {
        out.set(book.main, updated)?;
    }
    Ok(())
}

pub(crate) fn paragraph_ids(
    book: &Opc<'_>,
    out: &Parts,
    after: &Model,
) -> Result<Vec<(usize, ObjectId)>> {
    let doc = xml::parse(out.text(book.main)?)?;
    let body = body(doc.root_element(), book.class)?;
    let fields = runs::fields(body, book.class.word());
    let layout = picture::Layout::new(body, book.class, after, after, &fields)?;
    let mut ids = Vec::new();
    let mut index = 0;
    for id in layout.target {
        match after.object(id)? {
            Object::Table(_) => continue,
            Object::Paragraph(_) => ids.push((index, id)),
            _ => {}
        }
        index += 1;
    }
    Ok(ids)
}

pub(crate) fn write_structure(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let initial = out.clone();
    references::write(book, before, after, out)?;
    review::write(book, before, after, out)?;
    theme::write(book, before, after, out)?;
    styles::write(book, before, after, out)?;
    controls::write(book, before, after, out)?;
    flow::write(book, before, after, out)?;
    sections::write(book, before, after, out)?;
    out.check_size()?;
    crate::opc::check_word_structure(&initial, out)
}

pub(crate) fn body<'a, 'input>(
    root: Node<'a, 'input>,
    class: Conformance,
) -> Result<Node<'a, 'input>> {
    let w = class.word();
    if !root.has_tag_name((w, "document"))
        || root
            .attribute((w, "conformance"))
            .is_some_and(|c| c != class.as_str())
    {
        return Err(Error::InvalidPackage);
    }
    let mut bodies = xml::children(root).filter(|node| node.has_tag_name((w, "body")));
    let body = bodies.next().ok_or(Error::InvalidPackage)?;
    if bodies.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(body)
}

struct Segment<'a, 'input> {
    node: Node<'a, 'input>,
    bytes: Range<usize>,
}

#[derive(Default)]
struct Paragraph<'a, 'input> {
    text: String,
    segments: Vec<Segment<'a, 'input>>,
}

fn preserves_space(node: Node<'_, '_>) -> Result<bool> {
    match node.ancestors().find_map(|n| n.attribute(SPACE)) {
        Some("preserve") => Ok(true),
        Some("default") | None => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Markup between a paragraph and its runs that shows them.
fn visible(n: Node<'_, '_>, w: &str) -> bool {
    wrapper(n)
        || n.tag_name().namespace() == Some(w)
            && matches!(
                n.tag_name().name(),
                "hyperlink"
                    | "ins"
                    | "moveTo"
                    | "sdt"
                    | "sdtContent"
                    | "fldSimple"
                    | "smartTag"
                    | "customXml"
                    | "dir"
                    | "bdo"
            )
}

fn collect<'a, 'input>(p: Node<'a, 'input>, w: &str) -> Result<Paragraph<'a, 'input>> {
    let mut paragraph = Paragraph::default();
    let mut instructions = Vec::new();
    for run in p
        .descendants()
        .filter(|n| n.has_tag_name((w, "r")) && xml::selected(*n))
    {
        if !run
            .ancestors()
            .skip(1)
            .take_while(|n| *n != p)
            .all(|n| visible(n, w))
        {
            continue;
        }
        for node in xml::children(run).filter(|n| n.tag_name().namespace() == Some(w)) {
            if node.tag_name().name() == "fldChar" {
                match node.attribute((w, "fldCharType")) {
                    Some("begin") => {
                        if instructions.len() == 64 {
                            return Err(Error::Limit);
                        }
                        instructions.push(true);
                    }
                    Some("separate") => {
                        if let Some(state) = instructions.last_mut() {
                            *state = false;
                        }
                    }
                    Some("end") => {
                        instructions.pop();
                    }
                    _ => {}
                }
                continue;
            }
            if instructions.contains(&true)
                && (instructions.last() == Some(&false)
                    || run
                        .ancestors()
                        .take_while(|n| *n != p)
                        .any(|n| n.has_tag_name((w, "fldSimple"))))
            {
                continue;
            }
            let start = paragraph.text.len();
            match node.tag_name().name() {
                "t" => {
                    if references::citation(node, w)? {
                        continue;
                    }
                    let mut text = String::new();
                    for child in node.children() {
                        if child.is_element() {
                            return Err(Error::InvalidXml);
                        }
                        if child.is_text() {
                            text.push_str(child.text().ok_or(Error::InvalidXml)?);
                        }
                    }
                    paragraph.text.push_str(if preserves_space(node)? {
                        &text
                    } else {
                        text.trim_matches(xml_space)
                    });
                }
                "tab" => paragraph.text.push('\t'),
                "br" | "cr" => paragraph.text.push('\n'),
                "noBreakHyphen" => paragraph.text.push('\u{2011}'),
                "softHyphen" => paragraph.text.push('\u{ad}'),
                _ => continue,
            }
            paragraph.segments.push(Segment {
                node,
                bytes: start..paragraph.text.len(),
            });
        }
    }
    Ok(paragraph)
}

pub(crate) fn prefix(parent: Node<'_, '_>, w: &str) -> Result<String> {
    if parent.lookup_namespace_uri(None) == Some(w) {
        Ok(String::new())
    } else {
        let name = parent.lookup_prefix(w).ok_or(Error::InvalidPackage)?;
        Ok(format!("{name}:"))
    }
}

pub(crate) fn content(prefix: &str, text: &str) -> Result<String> {
    let mut output = String::new();
    for part in text.split_inclusive(['\n', '\t']) {
        let (plain, control) = if let Some(s) = part.strip_suffix('\n') {
            (s, Some("br"))
        } else if let Some(s) = part.strip_suffix('\t') {
            (s, Some("tab"))
        } else {
            (part, None)
        };
        if !plain.is_empty() {
            let value = xml::escape(plain)?;
            output.push_str(&format!(
                r#"<{prefix}t xml:space="preserve">{value}</{prefix}t>"#
            ));
        }
        if let Some(tag) = control {
            output.push_str(&format!("<{prefix}{tag}/>"));
        }
        if output.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(output)
}

fn model_text(model: &Model, id: ObjectId) -> Result<&str> {
    match model.object(id)? {
        Object::Paragraph(text) => Ok(text),
        _ => Err(Error::Unrepresentable),
    }
}

pub(crate) fn new_paragraph(prefix: &str, text: &str) -> Result<String> {
    if text.is_empty() {
        return Ok(format!("<{prefix}p/>"));
    }
    let inner = content(prefix, text)?;
    Ok(format!(
        "<{prefix}p><{prefix}r>{inner}</{prefix}r></{prefix}p>"
    ))
}

fn whitespace(node: Node<'_, '_>) -> bool {
    node.is_text() && node.text().is_some_and(|s| s.chars().all(xml_space))
}

fn last_rendered_page_break(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "lastRenderedPageBreak"))
        && !node.has_children()
        && node.attributes().len() == 0
}

fn simple_content(node: Node<'_, '_>, w: &str) -> bool {
    if last_rendered_page_break(node, w) {
        return true;
    }
    if node.has_tag_name((w, "t")) {
        return node.children().all(|n| n.is_text())
            && node
                .attributes()
                .all(|a| (a.namespace(), a.name()) == (Some(SPACE.0), SPACE.1));
    }
    whitespace(node)
        || (node.tag_name().namespace() == Some(w)
            && matches!(
                node.tag_name().name(),
                "tab" | "br" | "cr" | "softHyphen" | "noBreakHyphen"
            )
            && !node.has_children()
            && node.attributes().all(|a| {
                node.has_tag_name((w, "br"))
                    && a.namespace() == Some(w)
                    && a.name() == "type"
                    && matches!(a.value(), "page" | "column" | "textWrapping")
            }))
}

fn simple_run(node: Node<'_, '_>, w: &str) -> bool {
    whitespace(node)
        || (node.has_tag_name((w, "r"))
            && node.attributes().len() == 0
            && node.children().all(|n| simple_content(n, w)))
}

fn fill_empty(p: Node<'_, '_>, w: &str, value: &str, edits: &mut Edits) -> Result<()> {
    if p.has_tag_name((w, "p"))
        && p.children().all(|child| {
            whitespace(child)
                || child.has_tag_name((w, "pPr"))
                || child.has_tag_name((w, "r"))
                    && child.children().all(|n| {
                        whitespace(n)
                            || n.has_tag_name((w, "rPr"))
                            || n.has_tag_name((w, "drawing"))
                    })
        })
        && let Some(first) = p
            .children()
            .filter(|n| n.has_tag_name((w, "r")))
            .flat_map(|n| n.children())
            .find(|n| n.has_tag_name((w, "drawing")))
    {
        let run = first.parent_element().ok_or(Error::InvalidXml)?;
        let at = first.range().start;
        edits.replace(at..at, content(&prefix(run, w)?, value)?);
        return Ok(());
    }
    let mut run = None;
    for node in xml::children(p).filter(|n| n.is_element() && !n.has_tag_name((w, "pPr"))) {
        if run.is_some()
            || !node.has_tag_name((w, "r"))
            || xml::children(node).any(|n| {
                n.is_element() && !n.has_tag_name((w, "rPr")) && !last_rendered_page_break(n, w)
            })
        {
            return Err(Error::Unrepresentable);
        }
        run = Some(node);
    }
    if let Some(r) = run {
        if r.children().any(wrapper) {
            return Err(Error::Unrepresentable);
        }
        edits.append(r, content(&prefix(r, w)?, value)?)
    } else {
        if p.children().any(wrapper) {
            return Err(Error::Unrepresentable);
        }
        let name = prefix(p, w)?;
        let inner = content(&name, value)?;
        edits.append(p, format!("<{name}r>{inner}</{name}r>"))
    }
}

pub(crate) fn set_text(node: Node<'_, '_>, w: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let run = node.parent_element().ok_or(Error::InvalidXml)?;
    if !node.has_tag_name((w, "t")) {
        if !simple_content(node, w) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), content(&prefix(run, w)?, value)?);
        return Ok(());
    }
    if node.children().any(|n| !n.is_text()) {
        return Err(Error::Unrepresentable);
    }
    let (first, rest) = value.split_at(value.find(['\n', '\t']).unwrap_or(value.len()));
    if (first.starts_with(xml_space) || first.ends_with(xml_space)) && !preserves_space(node)? {
        if let Some(space) = node.attribute_node(SPACE) {
            edits.replace(space.range(), r#"xml:space="preserve""#.to_owned());
        } else {
            let raw = &node.document().input_text()[node.range()];
            let end = raw
                .find(|c| xml_space(c) || c == '/' || c == '>')
                .ok_or(Error::InvalidXml)?;
            let at = node.range().start + end;
            edits.replace(at..at, r#" xml:space="preserve""#.to_owned());
        }
    }
    edits.set_inner(node, xml::escape(first)?)?;
    if !rest.is_empty() {
        let end = node.range().end;
        edits.replace(end..end, content(&prefix(run, w)?, rest)?);
    }
    Ok(())
}

fn update(
    p: Node<'_, '_>,
    w: &str,
    old: &str,
    new: &str,
    ranges: Option<&[runs::Span]>,
    edits: &mut Edits,
) -> Result<()> {
    let Paragraph { text, segments } = collect(p, w)?;
    if text != old {
        return Err(Error::InvalidPackage);
    }
    if p.descendants()
        .any(|n| n.has_tag_name((w, "fldChar")) && xml::selected(n))
    {
        return Err(Error::Unrepresentable);
    }
    if old.is_empty()
        && let Some(node) = xml::children(p).find(|c| c.has_tag_name((w, "sdt")))
    {
        let content = xml::children(node)
            .find(|n| n.has_tag_name((w, "sdtContent")))
            .ok_or(Error::Unrepresentable)?;
        if !controls::editable(content, p, w)? {
            return Err(Error::Unrepresentable);
        }
        if let Some(text) = content.descendants().find(|n| n.has_tag_name((w, "t"))) {
            return set_text(text, w, new, edits);
        }
        return fill_empty(content, w, new, edits);
    }
    if segments.is_empty() {
        return fill_empty(p, w, new, edits);
    }
    if let Some(ranges) = ranges {
        return runs::write(p, w, &segments, old, new, ranges, edits);
    }
    let (range, inserted) = eoc_model::text_change(old, new);
    let (first, last) = if range.is_empty() {
        if !p
            .children()
            .all(|n| n.has_tag_name((w, "pPr")) || simple_run(n, w))
            && segments.windows(2).any(|pair| {
                pair[0].bytes.end == range.start
                    && pair[1].bytes.start == range.start
                    && !p.document().input_text()
                        [pair[0].node.range().end..pair[1].node.range().start]
                        .trim()
                        .is_empty()
            })
        {
            return Err(Error::Unrepresentable);
        }
        let index = segments
            .iter()
            .position(|s| {
                s.node.has_tag_name((w, "t"))
                    && s.bytes.start <= range.start
                    && range.start <= s.bytes.end
            })
            .or_else(|| segments.iter().position(|s| s.bytes.end >= range.start))
            .ok_or(Error::InvalidXml)?;
        (index, index)
    } else {
        let first = segments.partition_point(|s| s.bytes.end <= range.start);
        let end = segments.partition_point(|s| s.bytes.start < range.end);
        (first, end - 1)
    };
    let start = &segments[first];
    let end = &segments[last];
    let run = xml::parent(start.node).ok_or(Error::InvalidXml)?;
    let parent = xml::parent(run).ok_or(Error::InvalidXml)?;
    if parent != p
        && !controls::editable(parent, p, w)?
        && !(parent.has_tag_name((w, "hyperlink")) && xml::parent(parent) == Some(p))
    {
        return Err(Error::Unrepresentable);
    }
    if first != last {
        let safe = if xml::parent(end.node) == Some(run) {
            run.children()
                .all(|n| n.has_tag_name((w, "rPr")) || simple_content(n, w))
        } else {
            p.children()
                .all(|n| n.has_tag_name((w, "pPr")) || simple_run(n, w))
        };
        if !safe {
            return Err(Error::Unrepresentable);
        }
    }
    let value = [
        &old[start.bytes.start..range.start],
        inserted,
        &old[range.end..end.bytes.end],
    ]
    .concat();
    set_text(start.node, w, &value, edits)?;
    for segment in &segments[first + 1..last + 1] {
        set_text(segment.node, w, "", edits)?;
    }
    Ok(())
}

fn repeatable(p: Node<'_, '_>, w: &str) -> bool {
    p.descendants().all(|n| {
        if n.is_text() {
            return whitespace(n) || n.parent_element().is_some_and(|a| a.has_tag_name((w, "t")));
        }
        if n.tag_name().namespace() != Some(w) {
            return false;
        }
        if let Some(parent) = n.parent_element() {
            if parent.has_tag_name((w, "pPr")) && flow::repeatable(n, w) {
                return true;
            }
            if matches!(parent.tag_name().name(), "tabs" | "numPr")
                && parent
                    .parent_element()
                    .is_some_and(|pr| pr.has_tag_name((w, "pPr")))
            {
                return matches!(
                    (parent.tag_name().name(), n.tag_name().name()),
                    ("tabs", "tab") | ("numPr", "ilvl" | "numId")
                );
            }
        }
        match n.tag_name().name() {
            "t" | "br" | "cr" | "tab" | "noBreakHyphen" | "softHyphen" => simple_content(n, w),
            "p" | "r" | "pPr" | "rPr" => n.attributes().len() == 0,
            "pStyle" | "rStyle" | "jc" | "outlineLvl" | "b" | "i" | "u" | "bCs" | "iCs"
            | "noProof" | "webHidden" | "color" | "sz" | "szCs" | "strike" | "highlight"
            | "vertAlign" | "vanish" => n
                .attributes()
                .all(|a| a.namespace() == Some(w) && a.name() == "val"),
            "lang" => {
                !n.has_children()
                    && n.attributes().all(|a| {
                        a.namespace() == Some(w) && matches!(a.name(), "val" | "eastAsia" | "bidi")
                    })
            }
            "rFonts" => n.attributes().all(|a| {
                a.namespace() == Some(w)
                    && matches!(
                        a.name(),
                        "ascii"
                            | "hAnsi"
                            | "eastAsia"
                            | "cs"
                            | "hint"
                            | "asciiTheme"
                            | "hAnsiTheme"
                            | "eastAsiaTheme"
                            | "cstheme"
                    )
            }),
            _ => false,
        }
    })
}

fn anchored(p: Node<'_, '_>, w: &str) -> bool {
    p.descendants().any(|n| {
        wrapper(n)
            || (n.tag_name().namespace() == Some(w)
                && matches!(
                    n.tag_name().name(),
                    "sectPr"
                        | "sdt"
                        | "fldSimple"
                        | "commentReference"
                        | "ins"
                        | "del"
                        | "moveFrom"
                        | "moveTo"
                ))
    })
}

fn encode(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<String> {
    let source = book.xml(book.main)?;
    let class = book.class;
    let doc = xml::parse(source)?;
    let body = body(doc.root_element(), class)?;
    let w = class.word();
    let mut edits = Edits::default();
    let structural = before.order() != after.order();
    let mut format_changed = std::collections::BTreeMap::new();
    let fields = runs::fields(body, w);
    let layout = picture::Layout::new(body, class, before, after, &fields)?;
    let mut pictures = picture::Writer::new(book, out, before, after, doc.root_element());
    let skipped = order::opaque_blocks(before, book.main);
    let lists = if structural {
        references::Lists::new(body, w)?
    } else {
        references::Lists::default()
    };
    let nodes = blocks(body, w)
        .filter(|n| {
            n.has_tag_name((w, "p"))
                || n.has_tag_name((w, "tbl")) && !skipped.contains(&n.range().start)
        })
        .enumerate()
        .map(|(index, node)| order::SourceParagraph {
            node,
            fixed: structural && anchored(node, w),
            repeatable: structural
                && (node.has_tag_name((w, "tbl"))
                    || layout.repeatable(index)
                    || repeatable(node, w)),
            entry: match lists.role(node) {
                Some(role @ (references::Role::Middle | references::Role::Last)) => {
                    Some(order::Entry {
                        removable: references::removable(node, w),
                        closing: (role == references::Role::Last).then(|| references::closing(w)),
                    })
                }
                _ => None,
            },
        });
    let terminal = xml::children(body).find(|n| n.has_tag_name((w, "sectPr")));
    order::write(
        body,
        terminal,
        nodes,
        layout.original(before),
        layout.updated(after),
        &mut edits,
        |origin, id| {
            if let Object::Table(grid) = after.object(id)? {
                if let Some((source, node)) = origin {
                    if !node.has_tag_name((w, "tbl")) {
                        return Err(Error::Unrepresentable);
                    }
                    if before.object(source)? == after.object(id)? {
                        return Ok(node.document().input_text()[node.range()].to_owned());
                    }
                    let Object::Table(original) = before.object(source)? else {
                        return Err(Error::Unrepresentable);
                    };
                    return table::update(node, original, grid, class);
                }
                return table::write(grid, class);
            }
            if let Object::Equation(value) = after.object(id)? {
                return equations::standalone(body, class, &layout, before, origin, value);
            }
            if matches!(after.object(id)?, Object::Drawing(_)) {
                return pictures.standalone(&layout, origin, id);
            }
            let value = model_text(after, id)?;
            if let Some((source, node)) = origin
                && review::defer(before, source, after, id, node, w)?
            {
                return Ok(node.document().input_text()[node.range()].to_owned());
            }
            let change = properties::difference(before, origin.map(|(id, _)| id), after, id)?;
            if change.any()
                && !references::implicit_formats(before, origin.map(|(id, _)| id), after, id)?
            {
                format_changed.insert(id, change);
            }
            let Some((source_id, node)) = origin else {
                return new_paragraph(&prefix(body, w)?, value);
            };
            let original = model_text(before, source_id)?;
            let ranges = after.text_edits(id);
            let mut local = Edits::default();
            pictures.paragraph(&layout, source_id, node, &mut local)?;
            if references::defer(before, source_id, node, w)? {
                return local.apply_node(node);
            }
            if original == value && ranges.is_none_or(|runs| runs.iter().all(|(a, b)| a == b)) {
                return local.apply_node(node);
            }
            let index = fields.partition_point(|r| r.end <= node.range().start);
            if fields
                .get(index)
                .is_some_and(|r| r.start < node.range().end)
            {
                return Err(Error::Unrepresentable);
            }
            update(node, w, original, value, ranges, &mut local)?;
            local.apply_node(node)
        },
    )?;
    let text = edits.apply(source)?;
    let text = if !format_changed.is_empty() {
        properties::write_changed(&text, class, after, &layout.target, &format_changed)?
    } else {
        text
    };
    pictures.write_anchors(&layout, text)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use eoc_model::{DiagnosticKind, Document, Location, ModelError, Transaction};

    use super::*;
    use Conformance::{Strict, Transitional};

    const OLD: &str = "初版往返校验文本";
    const NEW: &str = "修订后往返校验文本";

    fn load(source: &str, class: Conformance) -> Result<Model> {
        let mut model = Model::default();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
        parts.set("word/document.xml", source.to_owned())?;
        let mut budget = MAX_EXPANDED_BYTES;
        read(&Opc::open(&parts)?, 0..usize::MAX, &mut model, &mut budget)?;
        Ok(model)
    }

    fn rewrite(
        source: &str,
        class: Conformance,
        apply: impl FnOnce(&mut Transaction<'_>, &[ObjectId]) -> std::result::Result<(), ModelError>,
    ) -> Result<String> {
        let doc = Document::new(load(source, class)?)?;
        let before = doc.snapshot()?;
        let after = doc.edit(before.version(), |tx| apply(tx, before.model().order()))?;
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
        parts.set("word/document.xml", source.to_owned())?;
        encode(
            &Opc::open(&parts)?,
            before.model(),
            after.model(),
            &mut parts.clone(),
        )
    }

    fn check(source: &str, class: Conformance, values: &[&str]) -> Result<()> {
        let model = load(source, class)?;
        let actual = model
            .order()
            .iter()
            .map(|&id| model_text(&model, id))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(actual, values);
        Ok(())
    }

    #[test]
    fn paragraph_identity_keeps_extensions_and_clones_only_the_source_style() -> Result<()> {
        let marked = r#"<w:p x:k='A'><x:z x:k="B"/><w:r><w:t x:q="C">1</w:t></w:r></w:p>"#;
        let bold = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r></w:p>"#;
        let deleted = "<w:p><w:r><w:t>0</w:t></w:r></w:p>";
        for class in [Strict, Transitional] {
            let w = class.word();
            let original = format!("{marked}{bold}{deleted}");
            let source = format!(
                r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>{original}<w:sectPr/></w:body></w:document>"#
            );
            let output = rewrite(&source, class, |tx, ids| {
                tx.move_to(ids[1], 0)?;
                tx.replace(ids[0], Object::Paragraph("2".into()))?;
                let copy = tx.duplicate(ids[1])?;
                tx.replace(copy, Object::Paragraph("3".into()))?;
                tx.remove(ids[2])?;
                Ok(())
            })?;
            let expected = [bold, &marked.replace('1', "2"), &bold.replace('1', "3")].concat();
            assert_eq!(output, source.replace(&original, &expected));
            check(&output, class, &["1", "2", "3"])?;
        }
        Ok(())
    }

    #[test]
    fn losing_an_unknown_attribute_or_crossing_a_bookmark_refuses_output() -> Result<()> {
        let w = Strict.word();
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>
            <w:p x:k="A"><w:r><w:t>0</w:t></w:r></w:p>
            <w:p><w:bookmarkStart w:id="1" w:name="A"/><w:r><w:t>1</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
            <w:p><w:hyperlink w:anchor="A"><w:r><w:t>2</w:t></w:r></w:hyperlink></w:p>
            </w:body></w:document>"#
        );
        for index in 0..3 {
            assert_eq!(
                rewrite(&source, Strict, |tx, ids| tx
                    .duplicate(ids[index])
                    .map(drop)),
                Err(Error::Unrepresentable)
            );
            assert_eq!(
                rewrite(&source, Strict, |tx, ids| tx.remove(ids[index]).map(drop)),
                Err(Error::Unrepresentable)
            );
        }
        assert_eq!(
            rewrite(&source, Strict, |tx, ids| tx.move_to(ids[2], 0)),
            Err(Error::Unrepresentable)
        );
        check(&source, Strict, &["0", "1", "2"])
    }

    #[test]
    fn range_across_paragraphs_guards_plain_middle_slots() -> Result<()> {
        let w = Strict.word();
        let source = format!(
            r#"<w:document xmlns:w="{w}"><w:body>
            <w:p><w:bookmarkStart w:id="1" w:name="A"/></w:p>
            <w:p><w:r><w:t>1</w:t></w:r></w:p>
            <w:p><w:bookmarkEnd w:id="1"/></w:p>
            <w:p><w:r><w:t>2</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        assert_eq!(
            rewrite(&source, Strict, |tx, ids| tx.remove(ids[1]).map(drop)),
            Err(Error::Unrepresentable)
        );
        let result = rewrite(&source, Strict, |tx, ids| tx.remove(ids[3]).map(drop))?;
        check(&result, Strict, &["", "1", ""])
    }

    #[test]
    fn only_selected_mc_paragraphs_runs_and_text_are_read_and_patched() -> Result<()> {
        for class in [Strict, Transitional] {
            let w = class.word();
            let source = format!(
                r#"<w:document xmlns:w="{w}" xmlns:m="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="urn:x"><w:body>
                <m:AlternateContent><m:Choice Requires="w"><w:p><w:r><w:t>1</w:t></w:r></w:p></m:Choice>
                <m:Fallback><w:p><w:hyperlink w:anchor="Q"><w:r><w:t>7</w:t></w:r></w:hyperlink></w:p></m:Fallback></m:AlternateContent>
                <w:p><m:AlternateContent><m:Choice Requires="x"><w:r><w:fldChar w:fldCharType="begin"/><w:t>8</w:t></w:r></m:Choice>
                <m:Fallback><w:r><w:t>2</w:t></w:r></m:Fallback></m:AlternateContent></w:p>
                <w:p><w:r><m:AlternateContent><m:Choice Requires="w"><w:t>3</w:t></m:Choice>
                <m:Fallback><w:t>9</w:t></m:Fallback></m:AlternateContent></w:r></w:p>
                </w:body></w:document>"#
            );
            check(&source, class, &["1", "2", "3"])?;
            assert_eq!(load(&source, class)?.diagnostics().count(), 0);
            let output = rewrite(&source, class, |tx, ids| {
                for (&id, value) in ids.iter().zip(["4", "5", "6"]) {
                    tx.replace(id, Object::Paragraph(value.into()))?;
                }
                Ok(())
            })?;
            let expected = source
                .replace(">1<", ">4<")
                .replace(">2<", ">5<")
                .replace(">3<", ">6<");
            assert_eq!(output, expected);
            check(&output, class, &["4", "5", "6"])?;
            assert_eq!(
                rewrite(&source, class, |tx, ids| tx.remove(ids[0]).map(drop)),
                Err(Error::Unrepresentable)
            );
        }
        Ok(())
    }

    #[test]
    fn localized_edit_leaves_other_runs_unknown_xml_and_tables_intact() -> Result<()> {
        for class in [Strict, Transitional] {
            let ns = class.word();
            let source = format!(
                r#"<x:document xmlns:x="{ns}" xmlns:w="urn:x"><x:body>
                <x:p><x:pPr><x:jc x:val="center"/></x:pPr><w:t>{OLD}</w:t>
                <x:r><x:t>{OLD}</x:t><x:tab/></x:r><x:bookmarkStart x:name="x" x:id="1"/>
                <x:r><x:rPr><x:b/></x:rPr><x:t w:a='>'>{OLD}</x:t></x:r>
                <x:bookmarkEnd x:id="1"/><!--1--></x:p>
                <x:tbl><x:tr><x:tc><x:p><x:r><x:t>{OLD}</x:t></x:r></x:p></x:tc></x:tr></x:tbl>
                <x:p/><x:sectPr/></x:body></x:document>"#
            );
            let model = load(&source, class)?;
            let [first, table, last] = *model.order() else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(model_text(&model, first)?, format!("{OLD}\t{OLD}"));
            assert_eq!(model_text(&model, last)?, "");
            let Object::Table(grid) = model.object(table)? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(grid.cell(0, 0).unwrap().text, OLD);
            let result = rewrite(&source, class, |tx, ids| {
                tx.replace(ids[0], Object::Paragraph(format!("{OLD}\t{NEW}")))
            })?;
            assert_eq!(
                result,
                source.replace(&format!("'>'>{OLD}"), &format!("'>'>{NEW}"))
            );
            let loaded = load(&result, class)?;
            assert_eq!(
                model_text(&loaded, loaded.order()[0])?,
                format!("{OLD}\t{NEW}")
            );
            assert_eq!(loaded.object(loaded.order()[1])?, model.object(table)?);
            assert_eq!(model_text(&loaded, loaded.order()[2])?, "");
        }
        Ok(())
    }

    #[test]
    fn empty_elements_preserve_spaces_unicode_and_xml_characters() -> Result<()> {
        let ns = Strict.word();
        let source = format!(
            r#"<document xmlns="{ns}"><body><p/><p><r/></p><p><r><rPr><i/></rPr><t/></r></p>
            <p><r><t xml:space="default"> {OLD} </t></r></p><sectPr/></body></document>"#
        );
        check(&source, Strict, &["", "", "", OLD])?;
        let text = format!(" {NEW} <&>\"'\t\n\r ");
        let result = rewrite(&source, Strict, |tx, ids| {
            for &id in ids {
                tx.replace(id, Object::Paragraph(text.clone()))?;
            }
            Ok(())
        })?;
        assert!(result.contains("<rPr><i/></rPr>"));
        assert!(result.contains("&lt;&amp;&gt;&quot;&apos;</t><tab/><br/>"));
        assert!(!result.contains("xml:space=\"default\""));
        check(&result, Strict, &[text.as_str(); 4])?;
        let next = rewrite(&result, Strict, |tx, ids| {
            tx.replace(ids[2], Object::Paragraph(OLD.into()))
        })?;
        check(&next, Strict, &[&text, &text, OLD, &text])
    }

    #[test]
    fn insert_between_and_after_paragraphs_before_the_final_section() -> Result<()> {
        let w = Transitional.word();
        let source = format!(r#"<document xmlns="{w}"><body><p/><p/><sectPr/></body></document>"#);
        let result = rewrite(&source, Transitional, |tx, ids| {
            let id = tx.insert(Object::Paragraph(NEW.into()))?;
            tx.move_to(id, 1)?;
            tx.replace(ids[1], Object::Paragraph(OLD.into()))?;
            tx.insert(Object::Paragraph(String::new()))?;
            Ok(())
        })?;
        assert!(result.ends_with("<p/><sectPr/></body></document>"));
        check(&result, Transitional, &["", NEW, OLD, ""])?;
        let next = rewrite(&result, Transitional, |tx, ids| {
            tx.remove(ids[1])?;
            Ok(())
        })?;
        check(&next, Transitional, &["", OLD, ""])?;
        let empty = format!(r#"<a:document xmlns:a="{w}"><a:body/></a:document>"#);
        let added = rewrite(&empty, Transitional, |tx, ids| {
            assert!(ids.is_empty());
            tx.insert(Object::Paragraph(OLD.into()))?;
            Ok(())
        })?;
        check(&added, Transitional, &[OLD])
    }

    #[test]
    fn unsupported_blocks_fields_and_objects_leave_link_text_editable() -> Result<()> {
        use eoc_model::Capability::{Editable, Preserve};
        for class in [Strict, Transitional] {
            let w = class.word();
            let source = format!(
                r#"<w:document xmlns:w="{w}"><w:body>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:pict/></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:fldChar w:fldCharType="begin"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:p><w:r><w:pict/></w:r></w:p>
                <w:p><w:hyperlink w:anchor="Q"><w:r><w:t>{OLD}</w:t></w:r></w:hyperlink></w:p>
                </w:body></w:document>"#
            );
            let model = load(&source, class)?;
            let ids = model.order();
            assert_eq!(ids.len(), 3);
            assert_eq!(model.capability(ids[0])?, Preserve);
            assert_eq!(model.capability(ids[1])?, Preserve);
            assert_eq!(model.capability(ids[2])?, Editable);
            assert!(model.diagnostics().any(|d|d.kind==DiagnosticKind::UnsupportedObject &&
                matches!(&d.location, Location::Source { object:None, bytes,.. } if source[bytes.clone()].starts_with("<w:tbl>"))));
            assert!(model.diagnostics().any(
                |d| d.kind == DiagnosticKind::BrokenLink && d.location.object() == Some(ids[2])
            ));
            let updated = rewrite(&source, class, |tx, ids| {
                tx.replace(ids[2], Object::Paragraph(NEW.into()))
            })?;
            assert_eq!(updated, source.replace(OLD, NEW));
            check(&updated, class, &["1", "", NEW])?;
        }
        Ok(())
    }

    #[test]
    fn ambiguous_style_revision_and_field_edits_are_rejected() -> Result<()> {
        let w = Strict.word();
        for inner in [
            format!("<r><rPr><b/></rPr><t>{OLD}</t></r><r><t>{OLD}</t></r>"),
            format!("<del><r><delText>{NEW}</delText></r></del><ins><r><t>{OLD}</t></r></ins>"),
            format!(r#"<r><fldChar xmlns:w="{w}" w:fldCharType="begin"/><t>{OLD}</t></r>"#),
            format!("<r><t><!--1-->{OLD}</t></r>"),
        ] {
            let source = format!(r#"<document xmlns="{w}"><body><p>{inner}</p></body></document>"#);
            assert_eq!(rewrite(&source, Strict, |_, _| Ok(()))?, source);
            let result = rewrite(&source, Strict, |tx, ids| {
                tx.replace(ids[0], Object::Paragraph(String::new()))
            });
            if inner.contains("<fldChar") || inner.contains("<ins>") {
                assert!(matches!(
                    result,
                    Err(Error::Model(ModelError::Restricted {
                        reason: DiagnosticKind::UnsupportedObject,
                        ..
                    }))
                ));
            } else {
                assert_eq!(result, Err(Error::Unrepresentable));
            }
        }
        Ok(())
    }

    #[test]
    fn namespace_class_and_body_must_agree() {
        let w = Strict.word();
        for source in [
            format!(
                r#"<s:document xmlns:s="{w}" s:conformance="transitional"><s:body/></s:document>"#
            ),
            format!(r#"<document xmlns="{w}"><body/><body/></document>"#),
            format!(r#"<document xmlns="{w}"><body xmlns="urn:x"/></document>"#),
            format!(
                r#"<document xmlns="{}"><body/></document>"#,
                Transitional.word()
            ),
        ] {
            assert!(matches!(load(&source, Strict), Err(Error::InvalidPackage)));
        }
    }

    #[test]
    fn late_locked_content_keeps_five_diagnostics_and_utf8_offsets() -> Result<()> {
        use DiagnosticKind::{
            BrokenLink, MissingFont, MissingGlyph, ProtectedRegion, UnsupportedObject,
        };
        for class in [Strict, Transitional] {
            let w = class.word();
            let r = class.rel();
            let source = format!(
                r#"<w:document xmlns:w="{w}" xmlns:r="{r}" xmlns:x="urn:x"><w:body>
                <w:p><w:hyperlink w:anchor="A"><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>
                <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>
                <w:p><w:bookmarkStart w:id="0" w:name="A"/><w:r><w:rPr>
                <w:rFonts w:ascii="EOCMissingFontFixture" w:eastAsia="B"/></w:rPr>
                <w:t>A初</w:t><x:z/></w:r><w:bookmarkEnd w:id="0"/>
                <w:hyperlink r:id="missing"><w:r><w:t>2</w:t></w:r></w:hyperlink></w:p>
                </w:sdtContent></w:sdt></w:body></w:document>"#
            );
            let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
            parts.set("word/document.xml", source.clone())?;
            let (mut package, doc) = crate::Package::open_first_bytes(&parts.encode()?, 1)?;
            let first = doc.snapshot()?;
            assert_eq!(first.model().order().len(), 1);
            assert!(
                first
                    .model()
                    .diagnostics()
                    .all(|d| d.kind == DiagnosticKind::Loading)
            );
            let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
            package.publish_load(&doc, batch)?;
            let snapshot = doc.snapshot()?;
            let id = snapshot.model().order()[1];
            assert_eq!(model_text(snapshot.model(), id)?, "A初2");
            let fonts = BTreeMap::from([("B".to_owned(), BTreeSet::from(['1']))]);
            let issues = snapshot.diagnostics(&fonts)?;
            assert_eq!(issues.len(), 5);
            for (kind, start) in [
                (BrokenLink, r#"<w:hyperlink r:id="missing""#),
                (ProtectedRegion, "<w:p><w:bookmarkStart"),
                (UnsupportedObject, "<x:z/>"),
            ] {
                let issue = issues.iter().find(|d| d.kind == kind).unwrap();
                let Location::Source {
                    part,
                    bytes,
                    object,
                } = &issue.location
                else {
                    return Err(Error::InvalidPackage);
                };
                assert_eq!(part.as_ref(), "word/document.xml");
                assert_eq!(*object, Some(id));
                assert!(source[bytes.clone()].starts_with(start));
            }
            for (kind, family, bytes) in [
                (MissingFont, "EOCMissingFontFixture", 0..1),
                (MissingGlyph, "B", 1..4),
            ] {
                assert!(issues.iter().any(|d| d.kind == kind
                    && d.location
                        == Location::Text {
                            object: id,
                            bytes: bytes.clone(),
                            family: family.into()
                        }));
            }
            assert!(matches!(
                doc.edit(snapshot.version(), |tx| tx
                    .replace(id, Object::Paragraph(NEW.into()))),
                Err(ModelError::Restricted { .. })
            ));
            assert!(
                first
                    .model()
                    .diagnostics()
                    .all(|d| d.kind == DiagnosticKind::Loading)
            );
        }
        Ok(())
    }

    #[test]
    fn relationship_precedes_anchor_and_deletion_lock_allows_content() -> Result<()> {
        let w = Strict.word();
        let r = Strict.rel();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, Strict)?;
        parts.add("word/_rels/document.xml.rels", format!(
            r##"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/hyperlink" TargetMode="External" Target="https://example.invalid"/>
            <Relationship Id="b" Type="{r}/hyperlink" Target="#%41"/>
            <Relationship Id="c" Type="{r}/hyperlink" Target="#C"/>
            </Relationships>"##
        ))?;
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:r="{r}"><w:body><w:p>
            <w:bookmarkStart w:id="1" w:name="A"/><w:bookmarkEnd w:id="1"/>
            <w:hyperlink r:id="a" w:anchor="B"><w:r><w:t>0</w:t></w:r></w:hyperlink>
            <w:hyperlink r:id="b"><w:r><w:t>2</w:t></w:r></w:hyperlink>
            <w:hyperlink r:id="c"><w:r><w:t>3</w:t></w:r></w:hyperlink>
            <w:hyperlink w:anchor="B"><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>
            <w:sdt><w:sdtPr><w:lock w:val="sdtLocked"/></w:sdtPr><w:sdtContent>
            <w:p><w:r><w:t>{OLD}</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
        );
        parts.set("word/document.xml", source.clone())?;
        let (package, doc) = crate::Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let issues = before.diagnostics(&BTreeMap::new())?;
        assert_eq!(issues.len(), 2);
        for start in [r#"<w:hyperlink r:id="c""#, "<w:hyperlink w:anchor"] {
            assert!(issues.iter().any(|issue| {
                issue.kind == DiagnosticKind::BrokenLink
                    && matches!(&issue.location, Location::Source { bytes, .. }
                        if source[bytes.clone()].starts_with(start))
            }));
        }
        let after = doc.edit(before.version(), |tx| {
            tx.replace(before.model().order()[1], Object::Paragraph(NEW.into()))
        })?;
        let (copy, _) = crate::Package::open(&package.encode(&after)?)?;
        assert_eq!(
            copy.part("word/document.xml")?,
            source.replace(OLD, NEW).as_bytes()
        );
        Ok(())
    }

    #[test]
    fn settings_enforcement_and_permission_ranges_follow_their_relationships() -> Result<()> {
        let w = Transitional.word();
        let r = Transitional.rel();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, Transitional)?;
        parts.add("word/_rels/document.xml.rels", format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/settings" Target="/z.xml"/></Relationships>"#
        ))?;
        parts.set(
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{w}"><w:body><w:p/>
            <w:permStart w:id="0" w:edGrp="everyone"/><w:p/><w:permEnd w:id="0"/>
            <w:p/></w:body></w:document>"#
            ),
        )?;
        let settings = format!(
            r#"<w:settings xmlns:w="{w}"><w:documentProtection w:edit="readOnly" w:enforcement="true"/></w:settings>"#
        );
        parts.add("z.xml", settings.clone())?;
        let mut model = Model::default();
        let mut remaining = MAX_EXPANDED_BYTES;
        read(&Opc::open(&parts)?, 0..3, &mut model, &mut remaining)?;
        let locked = model
            .diagnostics()
            .filter(|d| d.kind != DiagnosticKind::ProtectedStructure)
            .map(|d| {
                assert_eq!(d.kind, DiagnosticKind::ProtectedRegion);
                d.location.object().unwrap()
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(locked, BTreeSet::from([model.order()[0], model.order()[2]]));
        parts.set("z.xml", settings.replace("true", "false"))?;
        let mut model = Model::default();
        read(&Opc::open(&parts)?, 0..3, &mut model, &mut remaining)?;
        assert_eq!(model.diagnostics().count(), 0);
        Ok(())
    }

    #[test]
    fn direct_fonts_override_character_and_paragraph_styles_by_script() -> Result<()> {
        let w = Strict.word();
        let r = Strict.rel();
        let mut parts = crate::opc::blank(crate::DocumentApp::Doc, Strict)?;
        parts.add("word/_rels/document.xml.rels", format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/styles" Target="/y.xml"/></Relationships>"#
        ))?;
        parts.add("y.xml", format!(
            r#"<w:styles xmlns:w="{w}">
            <w:style w:styleId="P" w:type="paragraph" w:default="1">
            <w:rPr><w:rFonts w:ascii="D" w:eastAsia="B"/></w:rPr></w:style>
            <w:style w:styleId="T" w:type="character"><w:rPr><w:rFonts w:ascii="A"/></w:rPr></w:style>
            <w:style w:styleId="U" w:type="character"><w:basedOn w:val="T"/></w:style></w:styles>"#
        ))?;
        parts.set(
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{w}"><w:body><w:p>
            <w:r><w:rPr><w:rStyle w:val="U"/></w:rPr><w:t>0初</w:t></w:r>
            <w:r><w:rPr><w:rStyle w:val="U"/><w:rFonts w:ascii="C"/></w:rPr><w:t>1</w:t></w:r>
            <w:r><w:rPr><w:rFonts w:asciiTheme="majorAscii" w:ascii="X"/></w:rPr><w:t>2</w:t></w:r>
            <w:r><w:t>3</w:t></w:r></w:p></w:body></w:document>"#
            ),
        )?;
        let mut model = Model::default();
        let mut remaining = MAX_EXPANDED_BYTES;
        read(&Opc::open(&parts)?, 0..1, &mut model, &mut remaining)?;
        let id = model.order()[0];
        let issues = Document::new(model)?
            .snapshot()?
            .diagnostics(&BTreeMap::new())?;
        assert_eq!(issues.len(), 4);
        for (issue, (family, bytes)) in
            issues
                .iter()
                .zip([("A", 0..1), ("B", 1..4), ("C", 4..5), ("D", 6..7)])
        {
            assert_eq!(issue.kind, DiagnosticKind::MissingFont);
            assert_eq!(
                issue.location,
                Location::Text {
                    object: id,
                    bytes,
                    family: family.into()
                }
            );
        }
        Ok(())
    }
}
