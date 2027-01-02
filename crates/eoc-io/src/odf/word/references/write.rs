use std::ops::Range;

use super::*;

struct Event {
    at: usize,
    close: bool,
    order: usize,
    skip: usize,
    xml: String,
}

#[derive(Default)]
struct Markup {
    events: Vec<Event>,
    size: usize,
}

impl Markup {
    fn add(
        &mut self,
        at: usize,
        close: bool,
        order: usize,
        skip: usize,
        xml: String,
    ) -> Result<()> {
        self.size = self
            .size
            .checked_add(xml.len() + size_of::<Event>())
            .filter(|&n| n <= MAX_EXPANDED_BYTES)
            .ok_or(Error::Limit)?;
        self.events.try_reserve(1).map_err(|_| Error::Limit)?;
        self.events.push(Event {
            at,
            close,
            order,
            skip,
            xml,
        });
        Ok(())
    }
    fn pair(&mut self, bytes: &Range<usize>, start: String, end: String) -> Result<()> {
        let order = self.events.len();
        self.add(bytes.start, false, order, bytes.start, start)?;
        if !end.is_empty() {
            self.add(bytes.end, true, usize::MAX - order, bytes.end, end)?;
        }
        Ok(())
    }
    fn render(mut self, value: &str, declare: bool) -> Result<String> {
        self.events.sort_by_key(|v| (v.at, !v.close, v.order));
        let mut xml = String::new();
        let mut cursor = 0;
        for event in self.events {
            let part = value.get(cursor..event.at).ok_or(Error::Unrepresentable)?;
            xml.push_str(&text::content(part, declare)?);
            xml.push_str(&event.xml);
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            cursor = event.skip;
        }
        xml.push_str(&text::content(
            value.get(cursor..).ok_or(Error::Unrepresentable)?,
            declare,
        )?);
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(xml)
    }
}

fn change(node: Node<'_, '_>, name: (&str, &str), value: &str) -> Result<String> {
    let attr = node.attribute_node(name).ok_or(Error::Unrepresentable)?;
    if attr.value() == value {
        return Ok(raw(node).to_owned());
    }
    let mut edits = Edits::default();
    edits.replace(attr.range_value(), escape(value)?);
    edits.apply_node(node)
}

fn note_xml(tag: &str, note: &Note, source: Option<&Source<'_, '_>>) -> Result<String> {
    let citation = if let Some(label) = &note.citation {
        let label = escape(label)?;
        format!(
            r#"<text:note-citation xmlns:text="{TEXT}" text:label="{label}">{label}</text:note-citation>"#
        )
    } else {
        format!(r#"<text:note-citation xmlns:text="{TEXT}"/>"#)
    };
    let mut body = String::new();
    for line in note.body.split('\n') {
        body.push_str(&text::paragraph(line)?);
        if body.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    if let Some(source) = source {
        let old = match &source.value.kind {
            ReferenceKind::Footnote(n) | ReferenceKind::Endnote(n) => n,
            _ => return Err(Error::Unrepresentable),
        };
        let node = source.node;
        let mut edits = Edits::default();
        if node.attribute((TEXT, "note-class")) != Some(tag) {
            edits.replace(
                node.attribute_node((TEXT, "note-class"))
                    .ok_or(Error::Unsupported)?
                    .range_value(),
                tag.to_owned(),
            );
        }
        if old.citation != note.citation {
            let mark = node
                .children()
                .find(|n| n.has_tag_name((TEXT, "note-citation")))
                .ok_or(Error::Unsupported)?;
            edits.replace(mark.range(), citation);
        }
        if old.body != note.body {
            let content = node
                .children()
                .find(|n| n.has_tag_name((TEXT, "note-body")))
                .ok_or(Error::Unsupported)?;
            let count = content.children().filter(Node::is_element).count();
            if count == note.body.split('\n').count() {
                for (paragraph, line) in content
                    .children()
                    .filter(Node::is_element)
                    .zip(note.body.split('\n'))
                {
                    if text::read(paragraph, MAX_EXPANDED_BYTES)? != line {
                        text::set(paragraph, line, &mut edits)?;
                    }
                }
            } else {
                if content
                    .children()
                    .filter(Node::is_element)
                    .any(|n| n.attributes().len() != 0 || !n.children().all(text::plain))
                {
                    return Err(Error::Unrepresentable);
                }
                edits.set_inner(content, body)?;
            }
        }
        return edits.apply_node(node);
    }
    Ok(format!(
        r#"<text:note xmlns:text="{TEXT}" text:note-class="{tag}">{citation}<text:note-body>{body}</text:note-body></text:note>"#
    ))
}

fn bookmark(name: &str, point: bool, source: Option<&Source<'_, '_>>) -> Result<(String, String)> {
    let mut tag = "bookmark";
    if let Some(source) = source {
        if source.node.tag_name().name().starts_with("reference-mark") {
            tag = "reference-mark";
        }
        if source.value.bytes.is_empty() == point {
            let mut start = change(source.node, (TEXT, "name"), name)?;
            let end = source
                .end
                .map(|n| change(n, (TEXT, "name"), name))
                .transpose()?
                .unwrap_or_default();
            if point {
                start.push_str(&end);
                return Ok((start, String::new()));
            }
            return Ok((start, end));
        }
        if source.node.attributes().len() != 1 {
            return Err(Error::Unrepresentable);
        }
    }
    let name = escape(name)?;
    let mark =
        |suffix: &str| format!(r#"<text:{tag}{suffix} xmlns:text="{TEXT}" text:name="{name}"/>"#);
    Ok(if point {
        (mark(""), String::new())
    } else {
        (mark("-start"), mark("-end"))
    })
}

fn link(target: &str, source: Option<&Source<'_, '_>>) -> Result<(String, String)> {
    if let Some(source) = source {
        let node = source.node;
        let first = node.first_child().ok_or(Error::Unsupported)?;
        let mut start =
            node.document().input_text()[node.range().start..first.range().start].to_owned();
        let attr = node
            .attribute_node((XLINK, "href"))
            .ok_or(Error::Unsupported)?;
        if attr.value() != target {
            let value = attr.range_value();
            start.replace_range(
                value.start - node.range().start..value.end - node.range().start,
                &escape(target)?,
            );
        }
        let end = node.last_child().ok_or(Error::Unsupported)?.range().end;
        return Ok((
            start,
            node.document().input_text()[end..node.range().end].to_owned(),
        ));
    }
    Ok((
        format!(
            r#"<text:a xmlns:text="{TEXT}" xmlns:xlink="{XLINK}" xlink:type="simple" xlink:href="{}">"#,
            escape(target)?
        ),
        "</text:a>".to_owned(),
    ))
}

fn same_type(a: &ReferenceKind, b: &ReferenceKind) -> bool {
    use ReferenceKind::{Endnote, Footnote};
    std::mem::discriminant(a) == std::mem::discriminant(b)
        || matches!(
            (a, b),
            (Footnote(_), Endnote(_)) | (Endnote(_), Footnote(_))
        )
}

fn content(
    old: &str,
    new: &str,
    refs: &[TextReference],
    source: &[Source<'_, '_>],
    fields: &mut field::Catalog<'_, '_>,
    declare: bool,
) -> Result<String> {
    let mut output = Markup::default();
    let mut sequence_ref = None;
    let mut pos = 0;
    for (index, entry) in refs.iter().enumerate() {
        while pos < source.len()
            && source.len() - pos > refs.len() - index
            && !same_type(&source[pos].value.kind, &entry.kind)
        {
            pos += 1;
        }
        let original = source
            .get(pos)
            .filter(|m| same_type(&m.value.kind, &entry.kind));
        if original.is_some() {
            pos += 1;
        }
        let bytes = &entry.bytes;
        let (start, end) = match &entry.kind {
            ReferenceKind::Bookmark(name) => {
                if original.is_some_and(|s| s.node.has_tag_name((TEXT, "sequence"))) {
                    if !refs.get(index+1).is_some_and(|next|next.bytes==*bytes && matches!(&next.kind,ReferenceKind::Field(v) if matches!(v.code(),Some(FieldCode::Sequence{..})))){
                        return Err(Error::Unrepresentable);
                    }
                    sequence_ref = Some(name.as_str());
                    continue;
                }
                bookmark(name, bytes.is_empty(), original)?
            }
            ReferenceKind::Hyperlink(target) => link(target, original)?,
            ReferenceKind::IndexEntry(value) => {
                let mark = if let Some(s) = original {
                    change(s.node, (TEXT, "string-value"), value)?
                } else {
                    format!(
                        r#"<text:alphabetical-index-mark xmlns:text="{TEXT}" text:string-value="{}"/>"#,
                        escape(value)?
                    )
                };
                (mark, String::new())
            }
            ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) => {
                let tag = if matches!(&entry.kind, ReferenceKind::Footnote(_)) {
                    "footnote"
                } else {
                    "endnote"
                };
                (note_xml(tag, note, original)?, String::new())
            }
            ReferenceKind::Kept(_) => return Err(Error::Unrepresentable),
            ReferenceKind::Field(field) => {
                let cache = new.get(bytes.clone()).ok_or(Error::Unrepresentable)?;
                let key = sequence_ref.take();
                let xml = if let Some(s) = original
                    && let ReferenceKind::Field(before) = &s.value.kind
                    && before.code() == field.code()
                    && (!s.node.has_tag_name((TEXT, "sequence"))
                        || key == s.node.attribute((TEXT, "ref-name")))
                {
                    let mut edits = Edits::default();
                    field::patch(
                        s.node,
                        before,
                        field,
                        old.get(s.value.bytes.clone()),
                        cache,
                        &mut edits,
                    )?;
                    edits.apply_node(s.node)?
                } else {
                    fields.render(field, cache, key)?
                };
                output.add(bytes.start, false, output.events.len(), bytes.end, xml)?;
                continue;
            }
        };
        output.pair(bytes, start, end)?;
    }
    output.render(new, declare)
}

fn patch_attr(
    node: Node<'_, '_>,
    name: (&str, &str),
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    let attr = node.attribute_node(name).ok_or(Error::Unrepresentable)?;
    if attr.value() != value {
        edits.replace(attr.range_value(), escape(value)?);
    }
    Ok(())
}

fn localized(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    refs: &[TextReference],
    source: &[Source<'_, '_>],
    fields: &mut field::Catalog<'_, '_>,
) -> Result<Option<String>> {
    let pairs = || source.iter().zip(refs);
    if source.len() != refs.len() || !pairs().all(|(s, r)| same_type(&s.value.kind, &r.kind)) {
        return Ok(None);
    }
    let mut ends = (0, 0);
    let mut caches = true;
    for (s, r) in pairs().filter(|(_, r)| matches!(r.kind, ReferenceKind::Field(_))) {
        caches &= old.get(ends.0..s.value.bytes.start) == new.get(ends.1..r.bytes.start);
        ends = (s.value.bytes.end, r.bytes.end);
    }
    caches &= old.get(ends.0..) == new.get(ends.1..);
    let mut edits = Edits::default();
    if !caches {
        let (removed, inserted) = eoc_model::text_change(old, new);
        let edge = |at: usize| {
            if at >= removed.end && (at > 0 || old.is_empty()) {
                at - removed.len() + inserted.len()
            } else if at > removed.start {
                removed.start + inserted.len()
            } else {
                at
            }
        };
        if !pairs().all(|(s, r)| {
            r.bytes == (edge(s.value.bytes.start)..edge(s.value.bytes.end))
                && (!matches!(r.kind, ReferenceKind::Field(_))
                    || (r.kind == s.value.kind
                        && old.get(s.value.bytes.clone()) == new.get(r.bytes.clone())))
        }) {
            return Ok(None);
        }
        let mut ranges = Vec::new();
        let mut cursor = 0;
        text::decode(p, old.len(), |_, _, _, bytes| {
            let span = bytes.start.min(old.len())..bytes.end.min(old.len());
            if !span.is_empty() {
                let end = edge(span.end);
                ranges.try_reserve(1).map_err(|_| Error::Limit)?;
                ranges.push((span, cursor..end));
                cursor = end;
            }
            Ok(())
        })?;
        if cursor != new.len() {
            return Ok(None);
        }
        runs::write(p, old, new, &ranges, &mut edits)?;
    } else if old == new && pairs().any(|(s, r)| s.value.bytes != r.bytes) {
        return Ok(None);
    }
    for (s, r) in pairs() {
        if let ReferenceKind::Field(field) = &r.kind {
            if caches {
                let value = new.get(r.bytes.clone()).ok_or(Error::Unrepresentable)?;
                if s.node.has_tag_name((TEXT, "database-display")) {
                    database::patch(
                        s.node,
                        field,
                        old.get(s.value.bytes.clone()),
                        value,
                        &mut edits,
                    )?;
                } else if let ReferenceKind::Field(before) = &s.value.kind
                    && before.code() == field.code()
                {
                    field::patch(
                        s.node,
                        before,
                        field,
                        old.get(s.value.bytes.clone()),
                        value,
                        &mut edits,
                    )?;
                } else {
                    if s.node.has_tag_name((TEXT, "sequence"))
                        && s.node.has_attribute((TEXT, "ref-name"))
                    {
                        return Ok(None);
                    }
                    edits.replace(s.node.range(), fields.render(field, value, None)?);
                }
            }
            continue;
        }
        if s.value.kind == r.kind {
            continue;
        }
        match &r.kind {
            ReferenceKind::Bookmark(name) => {
                let attr = if s.node.has_tag_name((TEXT, "sequence")) {
                    "ref-name"
                } else {
                    "name"
                };
                patch_attr(s.node, (TEXT, attr), name, &mut edits)?;
                if let Some(end) = s.end {
                    patch_attr(end, (TEXT, "name"), name, &mut edits)?;
                }
            }
            ReferenceKind::Kept(_) => return Err(Error::Unrepresentable),
            ReferenceKind::Hyperlink(href) => {
                patch_attr(s.node, (XLINK, "href"), href, &mut edits)?
            }
            ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) => {
                let tag = if matches!(&r.kind, ReferenceKind::Footnote(_)) {
                    "footnote"
                } else {
                    "endnote"
                };
                edits.replace(s.node.range(), note_xml(tag, note, Some(s))?);
            }
            ReferenceKind::IndexEntry(value) => {
                patch_attr(s.node, (TEXT, "string-value"), value, &mut edits)?
            }
            ReferenceKind::Field(_) => return Err(Error::Unrepresentable),
        }
    }
    edits.apply_node(p).map(Some)
}

fn container<'a, 'i>(mut p: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    while let Some(child) = p.first_child()
        && child.has_tag_name((TEXT, "span"))
        && child.next_sibling().is_none()
    {
        p = child;
    }
    if p.descendants().skip(1).any(|n| {
        n.has_tag_name((TEXT, "span"))
            && !n
                .ancestors()
                .take_while(|&a| a != p)
                .any(|a| a.has_tag_name((TEXT, "note")))
    }) {
        return Err(Error::Unrepresentable);
    }
    Ok(p)
}

pub(super) fn paragraph(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    refs: &[TextReference],
    mapped: Option<&[runs::Span]>,
    fields: &mut field::Catalog<'_, '_>,
    budget: &mut usize,
) -> Result<String> {
    let mut field_end = 0;
    for reference in refs
        .iter()
        .filter(|r| matches!(r.kind, ReferenceKind::Field(_)))
    {
        if reference.bytes.start < field_end {
            return Err(Error::Unrepresentable);
        }
        field_end = reference.bytes.end;
    }
    let source = read::scan(p, old, budget)?;
    if let Some(xml) = place::write(p, old, new, refs, &source)? {
        return Ok(xml);
    }
    if let Some(xml) = localized(p, old, new, refs, &source, fields)? {
        return Ok(xml);
    }
    if source
        .iter()
        .any(|s| s.node.has_tag_name((TEXT, "database-display")))
    {
        return database::write(p, old, new, refs, &source, mapped);
    }
    let mut edits = Edits::default();
    let target = container(p)?;
    let xml = content(
        old,
        new,
        refs,
        &source,
        fields,
        target.lookup_namespace_uri(Some("text")) != Some(TEXT),
    )?;
    edits.set_inner(target, xml)?;
    edits.apply_node(p)
}
