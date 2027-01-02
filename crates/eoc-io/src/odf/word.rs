pub(super) mod equations;
pub(super) mod flow;
pub(super) mod guard;
mod pictures;
pub(super) mod properties;
mod references;
mod review;
pub(crate) mod runs;
mod sections;
mod styles;
pub(in crate::odf) mod table;
mod unread;
pub(crate) use equations::separate as separate_formulas;
pub(crate) use flow::{hold as hold_flow, levels::hold as hold_levels};
pub(crate) use pictures::place::{Held, write as write_held};
pub(super) use properties::attributes;
pub(crate) use properties::valid_language;
pub(crate) use references::field::holds as holds_field;
pub(crate) use references::styles::{NoteStyles, write as write_note_styles};
pub(crate) use review::release;
pub(crate) use sections::columns::{Columns, write as write_columns};
pub(crate) use sections::headers::{
    holds as holds_running_field, write_styles as write_running_styles,
};
pub(crate) use sections::running::texts as running_texts;
pub(crate) use styles::fonts::{
    DocumentFonts, ScriptFonts, read as read_document_fonts, write as write_fonts,
};
pub(crate) use table::stories::{assemble as assemble_tables, token as table_token};

use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    CellAddress, DiagnosticKind, Location, Model, Object, ObjectId, ParagraphProperties,
};
use roxmltree::Node;

use super::{CONTENT, DRAW, OFFICE, SVG, TABLE, TEXT, XLINK, picture, text};
use crate::word::order;
use crate::xml::Edits;
use crate::{Error, Parts, Result};

fn paragraph_ids(ids: &[ObjectId], after: &Model) -> Result<Vec<(usize, ObjectId)>> {
    let mut result = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        if matches!(after.object(id)?, Object::Paragraph(_)) {
            result.try_reserve(1).map_err(|_| Error::Limit)?;
            result.push((index, id));
        }
    }
    Ok(result)
}

pub(crate) fn write_properties(
    parts: &Parts,
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[ObjectId],
) -> Result<()> {
    let paragraphs = paragraph_ids(ids, after)?;
    let review = review::prepare(before, after, out, &paragraphs)?;
    references::write(before, after, out, &paragraphs)?;
    styles::write(before, after, out, &paragraphs)?;
    properties::write_properties(&out.clone(), before, after, out, ids)?;
    sections::write(parts, before, after, out, &paragraphs)?;
    review.finish(after, out)?;
    styles::verify(out, after, &paragraphs)
}

// The generated text of an index sits in its index-body, next to templates that are not content.
fn is_index(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace() == Some(TEXT)
        && matches!(
            node.tag_name().name(),
            "table-of-content"
                | "illustration-index"
                | "table-index"
                | "object-index"
                | "user-index"
                | "alphabetical-index"
                | "bibliography"
        )
}

fn blocks<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    held_by(body, holds_blocks)
}

/// The blocks of the body and of all table cells in it.
fn deep_blocks<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    held_by(body, |a| {
        holds_blocks(a) || a.tag_name().namespace() == Some(TABLE)
    })
}

fn held_by<'a, 'i>(
    body: Node<'a, 'i>,
    holds: impl Fn(Node<'a, 'i>) -> bool,
) -> impl Iterator<Item = Node<'a, 'i>> {
    body.descendants().skip(1).filter(move |n| {
        n.is_element() && n.ancestors().skip(1).take_while(|a| *a != body).all(&holds)
    })
}

fn holds_blocks(a: Node<'_, '_>) -> bool {
    is_index(a)
        || a.tag_name().namespace() == Some(TEXT)
            && matches!(
                a.tag_name().name(),
                "section"
                    | "list"
                    | "list-item"
                    | "list-header"
                    | "numbered-paragraph"
                    | "index-body"
                    | "index-title"
            )
}

pub(super) fn is_paragraph(node: Node<'_, '_>) -> bool {
    node.has_tag_name((TEXT, "p")) || node.has_tag_name((TEXT, "h"))
}

pub(super) fn body_units<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    blocks(body).filter(|n| is_paragraph(*n) || n.has_tag_name((TABLE, "table")))
}

fn units<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    blocks(body).filter(|n| is_paragraph(*n))
}

fn unsupported(n: Node<'_, '_>) -> bool {
    match n.tag_name().namespace() {
        Some(TEXT | OFFICE | SVG) => false,
        Some(TABLE) => n.tag_name().name() == "table",
        Some(DRAW) => matches!(
            n.tag_name().name(),
            "object" | "object-ole" | "plugin" | "applet" | "floating-frame" | "image"
        ),
        _ => true,
    }
}

/// Whether neither editing nor an update may change this node.
pub(crate) fn protected(p: Node<'_, '_>) -> Result<bool> {
    let entry = references::contents::generated(p)?;
    for section in p.ancestors().filter(|n| {
        n.has_tag_name((TEXT, "section"))
            || n.has_tag_name((TEXT, "index-title"))
            || is_index(*n) && !(entry && n.has_tag_name((TEXT, "table-of-content")))
    }) {
        match section.attribute((TEXT, "protected")) {
            Some("true" | "1") => return Ok(true),
            None | Some("false" | "0") => {}
            _ => return Err(Error::InvalidXml),
        }
    }
    Ok(false)
}

pub(super) fn read(
    body: Node<'_, '_>,
    styles: Option<Node<'_, '_>>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
    parts: &Parts,
) -> Result<()> {
    let mut reader = picture::Reader::new(parts, body.document().root_element(), styles)?;
    let mut formulas = equations::Reader::new(parts);
    let review = review::Reader::new(body, styles)?;
    let paragraphs = properties::Paragraphs::new(body.document().root_element());
    let direct = properties::Direct::new(body.document().root_element(), styles)?;
    let lists = flow::lists::Lists::new(body, styles)?;
    let targets = text::internal_targets(body);
    let restricted = runs::restricted(body);
    let part: Arc<str> = Arc::from(CONTENT);
    let location = |node: Node<'_, '_>, object| Location::Source {
        part: Arc::clone(&part),
        bytes: node.range(),
        object,
    };
    let mut guards = guard::Reader::new(body);
    let mut index: usize = 0;
    let mut loaded = Vec::new();
    let mut fonts = Vec::new();
    let mut cells = Vec::new();
    let mut frames = vec![table::stories::Frame::body(body)];
    while let Some(frame) = frames.last_mut() {
        let Some(p) = frame.next(model) else {
            if let Some(done) = frames.pop() {
                done.close(model)?;
            }
            continue;
        };
        let inner = frame.is_cell();
        if p.has_tag_name((TABLE, "table")) {
            if inner || range.contains(&index) {
                let mut budget = *remaining;
                match table::read_with_fonts(p, styles, Some(&direct.fonts), &mut budget) {
                    Ok((grid, found)) => {
                        *remaining = budget;
                        let id = model.insert(Object::Table(grid))?;
                        guards.add(p, id)?;
                        if !found.is_empty() {
                            cells.try_reserve(1).map_err(|_| Error::Limit)?;
                            cells.push((id, found));
                        }
                        if protected(p)? || table::protected(p)? {
                            model.report_guarded(location(p, Some(id)))?;
                        }
                        if runs::intersects(&restricted, p) {
                            model
                                .report(DiagnosticKind::UnsupportedObject, location(p, Some(id)))?;
                        }
                    }
                    Err(Error::Unsupported) => {
                        match table::stories::open(p, styles, model, remaining) {
                            Ok((id, cells)) => {
                                guards.add(p, id)?;
                                let kind = DiagnosticKind::UnsupportedObject;
                                model.report(kind, location(p, Some(id)))?;
                                if protected(p)? || table::protected(p)? {
                                    model.report_guarded(location(p, Some(id)))?;
                                }
                                frames.extend(cells);
                            }
                            Err(Error::Unsupported) => {
                                let kind = DiagnosticKind::UnsupportedObject;
                                model.report(kind, location(p, None))?;
                                unread::table(model, &part, p)?;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            index += usize::from(!inner);
            continue;
        }
        if !is_paragraph(p) {
            if inner || range.contains(&index.saturating_sub(1)) {
                if unsupported(p) {
                    model.report(DiagnosticKind::UnsupportedObject, location(p, None))?;
                }
                unread::block(model, &part, p)?;
            }
            continue;
        }
        index += usize::from(!inner);
        if !inner && !range.contains(&(index - 1)) {
            continue;
        }
        let blocked = runs::intersects(&restricted, p);
        let mut objects = Vec::new();
        for frame in pictures::frames(p) {
            let value = if equations::has_object(frame) {
                formulas.read(frame, remaining)?.map(Object::Equation)
            } else {
                reader.read(frame, remaining)?.map(Object::Drawing)
            };
            if let Some(value) = value {
                objects.push((frame, value));
            }
        }
        let standalone = objects.len() == 1 && pictures::standalone(p, objects[0].0);
        if standalone {
            let (frame, object) = objects.pop().ok_or(Error::InvalidPackage)?;
            let id = pictures::insert(model, frame, object, None, &reader, blocked)?;
            guards.add(p, id)?;
            continue;
        }
        let limit = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        let styled = !blocked && runs::supported(p);
        let database = !blocked
            && p.descendants()
                .any(|n| n.has_tag_name((TEXT, "database-display")));
        let mut leaves = Vec::new();
        let (value, ranges) = text::read_with_nodes(p, limit, &direct.fonts, |bytes| {
            if (styled || database) && !bytes.is_empty() {
                leaves.try_reserve(1).map_err(|_| Error::Limit)?;
                leaves.push(bytes);
            }
            Ok(())
        })?;
        *remaining = limit - value.len();
        if let Some(last) = leaves.last_mut() {
            last.end = value.len();
            if last.start >= last.end {
                leaves.pop();
            }
        }
        let (mut refs, unsupported_refs) = match references::read(p, &value, remaining) {
            Ok(refs) => (refs, false),
            Err(Error::Unsupported) => (Vec::new(), true),
            Err(e) => return Err(e),
        };
        let continues =
            !unsupported_refs && references::contents::read(p, value.len(), &mut refs, remaining)?;
        let plain = text::editable(p);
        let mut editable = if blocked || unsupported_refs {
            false
        } else if plain || !leaves.is_empty() || !refs.is_empty() {
            true
        } else if let Some(spans) = segments(p, &value)? {
            leaves = spans.into_iter().map(|(bytes, _)| bytes).collect();
            true
        } else {
            false
        };
        let formats = direct.read(p, &value, remaining)?;
        let offsets = (!objects.is_empty())
            .then(|| text::Offsets::new(p, &value))
            .transpose()?;
        let id = model.insert(Object::Paragraph(value))?;
        loaded.try_reserve(1).map_err(|_| Error::Limit)?;
        loaded.push((p, id));
        let mut frames = Vec::new();
        // Protection reported for the paragraph would reject the anchors of its own source.
        for (frame, object) in objects {
            let byte = offsets
                .as_ref()
                .filter(|_| reader.in_text(frame))
                .map_or(0, |offsets| offsets.byte(frame.range().start));
            pictures::insert(model, frame, object, Some((id, byte)), &reader, blocked)?;
            frames.push(frame);
        }
        if !formats.is_empty() {
            model.record_text_formats(id, &formats)?;
        }
        let format = paragraphs.read(p);
        if format != Default::default() {
            model.set_paragraph_format(id, format)?;
        }
        match paragraphs.flow(p).and_then(|mut props| {
            props.numbering = lists.read(p)?;
            Ok(props)
        }) {
            Ok(flow) if flow != Default::default() => {
                *remaining = remaining
                    .checked_sub(
                        size_of::<ParagraphProperties>()
                            + flow.numbering.as_ref().map_or(0, |n| n.instance.len())
                            + flow.tabs.len() * size_of::<eoc_model::TabStop>(),
                    )
                    .ok_or(Error::Limit)?;
                model.set_paragraph_properties(
                    id,
                    ParagraphProperties {
                        flow,
                        ..Default::default()
                    },
                )?;
            }
            Ok(_) => {}
            Err(Error::Unsupported) => {
                model.report(DiagnosticKind::UnsupportedObject, location(p, Some(id)))?
            }
            Err(error) => return Err(error),
        }
        if !refs.is_empty() || continues {
            let mut props = model.paragraph_properties(id)?.clone();
            props.references = refs;
            props.continues_contents = continues;
            model.set_paragraph_properties(id, props)?;
        }
        unread::paragraph(model, &part, p, id, &frames)?;
        if leaves.len() > 1 || (!plain && (styled || database) && !leaves.is_empty()) {
            *remaining = remaining
                .checked_sub(leaves.len() * size_of::<runs::Span>())
                .ok_or(Error::Limit)?;
            model.record_text_runs(id, &leaves)?;
        }
        if !ranges.is_empty() {
            *remaining = remaining
                .checked_sub(std::mem::size_of_val(ranges.as_slice()))
                .ok_or(Error::Limit)?;
            fonts.try_reserve(1).map_err(|_| Error::Limit)?;
            fonts.push((id, ranges));
        }
        match review.read(p, id, model, remaining) {
            Ok(true) => editable = !unsupported_refs,
            Ok(false) => {}
            Err(Error::Unsupported) => editable = false,
            Err(e) => return Err(e),
        }
        guards.add(p, id)?;
        if protected(p)? {
            model.report_guarded(location(p, Some(id)))?;
        } else if references::contents::generated(p)? {
            model.report_generated(location(p, Some(id)))?;
        }
        let mut opaque = false;
        for node in p.descendants().skip(1).filter(Node::is_element) {
            if !node.parent_element().is_some_and(|n| {
                matches!(n.tag_name().namespace(), Some(TEXT | DRAW)) && !unsupported(n)
            }) {
                continue;
            }
            if (node.has_tag_name((TEXT, "a")) || node.has_tag_name((DRAW, "a")))
                && text::broken_link(node, &targets)
            {
                model.report(DiagnosticKind::BrokenLink, location(node, Some(id)))?;
            } else if unsupported(node)
                && (!editable || node.has_tag_name((DRAW, "object")))
                && !frames
                    .iter()
                    .any(|frame| node.parent_element() == Some(*frame))
            {
                opaque = true;
                model.report(DiagnosticKind::UnsupportedObject, location(node, Some(id)))?;
            }
        }
        if !opaque && !editable {
            model.report(DiagnosticKind::UnsupportedObject, location(p, Some(id)))?;
        }
    }
    if styles.is_some() || !parts.contains(super::STYLES) {
        styles::read(
            body.document().root_element(),
            styles,
            &loaded,
            model,
            remaining,
        )?;
        sections::read(parts, &loaded, model)?;
    }
    guards.finish(model)?;
    for (id, ranges) in fonts {
        record_fonts(model, id, ranges, remaining)?;
    }
    for (table, found) in cells {
        for ((row, column), ranges) in found {
            let at = CellAddress { table, row, column };
            for (bytes, (family, specific)) in ranges {
                if specific || model.default_format().font_family.as_deref() != Some(family) {
                    *remaining = remaining.checked_sub(family.len()).ok_or(Error::Limit)?;
                    model.record_cell_font(at, bytes, family)?;
                }
            }
        }
    }
    Ok(())
}

// A font already owned by a direct or named style must follow later edits to that style.
fn record_fonts(
    model: &mut Model,
    id: ObjectId,
    ranges: text::WordFontRanges<'_>,
    remaining: &mut usize,
) -> Result<()> {
    let formats = model.layout_formats(eoc_model::EditTarget::Object(id))?;
    for (range, (family, specific)) in ranges {
        let mut start = range.start;
        let first = formats.partition_point(|span| span.bytes.end <= range.start);
        for run in formats[first..]
            .iter()
            .take_while(|run| run.bytes.start < range.end)
        {
            if specific || run.format.font_family.as_deref() != Some(family) {
                continue;
            }
            if start < run.bytes.start {
                *remaining = remaining.checked_sub(family.len()).ok_or(Error::Limit)?;
                model.record_font(id, start..run.bytes.start, family)?;
            }
            start = run.bytes.end.min(range.end);
        }
        if start < range.end {
            *remaining = remaining.checked_sub(family.len()).ok_or(Error::Limit)?;
            model.record_font(id, start..range.end, family)?;
        }
    }
    Ok(())
}

fn paragraph(model: &Model, id: ObjectId) -> Result<&str> {
    match model.object(id)? {
        Object::Paragraph(s) => Ok(s),
        _ => Err(Error::Unrepresentable),
    }
}

fn extension(node: Node<'_, '_>) -> bool {
    node.is_element()
        && node.descendants().filter(Node::is_element).all(|part| {
            !matches!(
                part.tag_name().namespace(),
                Some(TEXT | DRAW | TABLE | OFFICE | SVG)
            ) && part.attributes().all(|a| a.namespace() != Some(XLINK))
        })
}

type Segment<'a, 'i> = (Range<usize>, Node<'a, 'i>);

fn segments<'a, 'i>(p: Node<'a, 'i>, value: &str) -> Result<Option<Vec<Segment<'a, 'i>>>> {
    let mut at = 0usize;
    let mut spans = Vec::new();
    for node in p.children() {
        let rest = value.get(at..).ok_or(Error::InvalidXml)?;
        let len = if node.is_text() {
            let raw = node.text().ok_or(Error::InvalidXml)?;
            if !rest.starts_with(raw) {
                return Ok(None);
            }
            raw.len()
        } else if node.has_tag_name((TEXT, "span")) && text::editable(node) {
            let inner = text::read(node, value.len())?;
            if !rest.starts_with(&inner) {
                return Ok(None);
            }
            inner.len()
        } else if text::plain(node) {
            if node.has_tag_name((TEXT, "s")) {
                node.attribute((TEXT, "c"))
                    .unwrap_or("1")
                    .parse()
                    .map_err(|_| Error::InvalidXml)?
            } else {
                1
            }
        } else if node.is_comment() || extension(node) || pictures::is_frame(node) {
            continue;
        } else {
            return Ok(None);
        };
        let end = at.checked_add(len).ok_or(Error::Limit)?;
        if len > 0 {
            spans.try_reserve(1).map_err(|_| Error::Limit)?;
            spans.push((at..end, node));
        }
        at = end;
    }
    Ok((at == value.len() && !spans.is_empty()).then_some(spans))
}

fn update(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    mapped: Option<&[runs::Span]>,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(ranges) = mapped
        && runs::supported(p)
    {
        return runs::write(p, old, new, ranges, edits);
    }
    if text::editable(p) {
        return text::set(p, new, edits);
    }
    let spans = segments(p, old)?.ok_or(Error::Unrepresentable)?;
    let (removed, inserted) = eoc_model::text_change(old, new);
    if let Some(ranges) = mapped {
        runs::check_single(&spans, old, new, ranges, &removed)?;
    }
    let mut candidates = spans
        .into_iter()
        .filter(|(range, _)| range.start <= removed.start && removed.end <= range.end);
    let (range, node) = candidates.next().ok_or(Error::Unrepresentable)?;
    if candidates.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let value = [
        &old[range.start..removed.start],
        inserted,
        &old[removed.end..range.end],
    ]
    .concat();
    if node.has_tag_name((TEXT, "span")) {
        text::set(node, &value, edits)
    } else {
        edits.replace(node.range(), text::content(&value, true)?);
        Ok(())
    }
}

fn repeatable(p: Node<'_, '_>) -> bool {
    p.descendants().all(|n| {
        if text::plain(n) {
            return true;
        }
        (is_paragraph(n) || n.has_tag_name((TEXT, "span")))
            && n.attributes().all(|a| {
                a.namespace() == Some(TEXT)
                    && matches!(a.name(), "style-name" | "class-names" | "outline-level")
            })
    })
}

pub(super) struct Written {
    pub(super) changes: picture::Changes,
    ids: Vec<ObjectId>,
    tables: table::Writer,
}

impl Written {
    pub(super) fn finish(self, out: &mut Parts) -> Result<Vec<ObjectId>> {
        let xml = out.text(CONTENT)?;
        let tree = crate::xml::parse(xml)?;
        let mut styles = Edits::default();
        self.tables.finish(tree.root_element(), &mut styles)?;
        let value = styles.apply(xml)?;
        if value != xml {
            out.set(CONTENT, value)?;
        }
        Ok(self.ids)
    }
}

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
    parts: &Parts,
    out: &mut Parts,
) -> Result<Option<Written>> {
    for &id in after.order() {
        if matches!(after.object(id)?, Object::Paragraph(_))
            && after.paragraph_properties(id)?.mark != eoc_model::Format::default()
        {
            return Err(Error::Unrepresentable);
        }
    }
    if picture::present(before)?
        || picture::present(after)?
        || equations::present(before)
        || equations::present(after)
        || [before, after].into_iter().any(|m| {
            m.order()
                .iter()
                .any(|&id| matches!(m.object(id), Ok(Object::Table(_))))
        })
    {
        return pictures::write(body, before, after, edits, parts, out).map(Some);
    }
    let structural = before.order() != after.order();
    let restricted = runs::restricted(body);
    let nodes = units(body).map(|node| order::SourceParagraph {
        node,
        fixed: structural
            && node.descendants().any(|n| {
                n.tag_name().namespace() == Some(TEXT)
                    && !matches!(
                        n.tag_name().name(),
                        "p" | "h" | "span" | "s" | "tab" | "line-break"
                    )
            }),
        repeatable: structural && repeatable(node),
        removable: false,
        entry: references::contents::entry(node),
    });
    order::write(body, None, nodes, before, after, edits, |origin, id| {
        let Some((source_id, node)) = origin else {
            return text::paragraph(paragraph(after, id)?);
        };
        let mut local = Edits::default();
        patch(before, after, source_id, id, node, &restricted, &mut local)?;
        local.apply_node(node)
    })?;
    Ok(None)
}

fn patch(
    before: &Model,
    after: &Model,
    source_id: ObjectId,
    id: ObjectId,
    node: Node<'_, '_>,
    restricted: &[Range<usize>],
    edits: &mut Edits,
) -> Result<()> {
    let value = paragraph(after, id)?;
    let old = paragraph(before, source_id)?;
    let mapped = after.text_edits(id);
    if old == value && (mapped.is_none() || before.text_edits(source_id) == mapped) {
        return Ok(());
    }
    if review::present(node) {
        return Ok(());
    }
    if runs::intersects(restricted, node) {
        return Err(Error::Unrepresentable);
    }
    if !before
        .paragraph_properties(source_id)?
        .references
        .is_empty()
    {
        return Ok(());
    }
    update(node, old, value, mapped, edits)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::odf::{self, STYLE};
    use crate::{DocumentApp, OdfVersion, Package};

    #[test]
    fn editing_and_moving_an_anchored_paragraph_preserves_xml_and_duplicate_style() -> Result<()> {
        let marked = r#"<text:p x:k='A'>1<x:z x:k="B"/>2</text:p>"#;
        let styled =
            r#"<text:p text:style-name="P"><text:span text:style-name="T">12</text:span></text:p>"#;
        let original = format!("{marked}{styled}<text:p>0</text:p>");
        let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
        let source = parts.text(CONTENT)?
            .replace("<office:body>", &format!(
                r#"<office:automatic-styles xmlns:s="{STYLE}"><s:style s:family="paragraph" s:name="P"/><s:style s:family="text" s:name="T"/></office:automatic-styles><office:body>"#
            ))
            .replace("<office:text>", r#"<office:text xmlns:x="urn:x">"#)
            .replace("<text:p/>", &original);
        parts.set(CONTENT, source.clone())?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let ids = before.model().order();
        let after = doc.edit(before.version(), |tx| {
            tx.move_to(ids[1], 0)?;
            tx.replace(ids[0], Object::Paragraph("13".into()))?;
            let copy = tx.duplicate(ids[1])?;
            tx.replace(copy, Object::Paragraph("14".into()))?;
            tx.remove(ids[2])?;
            Ok(())
        })?;
        let (out, reopened) = Package::open(&package.encode(&after)?)?;
        let expected = [
            styled,
            &marked.replace('2', "3"),
            &styled.replace("12", "14"),
        ]
        .concat();
        assert_eq!(
            out.part(CONTENT)?,
            source.replace(&original, &expected).as_bytes()
        );
        let snapshot = reopened.snapshot()?;
        let values = snapshot
            .model()
            .order()
            .iter()
            .map(|&id| paragraph(snapshot.model(), id))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(values, ["12", "13", "14"]);
        Ok(())
    }

    #[test]
    fn refusing_an_ambiguous_anchor_edit_or_copy_keeps_the_original() -> Result<()> {
        let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
        let source = parts.text(CONTENT)?.replace(
            "<text:p/>",
            r#"<text:p>1<x:z xmlns:x="urn:x"/>2</text:p><text:p xml:id="A">3</text:p>"#,
        );
        parts.set(CONTENT, source.clone())?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let ids = initial.model().order();
        for value in ["34", "102"] {
            let changed = doc.edit(doc.snapshot()?.version(), |tx| {
                tx.replace(ids[0], Object::Paragraph(value.into()))
            })?;
            assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
            doc.undo(changed.version())?;
        }
        for &id in ids {
            let copied = doc.edit(doc.snapshot()?.version(), |tx| tx.duplicate(id).map(drop))?;
            assert_eq!(package.encode(&copied), Err(Error::Unrepresentable));
            doc.undo(copied.version())?;
            let deleted = doc.edit(doc.snapshot()?.version(), |tx| tx.remove(id).map(drop))?;
            assert_eq!(package.encode(&deleted), Err(Error::Unrepresentable));
            doc.undo(deleted.version())?;
        }
        assert_eq!(package.part(CONTENT)?, source.as_bytes());
        assert!(!doc.is_modified()?);
        Ok(())
    }

    #[test]
    fn a_bookmark_range_protects_its_middle_paragraph_from_structural_edits() -> Result<()> {
        let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_3)?;
        let source = parts.text(CONTENT)?.replace(
            "<text:p/>",
            r#"<text:p><text:bookmark-start text:name="A"/></text:p><text:p>1</text:p><text:p><text:bookmark-end text:name="A"/></text:p>"#,
        );
        parts.set(CONTENT, source.clone())?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let snapshot = doc.snapshot()?;
        let middle = snapshot.model().order()[1];
        let changed = doc.edit(snapshot.version(), |tx| tx.duplicate(middle).map(drop))?;
        assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
        assert_eq!(package.part(CONTENT)?, source.as_bytes());
        Ok(())
    }

    #[test]
    fn protected_nested_paragraph_arrives_with_styles_links_and_unknown_xml() -> Result<()> {
        use DiagnosticKind::{
            BrokenLink, MissingFont, MissingGlyph, ProtectedRegion, UnsupportedObject,
        };

        let source = format!(
            r##"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:b="{TABLE}"
            xmlns:s="{STYLE}" xmlns:v="{SVG}" xmlns:l="{XLINK}" xmlns:x="urn:x" o:version="1.4">
            <o:font-face-decls><s:font-face s:name="A" v:font-family="'EOCMissingFontFixture'"/></o:font-face-decls>
            <o:automatic-styles>
            <s:style s:name="P" s:family="paragraph"><s:text-properties s:font-family-asian="B"/></s:style>
            <s:style s:name="T" s:family="text"><s:text-properties s:font-name="A"/></s:style>
            </o:automatic-styles><o:body><o:text>
            <t:p><t:a l:href="#%41">1</t:a><t:a l:href="https://example.invalid">2</t:a></t:p>
            <b:table b:name="A"><b:table-row><b:table-cell><t:p>0</t:p></b:table-cell></b:table-row></b:table>
            <t:section t:name="Q" t:protected="true"><t:section t:name="R">
            <t:p t:style-name="P"><t:bookmark t:name="A"/><t:span t:style-name="T">A<t:s t:c="2"/>初<x:z/></t:span><t:a l:href="#B">2</t:a></t:p>
            </t:section></t:section></o:text></o:body></o:document-content>"##
        );
        let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
        parts.set(CONTENT, source.clone())?;
        let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        assert_eq!(package.load_progress().body.total, 3);
        let first = doc.snapshot()?;
        let front = first.model().order()[0];
        assert_eq!(
            first.model().capability(front)?,
            eoc_model::Capability::Preserve
        );
        assert!(
            first
                .model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::Loading)
        );
        assert_eq!(first.model().order().len(), 1);
        let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
        package.publish_load(&doc, batch)?;
        let second = doc.snapshot()?;
        let Object::Table(grid) = second.model().object(second.model().order()[1])? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(grid.cell(0, 0).unwrap().text, "0");
        let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
        package.publish_load(&doc, batch)?;
        let snapshot = doc.snapshot()?;
        let id = snapshot.model().order()[2];
        assert_eq!(paragraph(snapshot.model(), id)?, "A  初2");
        let coverage = BTreeMap::from([("B".to_owned(), BTreeSet::from(['1']))]);
        let issues = snapshot.diagnostics(&coverage)?;
        assert_eq!(issues.len(), 6);
        for (kind, start) in [
            (BrokenLink, r##"<t:a l:href="#B""##),
            (ProtectedRegion, "<t:p t:style-name"),
            (UnsupportedObject, "<x:z/>"),
        ] {
            let issue = issues
                .iter()
                .find(|d| d.kind == kind && d.location.object() == Some(id))
                .unwrap();
            let Location::Source {
                part,
                bytes,
                object,
            } = &issue.location
            else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(part.as_ref(), CONTENT);
            assert_eq!(*object, Some(id));
            assert!(source[bytes.clone()].starts_with(start));
        }
        for (kind, family, bytes) in [
            (MissingFont, "EOCMissingFontFixture", 0..1),
            (MissingGlyph, "B", 3..6),
        ] {
            assert!(issues.iter().any(|d| d.kind == kind
                && d.location
                    == Location::Text {
                        object: id,
                        bytes: bytes.clone(),
                        family: family.into()
                    }));
        }
        Ok(())
    }

    #[test]
    fn editing_inside_an_unprotected_section_keeps_its_boundaries() -> Result<()> {
        let source = format!(
            r#"<o:document-content xmlns:o="{OFFICE}" xmlns:t="{TEXT}" xmlns:x="urn:x" o:version="1.3">
            <o:body><o:text><t:p>1</t:p><x:z/><t:section t:name="A" t:protected="false">
            <t:h t:outline-level="1">初版往返校验文本</t:h></t:section><t:p>2</t:p>
            </o:text></o:body></o:document-content>"#
        );
        let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_3)?;
        parts.set(CONTENT, source.clone())?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let issues = before.diagnostics(&BTreeMap::new())?;
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, DiagnosticKind::UnsupportedObject);
        assert_eq!(issues[0].location.object(), None);
        let edited = doc.edit(before.version(), |tx| {
            tx.replace(
                before.model().order()[1],
                Object::Paragraph("修订后往返校验文本".into()),
            )
        })?;
        let (copy, _) = Package::open(&package.encode(&edited)?)?;
        let expected = source.replace("初版往返校验文本", "修订后往返校验文本");
        assert_eq!(copy.part(CONTENT)?, expected.as_bytes());
        Ok(())
    }
}
