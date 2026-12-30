//! OpenDocument 1.4 Part 3 §§16.9, 19.411, 20.124, 20.231–236.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use eoc_model::{Diagnostic, DiagnosticKind, Location, Model, SlideId};
use roxmltree::Node;

use super::super::design::styles::{Scope, Styles};
use super::{CONTENT, DRAW, PRESENTATION, issues};
use crate::{
    Error, Parts, Result,
    odf::{OFFICE, STYLE, STYLES},
};

// Keep the originating shape separate from its resource, which may be shared by different layers.
type Hit<'a, 'i> = (Node<'a, 'i>, Node<'a, 'i>, DiagnosticKind);

pub(in crate::odf::slides) struct Inherited<'a, 'i> {
    styles: Styles<'a, 'i>,
    masters: BTreeMap<&'a str, Node<'a, 'i>>,
    fills: BTreeMap<&'a str, Option<Node<'a, 'i>>>,
    layers: BTreeSet<&'a str>,
    cached: BTreeMap<&'a str, Vec<Hit<'a, 'i>>>,
    budget: usize,
}

fn hidden_layers<'a>(set: Node<'a, '_>) -> BTreeSet<&'a str> {
    set.children()
        .filter(|n| {
            n.has_tag_name((DRAW, "layer"))
                && matches!(n.attribute((DRAW, "display")), Some("none" | "printer"))
        })
        .filter_map(|n| n.attribute((DRAW, "name")))
        .collect()
}

fn enabled(properties: &[Node<'_, '_>], name: &str) -> bool {
    !matches!(
        properties
            .iter()
            .find_map(|n| n.attribute((PRESENTATION, name))),
        Some("false" | "0")
    )
}

fn visible(shape: Node<'_, '_>, layers: &BTreeSet<&str>, properties: &[Node<'_, '_>]) -> bool {
    for n in shape
        .ancestors()
        .filter(|n| n.tag_name().namespace() == Some(DRAW))
    {
        if n.attribute((DRAW, "layer"))
            .is_some_and(|layer| layers.contains(layer))
        {
            return false;
        }
        let flag = match n.attribute((PRESENTATION, "class")) {
            Some("header") => "display-header",
            Some("footer") => "display-footer",
            Some("date-time") => "display-date-time",
            Some("page-number") => "display-page-number",
            _ => continue,
        };
        if !enabled(properties, flag) {
            return false;
        }
    }
    true
}

fn static_content(node: Node<'_, '_>) -> bool {
    !node.ancestors().any(|n| {
        n.has_tag_name((PRESENTATION, "notes"))
            || n.has_tag_name((PRESENTATION, "placeholder"))
            || n.has_tag_name((OFFICE, "annotation"))
            || matches!(
                n.attribute((PRESENTATION, "placeholder")),
                Some("1" | "true")
            )
            || matches!(n.attribute((DRAW, "display")), Some("none" | "printer"))
    })
}

impl<'a, 'i> Inherited<'a, 'i> {
    pub(in crate::odf::slides) fn new(root: Node<'a, 'i>, sheet: Option<Node<'a, 'i>>) -> Self {
        let mut masters = BTreeMap::new();
        let mut layers = BTreeSet::new();
        let mut fills = BTreeMap::new();
        for group in sheet.into_iter().chain([root]).flat_map(|n| n.children()) {
            if group.has_tag_name((OFFICE, "master-styles")) {
                for item in group.children() {
                    if item.has_tag_name((STYLE, "master-page"))
                        && let Some(name) = item.attribute((STYLE, "name"))
                    {
                        masters.insert(name, item);
                    } else if item.has_tag_name((DRAW, "layer-set")) {
                        layers = hidden_layers(item);
                    }
                }
            } else if group.has_tag_name((OFFICE, "styles"))
                || group.has_tag_name((OFFICE, "automatic-styles"))
            {
                for image in group
                    .children()
                    .filter(|n| n.has_tag_name((DRAW, "fill-image")))
                {
                    if let Some(name) = image.attribute((DRAW, "name")) {
                        fills
                            .entry(name)
                            .and_modify(|v| *v = None)
                            .or_insert(Some(image));
                    }
                }
            }
        }
        Self {
            styles: Styles::new(root, sheet),
            masters,
            fills,
            layers,
            cached: BTreeMap::new(),
            budget: crate::MAX_EXPANDED_BYTES,
        }
    }

    fn properties(
        &self,
        node: Node<'a, 'i>,
        scope: Scope,
        page: bool,
    ) -> Result<Vec<Node<'a, 'i>>> {
        let (family, name, tag) = if page {
            (
                "drawing-page",
                node.attribute((DRAW, "style-name")),
                "drawing-page-properties",
            )
        } else if let Some(key) = node.attribute((PRESENTATION, "style-name")) {
            ("presentation", Some(key), "graphic-properties")
        } else {
            (
                "graphic",
                node.attribute((DRAW, "style-name")),
                "graphic-properties",
            )
        };
        let Some(key) = name else {
            return Ok(Vec::new());
        };
        let chain = match self.styles.chain(scope, family, key, None) {
            Ok(chain) => chain,
            Err(Error::Unsupported) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        Ok(chain
            .into_iter()
            .rev()
            .filter_map(|s| s.children().find(|n| n.has_tag_name((STYLE, tag))))
            .collect())
    }

    fn background(
        &self,
        properties: &[Node<'a, 'i>],
    ) -> Option<(Node<'a, 'i>, Option<DiagnosticKind>)> {
        for &p in properties {
            if let Some(kind) = p.attribute((DRAW, "fill")) {
                if kind != "bitmap" {
                    return None;
                }
                let name = properties
                    .iter()
                    .find_map(|n| n.attribute((DRAW, "fill-image-name")));
                return Some(
                    match name.and_then(|key| self.fills.get(key)).copied().flatten() {
                        Some(image) => (image, None),
                        None => (p, Some(DiagnosticKind::BrokenLink)),
                    },
                );
            }
            if let Some(image) = p
                .children()
                .find(|n| n.has_tag_name((STYLE, "background-image")))
            {
                return Some((image, None));
            }
        }
        None
    }

    fn collect(
        &self,
        master: Node<'a, 'i>,
        targets: &BTreeSet<&str>,
        parts: &Parts,
    ) -> Result<Vec<Hit<'a, 'i>>> {
        let mut hits = Vec::new();
        let mut add = |shape, source, forced: Option<DiagnosticKind>| -> Result<()> {
            let found = if forced.is_some() {
                [forced, None]
            } else {
                issues(source, targets, parts)?
            };
            for kind in found.into_iter().flatten() {
                if hits.len() >= self.budget / size_of::<Hit<'_, '_>>() {
                    return Err(Error::Limit);
                }
                hits.push((shape, source, kind));
            }
            Ok(())
        };
        for node in master.descendants().skip(1).filter(Node::is_element) {
            if !static_content(node) {
                continue;
            }
            if node.has_tag_name((DRAW, "a")) {
                for shape in node
                    .children()
                    .filter(|n| n.tag_name().namespace() == Some(DRAW) && static_content(*n))
                {
                    add(shape, node, None)?;
                }
            } else {
                add(node, node, None)?;
            }
            if node.tag_name().namespace() == Some(DRAW)
                && (node.has_attribute((DRAW, "style-name"))
                    || node.has_attribute((PRESENTATION, "style-name")))
            {
                let props = self.properties(node, Scope::Sheet, false)?;
                if let Some((fill, forced)) = self.background(&props) {
                    add(node, fill, forced)?;
                }
            }
        }
        Ok(hits)
    }

    pub(in crate::odf::slides) fn report(
        &mut self,
        page: Node<'a, 'i>,
        slide: SlideId,
        targets: &BTreeSet<&str>,
        parts: &Parts,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let mut reported = HashSet::new();
        let mut report = |source: Node<'a, 'i>, kind: DiagnosticKind| -> Result<()> {
            let part = if source.document().root_element() == page.document().root_element() {
                CONTENT
            } else {
                STYLES
            };
            let bytes = source.range();
            if reported.insert((part, bytes.start, kind)) {
                *remaining = remaining
                    .checked_sub(size_of::<Diagnostic>())
                    .ok_or(Error::Limit)?;
                model.report_slide(
                    slide,
                    kind,
                    Location::Source {
                        part: part.into(),
                        bytes,
                        object: None,
                    },
                )?;
            }
            Ok(())
        };
        let mut props = self.properties(page, Scope::Content, true)?;
        let local = props.len();
        let master = page
            .attribute((DRAW, "master-page-name"))
            .and_then(|name| self.masters.get_key_value(name));
        if let Some((_, &master)) = master {
            props.extend(self.properties(master, Scope::Sheet, true)?);
        }
        if let Ok(defaults) = self.styles.chain(Scope::Common, "drawing-page", "", None) {
            props.extend(defaults.into_iter().rev().filter_map(|style| {
                style
                    .children()
                    .find(|n| n.has_tag_name((STYLE, "drawing-page-properties")))
            }));
        }
        let backgrounds = if enabled(&props, "background-visible") {
            &props[..]
        } else {
            &props[..local]
        };
        if let Some((image, forced)) = self.background(backgrounds) {
            let found = if forced.is_some() {
                [forced, None]
            } else {
                issues(image, targets, parts)?
            };
            for kind in found.into_iter().flatten() {
                report(image, kind)?;
            }
        }
        if let Some(sound) = props.iter().find_map(|p| {
            p.children()
                .find(|n| n.has_tag_name((PRESENTATION, "sound")))
        }) {
            for kind in issues(sound, targets, parts)?.into_iter().flatten() {
                report(sound, kind)?;
            }
        }
        let Some((&name, &master)) = master else {
            return Ok(());
        };
        if !enabled(&props, "background-objects-visible") {
            return Ok(());
        }
        if !self.cached.contains_key(name) {
            let hits = self.collect(master, targets, parts)?;
            self.budget -= hits.len() * size_of::<Hit<'_, '_>>();
            self.cached.insert(name, hits);
        }
        let local = page
            .children()
            .find(|n| n.has_tag_name((DRAW, "layer-set")))
            .map(hidden_layers);
        let layers = local.as_ref().unwrap_or(&self.layers);
        for &(shape, source, kind) in &self.cached[name] {
            if visible(shape, layers, &props) {
                report(source, kind)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DocumentApp, OdfVersion, Package,
        odf::{self, XLINK},
    };
    use DiagnosticKind::{BrokenLink, ExternalReference, InvalidAction};

    const PROFILES: [OdfVersion; 4] = [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ];
    const IMAGE: &str = r#"<d:image x:href="https://example.invalid/1"/>"#;
    const MISSING: &str = r##"<p:event-listener p:action="show" x:href="#EOC"/>"##;
    const ACTION: &str = r#"<p:event-listener p:action="show"/>"#;
    const BITMAP: &str = r#"<d:fill-image d:name="A" x:href="https://example.invalid/2"/>"#;
    const FILL: &str = r#"<d:fill-image d:name="B" x:href="Pictures/1.png"/>"#;
    const SOUND: &str = r#"<p:sound x:href="https://example.invalid/3"/>"#;

    fn sample(profile: OdfVersion) -> Result<Parts> {
        let mut parts = odf::blank(DocumentApp::Show, profile)?;
        let ns = format!(r#"xmlns:d="{DRAW}" xmlns:p="{PRESENTATION}" xmlns:x="{XLINK}""#);
        let common = format!(
            r#"<office:styles>
{BITMAP}{FILL}<d:fill-image d:name="C" x:href="https://example.invalid/4"/>
<style:style style:family="drawing-page" style:name="M"><style:drawing-page-properties d:fill="bitmap" d:fill-image-name="A"/></style:style>
<style:style style:family="drawing-page" style:name="N"><style:drawing-page-properties p:background-objects-visible="false"/></style:style>
<style:style style:family="graphic" style:name="G"><style:graphic-properties d:fill="bitmap" d:fill-image-name="B"/></style:style>
</office:styles><office:automatic-styles>
<style:style style:family="drawing-page" style:name="M1" style:parent-style-name="M"/>"#
        );
        let master = format!(
            r##"<d:layer-set><d:layer d:name="H" d:display="none"/><d:layer d:name="L"/></d:layer-set>
<style:master-page style:name="Default" style:page-layout-name="pm1" d:style-name="M1">
<d:g d:layer="L"><d:frame>{IMAGE}</d:frame><d:rect><office:event-listeners>{MISSING}<p:event-listener p:action="show" x:href="content.xml#1"/></office:event-listeners></d:rect></d:g>
<d:frame p:class="footer"><office:event-listeners>{ACTION}</office:event-listeners></d:frame>
<d:rect d:style-name="G"/><d:rect d:style-name="G"/>
<d:frame d:layer="H"><d:image x:href="https://example.invalid/5"/></d:frame>
<d:a x:href="https://example.invalid/6"><d:frame p:placeholder="true"><d:image x:href="https://example.invalid/7"/></d:frame></d:a>
<p:notes><d:frame><d:image x:href="https://example.invalid/8"/></d:frame></p:notes>
</style:master-page>
<style:master-page style:name="X" style:page-layout-name="pm1"><d:frame><d:image x:href="https://example.invalid/9"/></d:frame></style:master-page>"##
        );
        let styles = parts
            .text(STYLES)?
            .replace(
                "<office:document-styles ",
                &format!("<office:document-styles {ns} "),
            )
            .replace("<office:automatic-styles>", &common)
            .replace(
                r#"<style:master-page style:name="Default" style:page-layout-name="pm1"/>"#,
                &master,
            );
        parts.set(STYLES, styles)?;
        let local = format!(
            r##"<office:automatic-styles {ns} xmlns:style="{STYLE}">
<style:style style:name="A1" style:family="drawing-page" style:parent-style-name="N"/>
<style:style style:name="A2" style:family="drawing-page"><style:drawing-page-properties p:background-visible="false" p:display-footer="false"/></style:style>
<style:style style:name="A3" style:family="drawing-page" style:parent-style-name="N"><style:drawing-page-properties d:fill="solid" d:fill-color="#ffffff">{SOUND}</style:drawing-page-properties></style:style>
</office:automatic-styles><office:body>"##
        );
        let pages = r#"<draw:page draw:name="1" draw:master-page-name="Default"/>
<draw:page draw:name="2" draw:style-name="A1" draw:master-page-name="Default"/>
<draw:page draw:name="3" draw:style-name="A2" draw:master-page-name="Default"><draw:layer-set><draw:layer draw:name="L" draw:display="none"/><draw:layer draw:name="H" draw:display="none"/></draw:layer-set></draw:page>
<draw:page draw:name="4" draw:style-name="A3" draw:master-page-name="Default"/>"#;
        let source = parts
            .text(CONTENT)?
            .replace("<office:body>", &local)
            .replace(crate::odf::slides::blank(), pages);
        parts.set(CONTENT, source)?;
        Ok(parts)
    }

    fn verify(model: &Model, parts: &Parts) -> Result<()> {
        let mut found = model
            .diagnostics()
            .filter(|d| matches!(d.kind, ExternalReference | InvalidAction | BrokenLink))
            .collect::<Vec<_>>();
        let expected = [
            (STYLES, IMAGE, ExternalReference, 0usize),
            (STYLES, MISSING, BrokenLink, 0),
            (STYLES, ACTION, InvalidAction, 0),
            (STYLES, FILL, BrokenLink, 0),
            (STYLES, BITMAP, ExternalReference, 0),
            (STYLES, BITMAP, ExternalReference, 1),
            (STYLES, FILL, BrokenLink, 2),
            (CONTENT, SOUND, ExternalReference, 3),
        ];
        for (part, fragment, kind, i) in expected {
            let Some(&page) = model.slides().get(i) else {
                continue;
            };
            let at = parts.text(part)?.find(fragment).ok_or(Error::InvalidXml)?;
            let loc = Location::Source {
                part: part.into(),
                bytes: at..at + fragment.len(),
                object: None,
            };
            let Some(pos) = found
                .iter()
                .position(|d| d.source_slide == Some(page) && d.kind == kind && d.location == loc)
            else {
                panic!("part={part} index={i} kind={kind:?} offset={at} found={found:?}")
            };
            assert!(!found.swap_remove(pos).blocks_save);
        }
        assert!(found.is_empty(), "{found:?}");
        Ok(())
    }

    #[test]
    fn each_slide_inherits_only_visible_resources_and_actions_of_its_own_master() -> Result<()> {
        for profile in PROFILES {
            let parts = sample(profile)?;
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            let snapshot = doc.snapshot()?;
            assert_eq!(snapshot.model().slides().len(), 4);
            verify(snapshot.model(), &parts)?;
            let next = doc.edit(snapshot.version(), |tx| {
                tx.set_slide_notes(snapshot.model().slides()[0], "EOC".into())
            })?;
            let bytes = pkg.encode(&next)?;
            assert_eq!(Parts::read(&bytes)?.text(STYLES)?, parts.text(STYLES)?);
            let reopened = Package::open(&bytes)?.1.snapshot()?;
            verify(reopened.model(), &Parts::read(&bytes)?)?;
        }
        Ok(())
    }

    #[test]
    fn loading_later_pages_preserves_source_part_ranges_and_slide_ownership() -> Result<()> {
        let parts = sample(OdfVersion::V1_4)?;
        let (mut pkg, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        verify(doc.snapshot()?.model(), &parts)?;
        for count in 2..=4 {
            let batch = pkg.prepare_load(1)?.ok_or(Error::InvalidPackage)?;
            pkg.publish_load(&doc, batch)?;
            let snapshot = doc.snapshot()?;
            assert_eq!(snapshot.model().slides().len(), count);
            verify(snapshot.model(), &parts)?;
        }
        Ok(())
    }
}
