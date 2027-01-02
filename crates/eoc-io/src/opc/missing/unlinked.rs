//! Parts whose relationships are missing. What follows with certainty from the rest of the file is linked again.
//! Any other reference leads to a spare part, which reads like a stand-in and is never written.
use std::sync::OnceLock;

use super::*;

/// No part of a package can have this name.
const SPARE: &str = "\0missing/";
const SPARES: [(DocumentApp, &str); 12] = [
    (DocumentApp::Doc, "header"),
    (DocumentApp::Doc, "footer"),
    (DocumentApp::Doc, "image"),
    (DocumentApp::Doc, "chart"),
    (DocumentApp::Table, "worksheet"),
    (DocumentApp::Table, "drawing"),
    (DocumentApp::Table, "vmlDrawing"),
    (DocumentApp::Table, "table"),
    (DocumentApp::Table, "pivotCacheDefinition"),
    (DocumentApp::Table, "pivotCacheRecords"),
    (DocumentApp::Table, "image"),
    (DocumentApp::Table, "chart"),
];

/// The name of a spare part for a reference that leads nowhere.
pub(crate) fn spare(class: Conformance, kind: &str, id: &str) -> Option<String> {
    SPARES
        .iter()
        .any(|(_, known)| *known == kind)
        .then(|| format!("{SPARE}{}/{kind}/{id}", class.as_str()))
}

pub(crate) fn spare_bytes(name: &str) -> Option<&'static [u8]> {
    static BODIES: OnceLock<BTreeMap<String, Vec<u8>>> = OnceLock::new();
    let (key, _) = name.strip_prefix(SPARE)?.rsplit_once('/')?;
    BODIES
        .get_or_init(|| {
            let (parts, links) = (Parts::default(), Relations::new());
            let kinds = BTreeMap::new();
            let mut bodies = BTreeMap::new();
            for class in [Conformance::Transitional, Conformance::Strict] {
                for (app, kind) in SPARES {
                    let source = Source {
                        class,
                        app,
                        main: "",
                        parts: &parts,
                        links: &links,
                        kinds: &kinds,
                    };
                    let link = link(class, kind, "");
                    if let Ok(Some(body)) = source.body("", &link) {
                        bodies.insert(format!("{}/{kind}", class.as_str()), body);
                    }
                }
            }
            bodies
        })
        .get(key)
        .map(Vec::as_slice)
}

fn link(class: Conformance, kind: &str, target: &str) -> Relation {
    Relation {
        kind: format!("{}/{kind}", class.rel()),
        target: format!("/{target}"),
        external: false,
    }
}

/// The ids of a list of pages or masters in the main part of a deck, or of layouts in a master page.
fn listed(source: &Source<'_>, part: &str, element: &str) -> Result<Vec<String>> {
    let doc = parse(source.parts.text(part)?)?;
    Ok(doc
        .descendants()
        .filter(|n| n.has_tag_name((source.class.presentation(), element)))
        .filter_map(|n| n.attribute((source.class.rel(), "id")))
        .map(str::to_owned)
        .collect())
}

impl Source<'_> {
    /// Every part of a kind in the order of its number.
    fn every(&self, kind: &str) -> Vec<String> {
        self.content(&link(self.class, kind, ""))
            .and_then(|content| self.kinds.get(&content).cloned())
            .unwrap_or_default()
    }

    fn lacks(&self, part: &str) -> bool {
        !self.links.contains_key(part)
    }

    fn leads(&self, from: &str, kind_name: &str, to: &str) -> bool {
        self.links.get(from).is_some_and(|links| {
            links.values().any(|rel| {
                kind(rel, self.class) == ("", kind_name)
                    && resolve(from, &rel.target).is_ok_and(|path| path == to)
            })
        })
    }

    /// The links of each part that has lost them, as far as the other parts tell.
    pub(super) fn relinked(&self) -> Result<Relations> {
        let mut found = Relations::new();
        match self.app {
            DocumentApp::Show => self.relink_deck(&mut found)?,
            DocumentApp::Table => {
                let doc = parse(self.parts.text(self.main)?)?;
                for part in self.every("pivotTable") {
                    if !self.lacks(&part) {
                        continue;
                    }
                    let tree = parse(self.parts.text(&part)?)?;
                    let cache = tree.root_element().attribute("cacheId");
                    let target = doc
                        .descendants()
                        .find(|n| {
                            n.has_tag_name((self.class.sheet(), "pivotCache"))
                                && n.attribute("cacheId") == cache
                        })
                        .and_then(|n| n.attribute((self.class.rel(), "id")))
                        .and_then(|id| self.links.get(self.main)?.get(id))
                        .and_then(|rel| resolve(self.main, &rel.target).ok());
                    if let Some(target) = target {
                        let rel = link(self.class, "pivotCacheDefinition", &target);
                        found.insert(part, BTreeMap::from([("rId1".to_owned(), rel)]));
                    }
                }
            }
            // A document has one part of each of these kinds, so no other can be meant.
            DocumentApp::Doc if self.lacks(self.main) => {
                let mut links = BTreeMap::new();
                for kind in [
                    "styles",
                    "settings",
                    "numbering",
                    "footnotes",
                    "endnotes",
                    "comments",
                    "theme",
                    "fontTable",
                ] {
                    if let [part] = self.every(kind).as_slice() {
                        links.insert(format!("eoc-{kind}"), link(self.class, kind, part));
                    }
                }
                // A plain document has no such parts, and no links either.
                if !links.is_empty() {
                    found.insert(self.main.to_owned(), links);
                }
            }
            DocumentApp::Doc => {}
        }
        // The data of a chart can only be named by its links.
        for chart in self.every("chart") {
            if self.lacks(&chart) && self.parts.text(&chart)?.contains("externalData") {
                found.insert(chart, BTreeMap::new());
            }
        }
        Ok(found)
    }

    /// True for a slide with a placeholder or a reference to another part.
    fn refers(&self, slide: &str) -> Result<bool> {
        let doc = parse(self.parts.text(slide)?)?;
        let p = self.class.presentation();
        let r = self.class.rel();
        Ok(doc.descendants().any(|n| {
            n.has_tag_name((p, "ph"))
                || n.attributes()
                    .any(|attr| attr.namespace() == Some(r) && !attr.value().is_empty())
        }))
    }

    fn relink_deck(&self, found: &mut Relations) -> Result<()> {
        let masters = self.every("slideMaster");
        if self.lacks(self.main) {
            // Slides keep their numbers unless somebody moved them. PowerPoint refuses such a deck.
            let mut links = BTreeMap::new();
            for (element, kind, parts) in [
                ("sldId", "slide", self.every("slide")),
                ("sldMasterId", "slideMaster", masters.clone()),
                ("notesMasterId", "notesMaster", self.every("notesMaster")),
                (
                    "handoutMasterId",
                    "handoutMaster",
                    self.every("handoutMaster"),
                ),
            ] {
                let ids = listed(self, self.main, element)?;
                if ids.len() != parts.len() {
                    return Ok(());
                }
                for (id, part) in ids.into_iter().zip(&parts) {
                    links.insert(id, link(self.class, kind, part));
                }
            }
            found.insert(self.main.to_owned(), links);
        }
        let layouts = self.every("slideLayout");
        for master in masters.iter().filter(|master| self.lacks(master)) {
            let own = layouts
                .iter()
                .filter(|layout| self.leads(layout, "slideMaster", master));
            let ids = listed(self, master, "sldLayoutId")?;
            let mut links: BTreeMap<_, _> = ids
                .into_iter()
                .zip(own)
                .map(|(id, layout)| (id, link(self.class, "slideLayout", layout)))
                .collect();
            let theme = self.links.get(self.main).and_then(|links| {
                let rel = links
                    .values()
                    .find(|rel| kind(rel, self.class) == ("", "theme"))?;
                resolve(self.main, &rel.target).ok()
            });
            if let Some(theme) = theme {
                links.insert("eocTheme".into(), link(self.class, "theme", &theme));
            }
            found.insert(master.clone(), links);
        }
        for layout in layouts.iter().filter(|layout| self.lacks(layout)) {
            let master = masters
                .iter()
                .find(|master| self.leads(master, "slideLayout", layout))
                .or(masters.first());
            if let Some(master) = master {
                let rel = link(self.class, "slideMaster", master);
                found.insert(layout.clone(), BTreeMap::from([("rId1".to_owned(), rel)]));
            }
        }
        for notes in self.every("notesSlide") {
            if self.lacks(&notes) {
                let slides = self.every("slide");
                let slide = slides
                    .iter()
                    .find(|slide| self.leads(slide, "notesSlide", &notes));
                let links =
                    slide.map(|slide| ("eocSlide".into(), link(self.class, "slide", slide)));
                found.insert(notes, links.into_iter().collect());
            }
        }
        for master in self.every("notesMaster") {
            if self.lacks(&master) {
                found.insert(master, BTreeMap::new());
            }
        }
        // A layout of their own gives the placeholders of such a slide the frames of the master page.
        for (slide, number) in self.every("slide").into_iter().zip(1..) {
            let Some(master) = masters.first().filter(|_| self.lacks(&slide)) else {
                continue;
            };
            let notes = self
                .every("notesSlide")
                .into_iter()
                .find(|notes| self.leads(notes, "slide", &slide));
            // A slide of plain shapes needs no links, so it has lost none.
            if notes.is_none() && !self.refers(&slide)? {
                continue;
            }
            let layout = format!("ppt/slideLayouts/eocMissing{number}.xml");
            let to_layout = link(self.class, "slideLayout", &layout);
            let to_master = link(self.class, "slideMaster", master);
            let mut links = BTreeMap::from([("eocLayout".to_owned(), to_layout)]);
            if let Some(notes) = notes {
                links.insert("eocNotes".into(), link(self.class, "notesSlide", &notes));
            }
            found.insert(slide, links);
            found.insert(layout, BTreeMap::from([("rId1".to_owned(), to_master)]));
        }
        Ok(())
    }
}

/// The parts of the package by their content type, each in the order of its number.
pub(super) fn kinds(parts: &Parts) -> Result<BTreeMap<String, Vec<String>>> {
    let types = parse(parts.text(TYPES)?)?;
    let mut kinds: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in types
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((super::super::NS, "Override")))
    {
        if let (Some(content), Some(name)) = (
            node.attribute("ContentType"),
            node.attribute("PartName").and_then(|s| s.strip_prefix('/')),
        ) && parts.contains(name)
        {
            kinds.entry(content.into()).or_default().push(name.into());
        }
    }
    for names in kinds.values_mut() {
        names.sort_by_key(|name| (name.len(), name.clone()));
    }
    Ok(kinds)
}

impl Source<'_> {
    /// Parts with content of their own that no other part leads to.
    pub(super) fn stray(&self, reached: &BTreeSet<String>) -> Vec<String> {
        let plain = [
            "comments",
            "pivotTable",
            "notesSlide",
            "footnotes",
            "endnotes",
            "numbering",
            "styles",
            "sharedStrings",
            "slide",
            "worksheet",
            "drawing",
            "chart",
        ]
        .map(|kind| self.every(kind));
        let modern = [
            (MODERN_FAMILY, "comments"),
            (THREADS_FAMILY, "threadedComment"),
        ]
        .map(|(family, name)| {
            let rel = Relation {
                kind: format!("{family}/{name}"),
                target: String::new(),
                external: false,
            };
            self.content(&rel)
                .and_then(|content| self.kinds.get(&content).cloned())
                .unwrap_or_default()
        });
        plain
            .into_iter()
            .chain(modern)
            .flatten()
            .filter(|name| !reached.contains(name))
            .collect()
    }
}

/// The relationship part that a list of links would have.
pub(super) fn written(links: &BTreeMap<String, Relation>) -> Result<String> {
    let mut xml = format!(r#"<Relationships xmlns="{}">"#, relationship::NS);
    for (id, rel) in links {
        xml.push_str(&format!(
            r#"<Relationship Id="{}" Type="{}" Target="{}"/>"#,
            crate::xml::escape(id)?,
            crate::xml::escape(&rel.kind)?,
            crate::xml::escape(&rel.target)?
        ));
    }
    xml.push_str("</Relationships>");
    Ok(xml)
}

/// Where a part without relationships refers to one.
pub(super) fn place(book: &Opc<'_>, from: &str, id: &str) -> Result<Location> {
    let text = book.xml(from)?;
    let bytes = match text.find(&format!("\"{id}\"")) {
        Some(at) if !id.is_empty() => at + 1..at + 1 + id.len(),
        _ => 0..text.len(),
    };
    Ok(Location::Source {
        part: from.into(),
        bytes,
        object: None,
    })
}
