use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Location, Model, Object, ObjectId};
use roxmltree::Node;

use super::{CONTENT, DRAW, OFFICE, SVG, TABLE, TEXT, text};
use crate::xml::Edits;
use crate::{Error, Result};

fn blocks<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    body.descendants().skip(1).filter(move |n| {
        n.is_element()
            && n.ancestors()
                .skip(1)
                .take_while(|a| *a != body)
                .all(|a| a.has_tag_name((TEXT, "section")))
    })
}

fn is_paragraph(node: Node<'_, '_>) -> bool {
    node.has_tag_name((TEXT, "p")) || node.has_tag_name((TEXT, "h"))
}

pub(super) fn units<'a, 'i>(body: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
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

fn protected(p: Node<'_, '_>) -> Result<bool> {
    for section in p.ancestors().filter(|n| n.has_tag_name((TEXT, "section"))) {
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
) -> Result<()> {
    let fonts = text::Fonts::new(body.document().root_element(), styles);
    let targets = text::internal_targets(body);
    let part: Arc<str> = Arc::from(CONTENT);
    let location = |node: Node<'_, '_>, object| Location::Source {
        part: Arc::clone(&part),
        bytes: node.range(),
        object,
    };
    let mut index: usize = 0;
    for p in blocks(body) {
        if !is_paragraph(p) {
            if range.contains(&index.saturating_sub(1)) && unsupported(p) {
                model.report(DiagnosticKind::UnsupportedObject, location(p, None))?;
            }
            continue;
        }
        index += 1;
        if !range.contains(&(index - 1)) {
            continue;
        }
        let limit = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        let (value, ranges) = text::read_with_ranges(p, limit, &fonts)?;
        *remaining = limit - value.len();
        let id = model.insert(Object::Paragraph(value))?;
        for (bytes, family) in ranges {
            model.record_font(id, bytes, family)?;
        }
        if protected(p)? {
            model.report(DiagnosticKind::ProtectedRegion, location(p, Some(id)))?;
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
            } else if unsupported(node) {
                opaque = true;
                model.report(DiagnosticKind::UnsupportedObject, location(node, Some(id)))?;
            }
        }
        if !opaque && !text::editable(p) {
            model.report(DiagnosticKind::UnsupportedObject, location(p, Some(id)))?;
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

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
) -> Result<()> {
    let old: BTreeSet<_> = before.order().iter().copied().collect();
    let kept: BTreeSet<_> = after.order().iter().copied().collect();
    let mut next = after.order().iter().copied().peekable();
    let mut nodes = units(body);
    for &id in before.order() {
        let p = nodes.next().ok_or(Error::InvalidPackage)?;
        if !kept.contains(&id) {
            if p.parent_element() != Some(body)
                || !p.has_tag_name((TEXT, "p"))
                || p.attributes().len() > 0
                || !p.children().all(text::plain)
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(p.range(), String::new());
            continue;
        }
        while let Some(new_id) = next.next_if(|n| !old.contains(n)) {
            if p.parent_element() != Some(body) {
                return Err(Error::Unrepresentable);
            }
            let pos = p.range().start;
            edits.replace(pos..pos, text::paragraph(paragraph(after, new_id)?)?);
        }
        if next.next() != Some(id) {
            return Err(Error::Unrepresentable);
        }
        let value = paragraph(after, id)?;
        if paragraph(before, id)? != value {
            text::set(p, value, edits)?;
        }
    }
    if nodes.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    let mut tail = String::new();
    for id in next {
        tail.push_str(&text::paragraph(paragraph(after, id)?)?);
    }
    if !tail.is_empty() {
        edits.append(body, tail)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::odf::{self, STYLE, XLINK};
    use crate::{DocumentApp, OdfVersion, Package};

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
        assert_eq!(package.load_progress().body.total, 2);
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
        assert!(first.model().diagnostics().any(|d|d.kind==UnsupportedObject &&
            matches!(&d.location,Location::Source {object:None, bytes,..} if source[bytes.clone()].starts_with("<b:table "))));
        let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
        package.publish_load(&doc, batch)?;
        let snapshot = doc.snapshot()?;
        let id = snapshot.model().order()[1];
        assert_eq!(paragraph(snapshot.model(), id)?, "A  初2");
        let coverage = BTreeMap::from([("B".to_owned(), BTreeSet::from(['1']))]);
        let issues = snapshot.diagnostics(&coverage)?;
        assert_eq!(issues.len(), 7);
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
