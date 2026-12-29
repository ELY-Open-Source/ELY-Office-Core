use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Model, Object, ObjectId};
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
    let doc = xml::parse(book.xml(book.main)?)?;
    let body = body(doc.root_element(), book.class)?;
    let w = book.class.word();
    let mut total = 0;
    for p in body.children().filter(|n| n.has_tag_name((w, "p"))) {
        if range.contains(&total) {
            book.load_images(book.main, p)?;
            let text = collect(p, w)?.text;
            *remaining = remaining
                .checked_sub(text.len() + size_of::<Object>())
                .ok_or(Error::Limit)?;
            model.insert(Object::Paragraph(text))?;
        }
        total += 1;
    }
    Ok(total)
}

pub(crate) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let original = book.xml(book.main)?;
    let updated = encode(original, book.class, before, after)?;
    if updated != original {
        out.set(book.main, updated)?;
    }
    Ok(())
}

fn body<'a, 'input>(root: Node<'a, 'input>, class: Conformance) -> Result<Node<'a, 'input>> {
    let w = class.word();
    if !root.has_tag_name((w, "document"))
        || root
            .attribute((w, "conformance"))
            .is_some_and(|c| c != class.as_str())
    {
        return Err(Error::InvalidPackage);
    }
    let mut bodies = root
        .children()
        .filter(|node| node.has_tag_name((w, "body")));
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

fn collect<'a, 'input>(p: Node<'a, 'input>, w: &str) -> Result<Paragraph<'a, 'input>> {
    let mut paragraph = Paragraph::default();
    for run in p.descendants().filter(|n| n.has_tag_name((w, "r"))) {
        let visible = run.ancestors().skip(1).take_while(|n| *n != p).all(|n| {
            n.tag_name().namespace() == Some(w)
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
        });
        if !visible {
            continue;
        }
        for node in run
            .children()
            .filter(|n| n.tag_name().namespace() == Some(w))
        {
            let start = paragraph.text.len();
            match node.tag_name().name() {
                "t" => {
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

fn prefix(parent: Node<'_, '_>, w: &str) -> Result<String> {
    if parent.lookup_namespace_uri(None) == Some(w) {
        Ok(String::new())
    } else {
        let name = parent.lookup_prefix(w).ok_or(Error::InvalidPackage)?;
        Ok(format!("{name}:"))
    }
}

fn content(prefix: &str, text: &str) -> Result<String> {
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

fn new_paragraphs(prefix: &str, model: &Model, ids: &[ObjectId]) -> Result<String> {
    let mut result = String::new();
    for &id in ids {
        let text = model_text(model, id)?;
        if text.is_empty() {
            result.push_str(&format!("<{prefix}p/>"));
        } else {
            let inner = content(prefix, text)?;
            result.push_str(&format!(
                "<{prefix}p><{prefix}r>{inner}</{prefix}r></{prefix}p>"
            ));
        }
        if result.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(result)
}

fn whitespace(node: Node<'_, '_>) -> bool {
    node.is_text() && node.text().is_some_and(|s| s.chars().all(xml_space))
}

fn simple_content(node: Node<'_, '_>, w: &str) -> bool {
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
            && node.attributes().len() == 0)
}

fn simple_run(node: Node<'_, '_>, w: &str) -> bool {
    whitespace(node)
        || (node.has_tag_name((w, "r"))
            && node.attributes().len() == 0
            && node.children().all(|n| simple_content(n, w)))
}

fn fill_empty(p: Node<'_, '_>, w: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let mut run = None;
    for node in p
        .children()
        .filter(|n| n.is_element() && !n.has_tag_name((w, "pPr")))
    {
        if run.is_some()
            || !node.has_tag_name((w, "r"))
            || node
                .children()
                .any(|n| n.is_element() && !n.has_tag_name((w, "rPr")))
        {
            return Err(Error::Unrepresentable);
        }
        run = Some(node);
    }
    if let Some(r) = run {
        edits.append(r, content(&prefix(r, w)?, value)?)
    } else {
        let name = prefix(p, w)?;
        let inner = content(&name, value)?;
        edits.append(p, format!("<{name}r>{inner}</{name}r>"))
    }
}

fn set_text(node: Node<'_, '_>, w: &str, value: &str, edits: &mut Edits) -> Result<()> {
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

fn changed<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let start = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    let suffix = old[start..]
        .chars()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum::<usize>();
    (start..old.len() - suffix, &new[start..new.len() - suffix])
}

fn update(p: Node<'_, '_>, w: &str, old: &str, new: &str, edits: &mut Edits) -> Result<()> {
    let Paragraph { text, segments } = collect(p, w)?;
    if text != old {
        return Err(Error::InvalidPackage);
    }
    if p.descendants().any(|n| n.has_tag_name((w, "fldChar"))) {
        return Err(Error::Unrepresentable);
    }
    if segments.is_empty() {
        return fill_empty(p, w, new, edits);
    }
    let (range, inserted) = changed(old, new);
    let (first, last) = if range.is_empty() {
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
    let run = start.node.parent_element().ok_or(Error::InvalidXml)?;
    if run.parent_element() != Some(p) {
        return Err(Error::Unrepresentable);
    }
    if first != last {
        let safe = if end.node.parent_element() == Some(run) {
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

fn encode(source: &str, class: Conformance, before: &Model, after: &Model) -> Result<String> {
    let doc = xml::parse(source)?;
    let body = body(doc.root_element(), class)?;
    let w = class.word();
    let name = prefix(body, w)?;
    let mut edits = Edits::default();
    let mut ids = before.order().iter();
    let order = after.order();
    let positions: BTreeMap<_, _> = order.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut cursor = 0;
    for p in body.children().filter(|n| n.has_tag_name((w, "p"))) {
        let &id = ids.next().ok_or(Error::InvalidPackage)?;
        let Some(&index) = positions.get(&id) else {
            if p.attributes().len() != 0 || !p.children().all(|n| simple_run(n, w)) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(p.range(), String::new());
            continue;
        };
        let inserted = order.get(cursor..index).ok_or(Error::Unrepresentable)?;
        if !inserted.is_empty() {
            let at = p.range().start;
            edits.replace(at..at, new_paragraphs(&name, after, inserted)?);
        }
        cursor = index + 1;
        let old = model_text(before, id)?;
        let new = model_text(after, id)?;
        if new != old {
            update(p, w, old, new, &mut edits)?;
        }
    }
    if ids.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    if cursor < order.len() {
        let tail = new_paragraphs(&name, after, &order[cursor..])?;
        if let Some(section) = body.children().find(|n| n.has_tag_name((w, "sectPr"))) {
            let at = section.range().start;
            edits.replace(at..at, tail);
        } else {
            edits.append(body, tail)?;
        }
    }
    edits.apply(source)
}

#[cfg(test)]
mod tests {
    use eoc_model::{Document, ModelError, Transaction};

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
        encode(source, class, before.model(), after.model())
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
            check(&source, class, &[&format!("{OLD}\t{OLD}"), ""])?;
            let result = rewrite(&source, class, |tx, ids| {
                tx.replace(ids[0], Object::Paragraph(format!("{OLD}\t{NEW}")))
            })?;
            assert_eq!(
                result,
                source.replace(&format!("'>'>{OLD}"), &format!("'>'>{NEW}"))
            );
            check(&result, class, &[&format!("{OLD}\t{NEW}"), ""])?;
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
            assert_eq!(result, Err(Error::Unrepresentable));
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
}
