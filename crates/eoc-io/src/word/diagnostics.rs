use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use crate::opc::Opc;
use crate::{Error, Result, xml};

pub(crate) struct Index<'a> {
    part: Arc<str>,
    bookmarks: BTreeSet<&'a str>,
    protected: bool,
    exceptions: Vec<Range<usize>>,
}

pub(crate) fn protected(book: &Opc<'_>) -> Result<bool> {
    let Some(path) = book.single_related(book.main, "settings")? else {
        return Ok(false);
    };
    let w = book.class.word();
    let settings = xml::parse(book.xml(&path)?)?;
    let root = settings.root_element();
    if !root.has_tag_name((w, "settings")) {
        return Err(Error::InvalidPackage);
    }
    for rule in xml::children(root).filter(|n| n.has_tag_name((w, "documentProtection"))) {
        match rule.attribute((w, "enforcement")) {
            None | Some("false" | "0" | "off") => continue,
            Some("true" | "1" | "on") => {}
            _ => return Err(Error::InvalidXml),
        }
        match rule.attribute((w, "edit")) {
            Some("readOnly" | "comments" | "forms" | "trackedChanges") => return Ok(true),
            None | Some("none") => {}
            _ => return Err(Error::InvalidXml),
        }
    }
    Ok(false)
}

pub(crate) fn locked(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "sdt"))
        && xml::children(node)
            .filter(|n| n.has_tag_name((w, "sdtPr")))
            .flat_map(xml::children)
            .any(|n| {
                n.has_tag_name((w, "lock"))
                    && matches!(
                        n.attribute((w, "val")),
                        Some("contentLocked" | "sdtContentLocked")
                    )
            })
}

fn unsupported(node: Node<'_, '_>, w: &str) -> bool {
    node.tag_name().namespace() != Some(w)
        || matches!(
            node.tag_name().name(),
            "object"
                | "altChunk"
                | "subDoc"
                | "contentPart"
                | "control"
                | "tbl"
                | "pict"
                | "drawing"
                | "fldChar"
                | "fldSimple"
        )
}

fn independent_metadata(node: Node<'_, '_>, w: &str, rel: &str) -> bool {
    node.tag_name()
        .namespace()
        .is_some_and(|ns| ns != w && ns != rel)
        && xml::children(node).all(super::whitespace)
        && node.attributes().all(|attr| {
            attr.namespace()
                .is_none_or(|ns| Some(ns) == node.tag_name().namespace())
                && !matches!(
                    attr.name(),
                    "id" | "ref" | "href" | "link" | "embed" | "target"
                )
        })
}

impl<'a> Index<'a> {
    pub(super) fn new(book: &Opc<'_>, body: Node<'a, '_>, model: &mut Model) -> Result<Self> {
        let index = Self::read(book, body)?;
        if index.protected {
            model.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
        }
        Ok(index)
    }

    pub(crate) fn read(book: &Opc<'_>, body: Node<'a, '_>) -> Result<Self> {
        let w = book.class.word();
        let protected = protected(book)?;
        let mut bookmarks = BTreeSet::new();
        let mut permissions = BTreeMap::new();
        let mut exceptions = Vec::new();
        for n in body
            .descendants()
            .filter(|n| n.is_element() && xml::selected(*n))
        {
            if n.has_tag_name((w, "bookmarkStart"))
                && let Some(name) = n.attribute((w, "name")).filter(|s| !s.is_empty())
            {
                bookmarks.insert(name);
            }
            if protected && let Some(id) = n.attribute((w, "id")) {
                if n.has_tag_name((w, "permStart"))
                    && n.attribute((w, "edGrp")) == Some("everyone")
                    && !n.has_attribute((w, "ed"))
                {
                    permissions.insert(id, n.range().end);
                } else if n.has_tag_name((w, "permEnd"))
                    && let Some(start) = permissions.remove(id)
                {
                    exceptions.push(start..n.range().start);
                }
            }
        }
        Ok(Self {
            part: Arc::from(book.main),
            bookmarks,
            protected,
            exceptions,
        })
    }

    fn report(
        &self,
        model: &mut Model,
        kind: DiagnosticKind,
        node: Node<'_, '_>,
        object: Option<ObjectId>,
    ) -> Result<()> {
        model.report(
            kind,
            Location::Source {
                part: Arc::clone(&self.part),
                bytes: node.range(),
                object,
            },
        )?;
        Ok(())
    }

    pub(super) fn block(&self, model: &mut Model, node: Node<'_, '_>, w: &str) -> Result<()> {
        if unsupported(node, w) {
            self.report(model, DiagnosticKind::UnsupportedObject, node, None)?;
        }
        Ok(())
    }

    pub(crate) fn protected_node(&self, node: Node<'_, '_>, w: &str) -> bool {
        (self.protected
            && !self
                .exceptions
                .iter()
                .any(|range| range.start <= node.range().start && node.range().end <= range.end))
            || node.ancestors().skip(1).any(|n| {
                locked(n, w)
                    || n.has_tag_name((w, "sdt"))
                        && xml::children(n)
                            .filter(|c| c.has_tag_name((w, "sdtPr")))
                            .flat_map(xml::children)
                            .any(|c| c.has_tag_name((w, "dataBinding")))
            })
    }

    pub(super) fn picture(
        &self,
        book: &Opc<'_>,
        model: &mut Model,
        node: Node<'_, '_>,
        id: ObjectId,
    ) -> Result<()> {
        let a = book.class.drawing();
        if self.protected_node(node, book.class.word())
            || node.descendants().any(|n| {
                n.has_tag_name((a, "picLocks"))
                    && ["noCrop", "noSelect"]
                        .into_iter()
                        .any(|key| matches!(n.attribute(key), Some("1" | "true" | "on")))
            })
        {
            self.report(model, DiagnosticKind::ProtectedRegion, node, Some(id))?;
        }
        Ok(())
    }

    pub(super) fn object(
        &self,
        model: &mut Model,
        node: Node<'_, '_>,
        w: &str,
        id: ObjectId,
    ) -> Result<()> {
        if self.protected_node(node, w) {
            self.report(model, DiagnosticKind::ProtectedRegion, node, Some(id))?;
        }
        Ok(())
    }

    /// An option that changes the look of an object in a way we do not show.
    pub(super) fn option(&self, model: &mut Model, node: Node<'_, '_>, id: ObjectId) -> Result<()> {
        self.report(model, DiagnosticKind::UnknownLayoutOption, node, Some(id))
    }

    pub(super) fn paragraph(
        &self,
        book: &Opc<'_>,
        model: &mut Model,
        p: Node<'_, '_>,
        id: ObjectId,
        objects: &[super::Inline<'_, '_>],
        boxes: &[super::boxes::TextBox<'_, '_>],
    ) -> Result<()> {
        let w = book.class.word();
        let properties = model.paragraph_properties(id)?;
        let fields = properties.continues_contents
            || properties.references.iter().any(|r| {
                matches!(
                    r.kind,
                    eoc_model::ReferenceKind::Field(_)
                        | eoc_model::ReferenceKind::IndexEntry(_)
                        | eoc_model::ReferenceKind::Kept(_)
                )
            });
        // The reader has named these controls. What their properties hold is kept with them.
        let controls = if fields {
            super::controls::opaque(p, w)?
        } else {
            Vec::new()
        };
        if self.protected_node(p, w) {
            self.report(model, DiagnosticKind::ProtectedRegion, p, Some(id))?;
        }
        for node in p
            .descendants()
            .skip(1)
            .filter(|n| n.is_element() && !super::wrapper(*n) && xml::selected(*n))
        {
            let Some(parent) = xml::parent(node) else {
                continue;
            };
            // What stands in a box belongs to the paragraphs there.
            let at = node.range().start;
            if boxes.iter().any(|item| item.node.range().contains(&at)) {
                continue;
            }
            if parent.tag_name().namespace() != Some(w)
                || matches!(
                    parent.tag_name().name(),
                    "drawing" | "pict" | "object" | "del" | "moveFrom"
                )
            {
                continue;
            }
            let read = if super::equations::is_math(node) {
                super::equations::is_read(node, objects)
            } else {
                node.has_tag_name((w, "drawing"))
                    && objects
                        .binary_search_by_key(&node.range().start, |item| item.node().range().start)
                        .is_ok()
            };
            if read {
                continue;
            }
            if super::equations::is_math(node) {
                self.report(model, DiagnosticKind::UnsupportedObject, node, Some(id))?;
            } else if node.has_tag_name((w, "hyperlink")) {
                let broken = if let Some(rel) = node.attribute((book.class.rel(), "id")) {
                    book.broken_link(book.main, rel)
                        || book
                            .hyperlink_fragment(book.main, rel)
                            .is_some_and(|target| xml::broken_fragment(target, &self.bookmarks))
                } else {
                    node.attribute((w, "anchor"))
                        .is_some_and(|name| !self.bookmarks.contains(name))
                };
                if broken {
                    self.report(model, DiagnosticKind::BrokenLink, node, Some(id))?;
                }
            } else if locked(node, w) && parent != p {
                self.report(model, DiagnosticKind::ProtectedRegion, node, Some(id))?;
            } else if node.tag_name().namespace() == Some(w)
                && matches!(
                    node.tag_name().name(),
                    "ins" | "moveTo" | "del" | "moveFrom"
                )
                && model.revisions(id)?.is_empty()
                && node.descendants().any(|n| {
                    (n.has_tag_name((w, "r")) || super::equations::is_math(n)) && xml::selected(n)
                })
            {
                self.report(model, DiagnosticKind::UnsupportedObject, node, Some(id))?;
            } else if unsupported(node, w) && !super::sections::footnote_columns(node, w) {
                if fields
                    && node.tag_name().namespace() == Some(w)
                    && matches!(node.tag_name().name(), "fldSimple" | "fldChar")
                {
                    continue;
                }
                let of_control = |c: &Node<'_, '_>| {
                    c.range().start <= node.range().start && node.range().end <= c.range().end
                };
                if node.ancestors().any(|n| n.has_tag_name((w, "sdtPr")))
                    && controls.iter().any(of_control)
                {
                    continue;
                }
                if parent == p && independent_metadata(node, w, book.class.rel()) {
                    continue;
                }
                // Text effects of another namespace stay with their run, whatever changes in its text.
                let mut holders = node.ancestors().skip(1).take_while(|n| *n != p);
                if node.tag_name().namespace() != Some(w)
                    && !super::wrapper(node)
                    && holders.any(|n| n.has_tag_name((w, "rPr")))
                {
                    if node
                        .parent_element()
                        .is_some_and(|n| n.has_tag_name((w, "rPr")))
                    {
                        self.report(model, DiagnosticKind::UnsupportedObject, node, None)?;
                    }
                    continue;
                }
                let anchored = parent != p
                    || node
                        .descendants()
                        .any(|n| n.has_tag_name((w, "r")) && xml::selected(n));
                self.report(
                    model,
                    DiagnosticKind::UnsupportedObject,
                    node,
                    anchored.then_some(id),
                )?;
            }
        }
        Ok(())
    }
}
