use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Document, DocumentId, ModelError, ObjectId, Snapshot};
use roxmltree::Node;

use super::{Embedding, Notes, embedded::Host, odf::local, ooxml, open_embedded, write_embedded};
use crate::odf::{self, CONTENT, DRAW, TEXT, XLINK, embedded::Subdocuments};
use crate::opc::{self, Opc};
use crate::{DocumentApp, Error, Package, Parts, Result, encryption, word, xml};

pub(crate) const CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
pub(crate) const BOOK: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const ODF_CHART: &str = "application/vnd.oasis.opendocument.chart";

struct Anchor {
    path: String,
    protected: bool,
}

struct Workbook {
    path: String,
    relation: String,
    package: Package,
}

pub struct WordChart {
    parent: DocumentId,
    original: Snapshot,
    id: ObjectId,
    path: String,
    workbook: Option<Box<Workbook>>,
}

fn drawing(node: Node<'_, '_>, class: crate::Conformance) -> bool {
    let Some(data) = xml::parent(node) else {
        return false;
    };
    let Some(graphic) = xml::parent(data) else {
        return false;
    };
    let Some(container) = xml::parent(graphic) else {
        return false;
    };
    data.has_tag_name((class.drawing(), "graphicData"))
        && data.attribute("uri") == Some(ooxml::namespace(class))
        && graphic.has_tag_name((class.drawing(), "graphic"))
        && (container.has_tag_name((class.word_drawing(), "inline"))
            || container.has_tag_name((class.word_drawing(), "anchor")))
        && xml::parent(container).is_some_and(|n| n.has_tag_name((class.word(), "drawing")))
}

fn docx(parts: &Parts) -> Result<Vec<Anchor>> {
    let book = Opc::open(parts)?;
    let data = xml::parse(book.xml(book.main)?)?;
    let body = word::body(data.root_element(), book.class)?;
    let protection = word::diagnostics::Index::read(&book, body)?;
    let w = book.class.word();
    let chart = ooxml::namespace(book.class);
    let mut anchors = Vec::new();
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    for node in body.descendants().filter(|n| {
        n.has_tag_name((chart, "chart")) && xml::selected(*n) && drawing(*n, book.class)
    }) {
        let link = node
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidXml)?;
        let path = book.related(book.main, link, "chart")?;
        remaining = remaining
            .checked_sub(path.len() + size_of::<Anchor>())
            .ok_or(Error::Limit)?;
        let protected = protection.protected_node(node, w)
            || node.ancestors().any(|n| {
                n.tag_name().namespace() == Some(w)
                    && matches!(n.tag_name().name(), "ins" | "del" | "moveTo" | "moveFrom")
            });
        anchors.push(Anchor { path, protected });
    }
    Ok(anchors)
}

fn odt(parts: &Parts) -> Result<Vec<Anchor>> {
    let doc = xml::parse(parts.text(CONTENT)?)?;
    let body = odf::body(doc.root_element(), DocumentApp::Doc)?;
    let restrictions = odf::runs::restricted(body);
    let mut embedded = Subdocuments::new(parts);
    let mut anchors = Vec::new();
    for node in body.descendants().filter(|n| {
        n.has_tag_name((DRAW, "object"))
            && n.parent_element()
                .is_some_and(|p| p.has_tag_name((DRAW, "frame")))
    }) {
        let Some(link) = node.attribute((XLINK, "href")) else {
            continue;
        };
        if link.contains(['?', '#', ':', '\\'])
            || link.starts_with('/')
            || node
                .ancestors()
                .any(|n| n.has_attribute(("http://www.w3.org/XML/1998/namespace", "base")))
        {
            continue;
        }
        let Some(path) = embedded.linked(link, ODF_CHART)? else {
            continue;
        };
        let protected = odf::section_protected(node)?
            || odf::runs::intersects(&restrictions, node)
            || node.ancestors().any(|n| {
                n.has_attribute((DRAW, "copy-of"))
                    || n.attribute((DRAW, "protected"))
                        .is_some_and(|v| !matches!(v, "false" | "0"))
                    || n.has_tag_name((TEXT, "tracked-changes"))
            });
        anchors.push(Anchor { path, protected });
    }
    Ok(anchors)
}

fn anchors(parts: &Parts) -> Result<Vec<Anchor>> {
    if parts.contains(odf::MIME) {
        odt(parts)
    } else {
        docx(parts)
    }
}

fn check_unique(book: &Opc<'_>, paths: [&str; 2]) -> Result<()> {
    let mut seen = [false; 2];
    for (from, entries) in &book.links {
        for link in entries.values().filter(|r| !r.external) {
            let target = link.target.split('#').next().ok_or(Error::InvalidPackage)?;
            if target.is_empty() {
                continue;
            }
            let path = opc::relationship::resolve(from, target)?;
            if let Some(i) = paths.iter().position(|&s| s == path)
                && std::mem::replace(&mut seen[i], true)
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if seen != [true, true] {
        return Err(Error::InvalidPackage);
    }
    Ok(())
}

pub(crate) fn workbook(parts: &Parts, path: &str) -> Result<(String, String)> {
    let book = Opc::open(parts)?;
    let chart = xml::parse(parts.text(path)?)?;
    let ns = ooxml::namespace(book.class);
    let root = chart.root_element();
    if !root.has_tag_name((ns, "chartSpace")) {
        return Err(Error::InvalidPackage);
    }
    let id = root
        .children()
        .find(|n| n.has_tag_name((ns, "externalData")))
        .ok_or(Error::Unsupported)?
        .attribute((book.class.rel(), "id"))
        .ok_or(Error::InvalidXml)?;
    let source = book.related(path, id, "package")?;
    let types = xml::parse(parts.text(opc::TYPES)?)?;
    for (name, mime) in [(path, CHART), (source.as_str(), BOOK)] {
        if opc::declaration(types.root_element(), name)?.attribute("ContentType") != Some(mime) {
            return Err(Error::InvalidPackage);
        }
    }
    check_unique(&book, [path, &source])?;
    Ok((source, id.to_owned()))
}

impl Package {
    fn word_charts(&self) -> Result<Vec<Anchor>> {
        if self.input.app() != DocumentApp::Doc || self.imported.is_some() {
            return Err(Error::Unsupported);
        }
        if self.loader.is_some() {
            return Err(Error::Incomplete);
        }
        anchors(&self.parts)
    }

    pub fn word_chart_count(&self) -> Result<usize> {
        Ok(self.word_charts()?.len())
    }

    pub fn open_word_chart(&self, index: usize) -> Result<(WordChart, Document, ObjectId)> {
        self.check_snapshot(&self.base)?;
        let items = self.word_charts()?;
        let anchor = items.get(index).ok_or(Error::InvalidRange)?;
        if anchor.protected {
            return Err(Error::ReadOnly);
        }
        if items.iter().filter(|a| a.path == anchor.path).count() != 1 {
            return Err(Error::Unrepresentable);
        }
        let path = &anchor.path;
        let xml = self.parts.text(path)?;
        let (workbook, document, id) = if self.parts.contains(odf::MIME) {
            let (document, id) = local::open(xml, Some(path), &Notes::default())?;
            (None, document, id)
        } else {
            let (path, relation) = workbook(&self.parts, path)?;
            let source = Embedding {
                chart: xml,
                relation: &relation,
                notes: &Notes::default(),
                host: Some(Host {
                    part: &anchor.path,
                    theme: self.base.model().theme(),
                }),
            };
            let (package, document, id) = open_embedded(self.parts.bytes(&path)?, source)?;
            (
                Some(Box::new(Workbook {
                    path,
                    relation,
                    package,
                })),
                document,
                id,
            )
        };
        let handle = WordChart {
            parent: self.base.version().document,
            original: document.snapshot()?,
            id,
            path: path.clone(),
            workbook,
        };
        Ok((handle, document, id))
    }

    pub fn encode_with_word_charts(
        &self,
        snapshot: &Snapshot,
        charts: &[(&WordChart, &Snapshot)],
    ) -> Result<Vec<u8>> {
        if charts.is_empty() {
            return self.encode(snapshot);
        }
        let mut out = self.output(snapshot)?;
        let mut destinations = BTreeMap::new();
        for anchor in anchors(&out)? {
            destinations
                .entry(anchor.path)
                .and_modify(|ok| *ok = false)
                .or_insert(!anchor.protected);
        }
        let mut seen = BTreeSet::new();
        for &(chart, data) in charts {
            if chart.parent != snapshot.version().document
                || chart.original.version().document != data.version().document
            {
                return Err(ModelError::WrongDocument.into());
            }
            if !seen.insert(chart.path.as_str()) {
                return Err(Error::InvalidRange);
            }
            if destinations.get(&chart.path) != Some(&true)
                || !self.parts.unchanged(&out, &chart.path)
            {
                return Err(Error::Unrepresentable);
            }
            if data.content_id() == chart.original.content_id()
                && data.version().calculation == chart.original.version().calculation
                && data.version().external == chart.original.version().external
            {
                continue;
            }
            data.model().check_save()?;
            let xml = if let Some(book) = &chart.workbook {
                let (path, id) = workbook(&out, &chart.path)?;
                if path != book.path || id != book.relation || !self.parts.unchanged(&out, &path) {
                    return Err(Error::Unrepresentable);
                }
                let (xml, workbook) =
                    write_embedded(&book.package, data, chart.id, &book.relation)?;
                out.set_bytes(&path, workbook)?;
                xml
            } else {
                local::write(self.parts.text(&chart.path)?, data, chart.id)?
            };
            out.set(&chart.path, xml)?;
        }
        encryption::protect(self.protection.as_deref(), out.encode()?).inspect_err(|code| {
            eprintln!(
                "stage=word_chart_encode revision={} charts={} code={code:?}",
                snapshot.version().revision,
                charts.len()
            )
        })
    }
}
