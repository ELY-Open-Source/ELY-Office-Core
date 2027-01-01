use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{
    CONTENT, DRAW, INDEX, MANIFEST, MIME, OFFICE, TABLE, TEXT, XLINK, inspect, manifest_entry,
    picture::Changes,
};
use crate::xml::{decode_uri, parse};
use crate::{DocumentApp, Error, Input, Parts, Result};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

fn same_manifest(before: &Parts, after: &Parts) -> Result<()> {
    if before.unchanged(after, INDEX) {
        return Ok(());
    }
    let original = before.text(INDEX)?;
    let tree = parse(original)?;
    let entry = manifest_entry(tree.root_element(), "/")?;
    let value = entry
        .attribute_node((MANIFEST, "media-type"))
        .ok_or(Error::InvalidPackage)?;
    let mut edits = crate::xml::Edits::default();
    edits.replace(value.range_value(), after.text(MIME)?.to_owned());
    if edits.apply(original)? != after.text(INDEX)? {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn anchors<'a>(root: Node<'a, '_>) -> Result<BTreeMap<&'a str, usize>> {
    let mut names = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for node in root.descendants().filter(Node::is_element) {
        let xml_id = node.attribute((XML, "id"));
        let draw_id = (!node.has_tag_name((DRAW, "glue-point")))
            .then(|| node.attribute((DRAW, "id")))
            .flatten();
        if xml_id.zip(draw_id).is_some_and(|(a, b)| a != b) {
            return Err(Error::Unrepresentable);
        }
        if let Some(id) = xml_id.or(draw_id) {
            if id.is_empty() || !ids.insert(id) {
                return Err(Error::Unrepresentable);
            }
            *names.entry(id).or_default() += 1;
        }
        let name = match (node.tag_name().namespace(), node.tag_name().name()) {
            (
                Some(TEXT),
                "section"
                | "bookmark"
                | "bookmark-start"
                | "reference-mark"
                | "reference-mark-start",
            ) => node.attribute((TEXT, "name")),
            (Some(OFFICE), "annotation") => node.attribute((OFFICE, "name")),
            (Some(TABLE), "table" | "named-expression" | "named-range") => {
                node.attribute((TABLE, "name"))
            }
            (Some(DRAW), _) => node.attribute((DRAW, "name")),
            _ => None,
        };
        if let Some(name) = name {
            *names.entry(name).or_default() += 1;
        }
    }
    Ok(names)
}

pub(super) fn verify_targets(
    root: Node<'_, '_>,
    changed: &BTreeSet<&str>,
    local: bool,
) -> Result<()> {
    for node in root.descendants().filter(Node::is_element) {
        for attr in node.attributes() {
            let value = attr.value();
            let key = match (attr.namespace(), attr.name()) {
                (Some(XLINK), "href") | (Some(RDF), "about" | "resource") => {
                    let Some((path, fragment)) = value.split_once('#') else {
                        continue;
                    };
                    if !(local && path.is_empty() || matches!(path, CONTENT | "./content.xml")) {
                        continue;
                    }
                    let mut bytes = Vec::new();
                    decode_uri(fragment, &mut bytes)?;
                    if changed.contains(std::str::from_utf8(&bytes).map_err(|_| Error::InvalidXml)?)
                    {
                        return Err(Error::Unrepresentable);
                    }
                    continue;
                }
                (Some(TEXT), "ref-name" | "continue-list" | "change-id")
                | (Some(DRAW), "copy-of" | "start-shape" | "end-shape" | "chain-next-name") => {
                    value
                }
                (Some(OFFICE), "name") if node.has_tag_name((OFFICE, "annotation-end")) => value,
                (Some(TEXT), "name")
                    if node.has_tag_name((TEXT, "bookmark-end"))
                        || node.has_tag_name((TEXT, "reference-mark-end")) =>
                {
                    value
                }
                (_, "idref" | "shape-id" | "ref" | "targetElement") => {
                    value.trim_start_matches('#')
                }
                _ => continue,
            };
            if changed.contains(key) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn preserved<'a>(root: Node<'a, '_>) -> BTreeMap<&'a str, usize> {
    let mut fixed = BTreeMap::new();
    let source = root.document().input_text();
    for n in root.descendants().filter(Node::is_element) {
        if (n.parent_element() == Some(root) && !n.has_tag_name((OFFICE, "body")))
            || matches!(
                (n.tag_name().namespace(), n.tag_name().name()),
                (
                    Some(DRAW),
                    "layer-set" | "object" | "object-ole" | "plugin" | "image"
                ) | (Some(OFFICE), "annotation" | "annotation-end")
                    | (
                        Some(TEXT),
                        "bookmark"
                            | "bookmark-start"
                            | "bookmark-end"
                            | "reference-mark"
                            | "reference-mark-start"
                            | "reference-mark-end"
                    )
            )
        {
            *fixed.entry(&source[n.range()]).or_default() += 1;
        }
        // Entries of a contents list come and go with their headings.
        let entry = n.has_tag_name((TEXT, "a"))
            && n.ancestors().any(|a| a.has_tag_name((TEXT, "index-body")));
        if let Some(href) = n.attribute((XLINK, "href"))
            && !(entry && href.starts_with('#'))
        {
            *fixed.entry(href).or_default() += 1;
        }
    }
    fixed
}

pub(super) fn check(before: &Parts, after: &Parts, app: DocumentApp) -> Result<()> {
    validate(before, after, app, None)
}

pub(super) fn pictures(
    before: &Parts,
    after: &Parts,
    app: DocumentApp,
    changes: &Changes,
) -> Result<()> {
    validate(before, after, app, Some(changes))
}

fn validate(
    before: &Parts,
    after: &Parts,
    app: DocumentApp,
    changes: Option<&Changes>,
) -> Result<()> {
    let added = match changes {
        Some(c) => c.media.len() + c.formulas.len() + c.verify_charts(before, after, app)?,
        None => 0,
    };
    if after.entries().len() != before.entries().len() + added
        || before.names().any(|name| {
            !after.contains(name)
                || (!matches!(name, MIME | INDEX | CONTENT)
                    && !before.unchanged(after, name)
                    && !changes.is_some_and(|c| c.charts.contains_key(name)))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let (input, _) = inspect(before)?;
    let (output, _) = inspect(after)?;
    let (Input::Document(format) | Input::Template(format)) = input else {
        return Err(Error::ReadOnly);
    };
    if format.app() != app || output != Input::Document(format) {
        return Err(Error::Unrepresentable);
    }
    if let Some(changes) = changes {
        for (name, formula) in &changes.formulas {
            if app != DocumentApp::Doc
                || before.contains(name)
                || !name.starts_with("Object")
                || !name.ends_with("/content.xml")
                || after.text(name)? != formula
            {
                return Err(Error::Unrepresentable);
            }
            crate::math::read_mathml(formula)?;
        }
        for (name, media) in &changes.media {
            if before.contains(name)
                || !name.starts_with("Pictures/")
                || after.bytes(name)? != media.bytes()
            {
                return Err(Error::Unrepresentable);
            }
        }
        if changes.manifest(before, after.text(MIME)?)? != after.text(INDEX)? {
            return Err(Error::Unrepresentable);
        }
    } else {
        same_manifest(before, after)?;
    }
    let left = parse(before.text(CONTENT)?)?;
    let right = parse(after.text(CONTENT)?)?;
    let mut expected = preserved(left.root_element());
    if let Some(changes) = changes {
        for (value, &delta) in &changes.delta {
            let count = expected
                .get(value.as_str())
                .copied()
                .unwrap_or(0)
                .checked_add_signed(delta)
                .ok_or(Error::Unrepresentable)?;
            if count == 0 {
                expected.remove(value.as_str());
            } else {
                expected.insert(value.as_str(), count);
            }
        }
    }
    if expected != preserved(right.root_element()) {
        return Err(Error::Unrepresentable);
    }
    let old = anchors(left.root_element())?;
    let new = anchors(right.root_element())?;
    let changed = old
        .keys()
        .chain(new.keys())
        .copied()
        .filter(|k| old.get(k) != new.get(k))
        .collect::<BTreeSet<_>>();
    if changed.is_empty() {
        return Ok(());
    }
    verify_targets(left.root_element(), &changed, true)?;
    verify_targets(right.root_element(), &changed, true)?;
    for name in before.names().filter(|name| {
        !matches!(*name, INDEX | CONTENT) && (name.ends_with(".xml") || name.ends_with(".rdf"))
    }) {
        let source = before.text(name)?;
        if source.contains("content.xml#") || source.contains("&#") {
            verify_targets(parse(source)?.root_element(), &changed, false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OdfVersion;

    #[test]
    fn structural_edit_cannot_detach_an_rdf_anchor_or_capture_a_dangling_link() -> Result<()> {
        let mut parts = super::super::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
        parts.add(
            "meta.rdf",
            format!(
                r#"<r:RDF xmlns:r="{RDF}"><r:Description r:about="./content.xml#%70"/></r:RDF>"#
            ),
        )?;
        let mut other = parts.clone();
        other.set(
            CONTENT,
            parts
                .text(CONTENT)?
                .replace("<text:p/>", r#"<text:p xml:id="p"/>"#),
        )?;
        for (a, b) in [(&parts, &other), (&other, &parts)] {
            assert_eq!(check(a, b, DocumentApp::Doc), Err(Error::Unrepresentable));
        }
        let mut edited = other.clone();
        edited.set(
            CONTENT,
            other
                .text(CONTENT)?
                .replace("<text:p ", "<text:p/><text:p "),
        )?;
        check(&other, &edited, DocumentApp::Doc)
    }

    #[test]
    fn cannot_drop_annotations_links_or_manifest_entries() -> Result<()> {
        let mut parts = super::super::blank(DocumentApp::Doc, OdfVersion::V1_3)?;
        let plain = parts.text(CONTENT)?.to_owned();
        for marker in [
            r#"<office:annotation office:name="a"/>"#.to_owned(),
            format!(r#"<text:a xmlns:x="{XLINK}" x:href="https://example.invalid/"/>"#),
            r#"<draw:object-ole/>"#.to_owned(),
        ] {
            let mut before = parts.clone();
            before.set(
                CONTENT,
                plain.replace("<text:p/>", &format!("<text:p>{marker}</text:p>")),
            )?;
            assert_eq!(
                check(&before, &parts, DocumentApp::Doc),
                Err(Error::Unrepresentable)
            );
        }
        let before = parts.clone();
        parts.set(INDEX, parts.text(INDEX)?.replace("</manifest:manifest>", r#"<manifest:file-entry manifest:full-path="x" manifest:media-type=""/><!--t--></manifest:manifest>"#))?;
        assert_eq!(
            check(&before, &parts, DocumentApp::Doc),
            Err(Error::Unrepresentable)
        );
        Ok(())
    }
}
