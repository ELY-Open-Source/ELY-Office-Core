//! MS-OI29500 §2.1.1395, ISO/IEC 29500-1 §§19.2.1.6–7, 21.1.2.3.5.
use eoc_model::{Diagnostic, DiagnosticKind, Location, Model, ObjectId, SlideId};
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{art, broken_link, child, media};
use crate::opc::{Opc, relationship::Relation};
use crate::xml::{children, parse, selected, unqualified};
use crate::{Error, Result};

#[cfg(test)]
mod tests;

fn number(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn identifier<'a>(node: Node<'a, '_>, book: &Opc<'_>) -> Option<&'a str> {
    node.attribute((book.class.rel(), "id"))
        .filter(|v| !v.is_empty())
}

fn action(node: Node<'_, '_>, book: &Opc<'_>) -> bool {
    node.tag_name().namespace() == Some(book.class.drawing())
        && matches!(
            node.tag_name().name(),
            "hlinkClick" | "hlinkHover" | "hlinkMouseOver"
        )
}

fn external(
    node: Node<'_, '_>,
    class: crate::Conformance,
    rels: &BTreeMap<String, Relation>,
) -> bool {
    let ns = node.tag_name().namespace();
    if ns != Some(class.presentation())
        && ns != Some(class.drawing())
        && ns != Some("urn:schemas-microsoft-com:vml")
        && ns != Some("urn:schemas-microsoft-com:office:office")
    {
        return false;
    }
    if ns == Some(class.drawing())
        && matches!(
            node.tag_name().name(),
            "videoFile" | "audioFile" | "wavAudioFile" | "quickTimeFile"
        )
    {
        return false;
    }
    node.attributes().any(|attr| {
        attr.namespace() == Some(class.rel())
            && matches!(attr.name(), "id" | "link" | "embed" | "href")
            && rels.get(attr.value()).is_some_and(|link| link.external)
    })
}

struct Layer {
    background: bool,
    show_master: bool,
    images: Vec<(DiagnosticKind, Location)>,
    shapes: Vec<(DiagnosticKind, Location)>,
}

fn background(root: Node<'_, '_>, p: &str) -> Result<bool> {
    let Some(common) = child(root, p, "cSld")? else {
        return Ok(false);
    };
    Ok(child(common, p, "bg")?.is_some())
}

fn show_master(root: Node<'_, '_>) -> bool {
    !unqualified(root, "showMasterSp").is_some_and(|v| matches!(v.value().trim(), "0" | "false"))
}

fn inherited_shape(node: Node<'_, '_>, p: &str) -> Result<bool> {
    for ancestor in node
        .ancestors()
        .filter(|n| n.tag_name().namespace() == Some(p))
    {
        match ancestor.tag_name().name() {
            "spTree" => return Ok(true),
            "sp" | "pic" | "grpSp" | "graphicFrame" | "cxnSp" => {
                if let Some(nv) = child(ancestor, p, art::names(ancestor).0)? {
                    if let Some(props) = child(nv, p, "nvPr")?
                        && child(props, p, "ph")?.is_some()
                    {
                        return Ok(false);
                    }
                    if child(nv, p, "cNvPr")?
                        .and_then(|n| unqualified(n, "hidden"))
                        .is_some_and(|v| matches!(v.value().trim(), "1" | "true"))
                    {
                        return Ok(false);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

pub(super) struct Targets<'a, 'p> {
    book: &'a Opc<'p>,
    pages: BTreeSet<&'a str>,
    shows: BTreeSet<u32>,
    layers: BTreeMap<Arc<str>, Layer>,
    budget: usize,
}

impl<'a, 'p> Targets<'a, 'p> {
    pub(super) fn new(book: &'a Opc<'p>, paths: &'a [String]) -> Result<Self> {
        let pages = paths.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let p = book.class.presentation();
        let doc = parse(book.xml(book.main)?)?;
        let mut shows = BTreeSet::new();
        if let Some(list) = child(doc.root_element(), p, "custShowLst")? {
            for show in children(list).filter(|n| n.has_tag_name((p, "custShow"))) {
                let Some(id) = unqualified(show, "id").and_then(|a| number(a.value().trim()))
                else {
                    continue;
                };
                let Some(members) = child(show, p, "sldLst")? else {
                    continue;
                };
                let mut refs = children(members)
                    .filter(|n| n.has_tag_name((p, "sld")))
                    .peekable();
                if refs.peek().is_some()
                    && refs.all(|item| {
                        identifier(item, book)
                            .and_then(|r| book.related(book.main, r, "slide").ok())
                            .is_some_and(|path| pages.contains(path.as_str()))
                    })
                {
                    shows.insert(id);
                }
            }
        }
        Ok(Self {
            book,
            pages,
            shows,
            layers: BTreeMap::new(),
            budget: crate::MAX_EXPANDED_BYTES,
        })
    }

    fn valid(
        &self,
        path: &str,
        node: Node<'_, '_>,
        shape: Option<Node<'_, '_>>,
        target: Option<&Relation>,
    ) -> bool {
        let value = unqualified(node, "action").map_or("", |a| a.value());
        let (name, query) = value
            .split_once('?')
            .map_or((value, None), |(k, v)| (k, Some(v)));
        let outside = || {
            target.is_some_and(|edge| edge.matches(self.book.class, "hyperlink") && edge.external)
        };
        match (name, query) {
            ("" | "ppaction://noaction", None) => true,
            ("ppaction://media", None) => {
                shape.is_none_or(|shape| media::action(shape, node, self.book.class))
            }
            ("ppaction://hlinksldjump", None) => target.is_some_and(|edge| {
                edge.matches(self.book.class, "slide")
                    && edge
                        .internal(path, self.book.parts)
                        .is_ok_and(|to| self.pages.contains(to.as_str()))
            }),
            ("ppaction://hlinkshowjump", Some(q)) => q.strip_prefix("jump=").is_some_and(|jump| {
                matches!(
                    jump,
                    "firstslide"
                        | "lastslide"
                        | "nextslide"
                        | "previousslide"
                        | "lastslideviewed"
                        | "endshow"
                ) || number(jump).is_some_and(|n| n > 0 && (n as usize) <= self.pages.len())
            }),
            ("ppaction://customshow", Some(q)) => q
                .strip_prefix("id=")
                .and_then(|v| number(v.strip_suffix("&return=true").unwrap_or(v)))
                .is_some_and(|id| self.shows.contains(&id)),
            ("ppaction://hlinkfile", None) => outside(),
            ("ppaction://hlinkpres", Some(q)) => {
                outside()
                    && q.strip_prefix("slideindex=")
                        .and_then(number)
                        .is_some_and(|n| n > 0)
            }
            _ => false,
        }
    }

    fn visit<'x, 'i>(
        &self,
        part: &Arc<str>,
        root: Node<'x, 'i>,
        shapes: &[(Node<'_, '_>, Option<ObjectId>)],
        mut emit: impl FnMut(Node<'x, 'i>, DiagnosticKind, Location) -> Result<()>,
    ) -> Result<()> {
        let mut owners = None;
        let links = self.book.links.get(part.as_ref());
        let outside_links = links.filter(|map| map.values().any(|r| r.external));
        for node in root.descendants().filter(Node::is_element) {
            let hyperlink = action(node, self.book);
            let outside = outside_links.is_some_and(|map| external(node, self.book.class, map));
            if (!hyperlink && !outside) || !selected(node) {
                continue;
            }
            let by_pos = owners.get_or_insert_with(|| {
                shapes
                    .iter()
                    .map(|(shape, id)| (shape.range().start, *id))
                    .collect::<BTreeMap<_, _>>()
            });
            let owner = node
                .ancestors()
                .find_map(|n| by_pos.get(&n.range().start).map(|id| (n, *id)));
            let object = owner.and_then(|(_, id)| id);
            let mut report = |kind| {
                emit(
                    node,
                    kind,
                    Location::Source {
                        part: Arc::clone(part),
                        bytes: node.range(),
                        object,
                    },
                )
            };
            if outside {
                report(DiagnosticKind::ExternalReference)?;
            }
            if hyperlink {
                let target = identifier(node, self.book).and_then(|id| links?.get(id));
                if broken_link(self.book, part, node)?
                    || target.is_some_and(|t| t.target.trim().is_empty())
                {
                    report(DiagnosticKind::BrokenLink)?;
                } else if !self.valid(
                    part,
                    node,
                    owner.and_then(|(shape, id)| id.map(|_| shape)),
                    target,
                ) {
                    report(DiagnosticKind::InvalidAction)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn layer(&mut self, path: &str, root: Node<'_, '_>) -> Result<()> {
        let part: Arc<str> = path.into();
        let p = self.book.class.presentation();
        let mut layer = Layer {
            background: background(root, p)?,
            show_master: show_master(root),
            images: Vec::new(),
            shapes: Vec::new(),
        };
        let mut remaining = self.budget;
        self.visit(&part, root, &[], |node, kind, loc| {
            let list = if node.ancestors().any(|n| n.has_tag_name((p, "bg"))) {
                &mut layer.images
            } else if inherited_shape(node, p)? {
                &mut layer.shapes
            } else {
                return Ok(());
            };
            remaining = remaining
                .checked_sub(size_of::<(DiagnosticKind, Location)>())
                .ok_or(Error::Limit)?;
            list.push((kind, loc));
            Ok(())
        })?;
        self.layers.insert(part, layer);
        self.budget = remaining;
        Ok(())
    }

    pub(super) fn scan(
        &self,
        part: &Arc<str>,
        root: Node<'_, '_>,
        shapes: &[(Node<'_, '_>, Option<ObjectId>)],
        page: SlideId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let mut report = |kind, loc| -> Result<()> {
            *remaining = remaining
                .checked_sub(size_of::<Diagnostic>())
                .ok_or(Error::Limit)?;
            model.report_slide(page, kind, loc)?;
            Ok(())
        };
        self.visit(part, root, shapes, |_, kind, loc| report(kind, loc))?;
        let Some(layout) = self.book.single_related(part, "slideLayout")? else {
            return Ok(());
        };
        let master = self.book.single_related(&layout, "slideMaster")?;
        let mut inherited = show_master(root);
        let mut covered = background(root, self.book.class.presentation())?;
        for path in std::iter::once(layout).chain(master) {
            let layer = self
                .layers
                .get(path.as_str())
                .ok_or(Error::InvalidPackage)?;
            if !covered {
                for (kind, loc) in &layer.images {
                    report(*kind, loc.clone())?;
                }
                covered = layer.background;
            }
            if inherited {
                for (kind, loc) in &layer.shapes {
                    report(*kind, loc.clone())?;
                }
                inherited = layer.show_master;
            }
        }
        Ok(())
    }
}
