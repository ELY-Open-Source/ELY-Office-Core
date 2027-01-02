use quick_xml::{events::Event, name::ResolveResult, reader::NsReader};
use roxmltree::Node;

use crate::opc::{NS, Opc, TYPES, declaration, relationship, table};
use crate::xml::{Edits, parse};
use crate::{Conformance, DocumentApp, Error, Parts, Result};

/// A part of the workbook that Excel makes again when it is missing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Chain,
    /// Results of cube and real-time functions, by cell.
    Volatile,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Chain => "calcChain",
            Self::Volatile => "volatileDependencies",
        }
    }

    fn root(self) -> &'static str {
        match self {
            Self::Chain => "calcChain",
            Self::Volatile => "volTypes",
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Part {
    id: String,
    pub(super) path: String,
    kind: Kind,
}

fn clean(node: Node<'_, '_>, names: &[&str]) -> bool {
    !node.has_children()
        && node
            .attributes()
            .all(|a| a.namespace().is_none() && names.contains(&a.name()))
}

fn reference(book: &Opc<'_>, id: &str) -> Result<()> {
    let rels = parse(book.xml(&relationship::path(book.main))?)?;
    let link = rels
        .root_element()
        .children()
        .find(|n| {
            n.has_tag_name((relationship::NS, "Relationship")) && n.attribute("Id") == Some(id)
        })
        .ok_or(Error::Unrepresentable)?;
    if !clean(link, &["Id", "Type", "Target", "TargetMode"]) {
        return Err(Error::Unrepresentable);
    }
    // A calculation chain is implicit. An explicit consumer of this ID must survive.
    let workbook = parse(book.xml(book.main)?)?;
    if workbook.descendants().any(|n| {
        n.attributes().any(|a| {
            a.value() == id
                && [Conformance::Transitional, Conformance::Strict]
                    .iter()
                    .any(|c| a.namespace() == Some(c.rel()))
        })
    }) {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn content(book: &Opc<'_>, path: &str, kind: Kind) -> Result<()> {
    let types = parse(book.xml(TYPES)?)?;
    let root = types.root_element();
    let mime = table::content(kind.name());
    let mut found = false;
    for item in root.children().filter(|n| n.has_tag_name((NS, "Override"))) {
        let name = item.attribute("PartName").and_then(|s| s.strip_prefix('/'));
        let owned = item.attribute("ContentType") == Some(mime.as_str());
        if name == Some(path) {
            if found || !owned || !clean(item, &["PartName", "ContentType"]) {
                return Err(Error::Unrepresentable);
            }
            found = true;
        } else if owned || name.is_some_and(|s| s.eq_ignore_ascii_case(path)) {
            return Err(Error::Unrepresentable);
        }
    }
    if book.parts.contains(path)
        && declaration(root, path)
            .ok()
            .and_then(|n| n.attribute("ContentType"))
            != Some(mime.as_str())
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

impl Part {
    pub(super) fn find(book: &Opc<'_>, kind: Kind) -> Result<Option<Self>> {
        let name = kind.name();
        let mut candidates = book
            .links
            .get(book.main)
            .into_iter()
            .flat_map(|m| m.iter())
            .filter(|(_, r)| {
                r.matches(Conformance::Strict, name) || r.matches(Conformance::Transitional, name)
            });
        let Some((id, relation)) = candidates.next() else {
            return Ok(None);
        };
        if book.input.app() != DocumentApp::Table
            || candidates.next().is_some()
            || !relation.matches(book.class, name)
            || relation.external
        {
            return Err(Error::Unrepresentable);
        }
        let path = relationship::resolve(book.main, &relation.target)
            .map_err(|_| Error::Unrepresentable)?;
        let sidecar = relationship::path(&path);
        if path == book.main
            || path == TYPES
            || path.ends_with(".rels")
            || book.parts.names().any(|name| {
                name.eq_ignore_ascii_case(&sidecar)
                    || name != path && name.eq_ignore_ascii_case(&path)
            })
            || table::incoming_links(&book.links, &path).map_err(|_| Error::Unrepresentable)?
                != [(book.main.to_owned(), id.clone())]
        {
            return Err(Error::Unrepresentable);
        }
        reference(book, id)?;
        content(book, &path, kind)?;
        Ok(Some(Self {
            id: id.clone(),
            path,
            kind,
        }))
    }

    pub(super) fn check_root(&self, book: &Opc<'_>) -> Result<()> {
        if !book.parts.contains(&self.path) {
            return Ok(());
        }
        // A truncated chain can be discarded once its own root has been identified.
        let mut reader = NsReader::from_str(book.xml(&self.path)?);
        loop {
            match reader
                .read_resolved_event()
                .map_err(|_| Error::Unrepresentable)?
            {
                (ResolveResult::Bound(ns), Event::Start(tag) | Event::Empty(tag))
                    if ns.as_ref() == book.class.sheet().as_bytes()
                        && tag.local_name().as_ref() == self.kind.root().as_bytes() =>
                {
                    return Ok(());
                }
                (_, Event::Decl(_) | Event::Comment(_) | Event::PI(_)) => {}
                (_, Event::Text(t)) if t.trim_ascii().is_empty() => {}
                _ => return Err(Error::Unrepresentable),
            }
        }
    }

    fn remove_missing(&self, out: &mut Parts) -> Result<()> {
        let types = parse(out.text(TYPES)?)?;
        if let Some(item) = types.root_element().children().find(|n| {
            n.has_tag_name((NS, "Override"))
                && n.attribute("PartName").and_then(|s| s.strip_prefix('/')) == Some(&self.path)
        }) {
            let mut edits = Edits::default();
            edits.replace(item.range(), String::new());
            out.set(TYPES, edits.apply(types.input_text())?)?;
        }
        Ok(())
    }
}

pub(super) fn remove(book: &Opc<'_>, out: &mut Parts, kind: Kind) -> Result<()> {
    let Some(part) = Part::find(book, kind)? else {
        return Ok(());
    };
    part.check_root(book)?;
    let next = Opc::open(out)?;
    if next.main != book.main
        || next.class != book.class
        || Part::find(&next, kind)?.as_ref() != Some(&part)
        || (book.parts.contains(&part.path) || out.contains(&part.path))
            && !book.parts.unchanged(out, &part.path)
    {
        return Err(Error::Unrepresentable);
    }
    let mut changed = out.clone();
    table::unlink(&mut changed, book.main, &part.id)?;
    if changed.contains(&part.path) {
        table::drop_part(&mut changed, &part.path, kind.name())?;
    } else {
        part.remove_missing(&mut changed)?;
    }
    *out = changed;
    Ok(())
}
