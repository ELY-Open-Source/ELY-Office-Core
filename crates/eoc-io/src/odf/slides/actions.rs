use super::{CONTENT, DRAW, PRESENTATION, TEXT, animation::XML};
use crate::{
    Parts, Result,
    odf::{XLINK, image_path},
    xml::broken_fragment,
};
use eoc_model::DiagnosticKind::{self, BrokenLink, ExternalReference, InvalidAction};
use roxmltree::Node;

mod inherited;
pub(super) use inherited::Inherited;

const SCRIPT: &str = "urn:oasis:names:tc:opendocument:xmlns:script:1.0";

pub(super) fn issues(
    node: Node<'_, '_>,
    targets: &std::collections::BTreeSet<&str>,
    parts: &Parts,
) -> Result<[Option<DiagnosticKind>; 2]> {
    let listener = node.has_tag_name((PRESENTATION, "event-listener"));
    let script = node.has_tag_name((SCRIPT, "event-listener"));
    let anchor = node.has_tag_name((TEXT, "a")) || node.has_tag_name((DRAW, "a"));
    let resource = node.has_tag_name((PRESENTATION, "sound"))
        || node.has_tag_name((super::STYLE, "background-image"))
        || node.tag_name().namespace() == Some(DRAW)
            && (matches!(
                node.tag_name().name(),
                "image" | "object" | "object-ole" | "fill-image" | "floating-frame"
            ) || node.has_tag_name((DRAW, "plugin"))
                && node.parent_element().and_then(super::media::plugin) != Some(node));
    if !(listener || script || anchor || resource) {
        return Ok([None, None]);
    }
    let action = node.attribute((PRESENTATION, "action"));
    let href = node
        .attribute((XLINK, "href"))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let invalid = script
        || listener
            && match action {
                Some(
                    "none" | "previous-page" | "next-page" | "first-page" | "last-page" | "hide"
                    | "stop" | "fade-out" | "last-visited-page",
                ) => false,
                Some("show") => href.is_none(),
                Some("sound") => !node
                    .children()
                    .any(|n| n.has_tag_name((PRESENTATION, "sound"))),
                _ => true,
            };
    let link = match href {
        None if anchor || node.has_tag_name((PRESENTATION, "sound")) => Some(BrokenLink),
        None => None,
        Some(_)
            if node
                .ancestors()
                .any(|n| n.attribute((XML, "base")).is_some_and(|v| !v.is_empty())) =>
        {
            Some(ExternalReference)
        }
        Some(value)
            if let Some(("" | CONTENT | "./content.xml", fragment)) = value.split_once('#') =>
        {
            broken_fragment(fragment, targets).then_some(BrokenLink)
        }
        Some(value) if resource => {
            let path = image_path(value.trim_end_matches('/'))?;
            match path {
                Some(name)
                    if parts.contains(&name) || parts.contains(&format!("{name}/content.xml")) =>
                {
                    None
                }
                Some(_) => Some(BrokenLink),
                None => Some(ExternalReference),
            }
        }
        Some(_) => Some(ExternalReference),
    };
    Ok([link, invalid.then_some(InvalidAction)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentApp, OdfVersion, Package, odf};

    #[test]
    fn wrappers_and_listeners_retain_their_page_object_and_source_range() -> Result<()> {
        let mut parts = odf::blank(DocumentApp::Show, OdfVersion::V1_4)?;
        let frame = r#"<draw:frame svg:width="1cm" svg:height="2cm"><draw:text-box><text:p>1</text:p></draw:text-box></draw:frame>"#;
        let linked = format!(r#"<draw:a x:href="https://example.invalid/">{frame}</draw:a>"#);
        let listener = r#"<p:event-listener p:action="show"/>"#;
        let other = frame.replace(
            "<draw:text-box>",
            &format!("<office:event-listeners>{listener}</office:event-listeners><draw:text-box>"),
        );
        let internal = format!(r##"<draw:a x:href="./content.xml#Slide%201">{frame}</draw:a>"##);
        let page = format!(
            r#"<draw:page xmlns:p="{PRESENTATION}" xmlns:x="{XLINK}" draw:name="Slide 1" draw:master-page-name="Default">{linked}{other}{internal}</draw:page>"#
        );
        let source = parts.text(CONTENT)?.replace(super::super::blank(), &page);
        parts.set(CONTENT, source.clone())?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let snapshot = doc.snapshot()?;
        let m = snapshot.model();
        assert_eq!(m.order().len(), 3);
        let events = m
            .diagnostics()
            .filter(|d| matches!(d.kind, ExternalReference | InvalidAction | BrokenLink))
            .collect::<Vec<_>>();
        assert_eq!(events.len(), 2);
        for (i, (kind, fragment)) in [
            (ExternalReference, linked.as_str()),
            (InvalidAction, listener),
        ]
        .into_iter()
        .enumerate()
        {
            let start = source.find(fragment).unwrap();
            assert!(events.iter().any(|d| d.kind == kind
                && d.source_slide == Some(m.slides()[0])
                && d.location
                    == eoc_model::Location::Source {
                        part: CONTENT.into(),
                        bytes: start..start + fragment.len(),
                        object: Some(m.order()[i]),
                    }));
        }
        Ok(())
    }
}
