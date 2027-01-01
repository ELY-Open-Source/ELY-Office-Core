use super::*;
use crate::opc::{override_xml, relationship::Relation};

pub(super) fn add(
    book: &Opc<'_>,
    out: &mut Parts,
    owner: &str,
    kind: &str,
    mime: &str,
    source: String,
) -> Result<(String, String)> {
    let id = attach::attach_part(book, out, owner, kind, "xml", mime, source.into_bytes())?;
    let doc = parse(out.text(&relationship::path(owner))?)?;
    let rel = children(doc.root_element())
        .find(|n| n.has_tag_name((relationship::NS, "Relationship")) && attr(*n, "Id") == Some(&id))
        .ok_or(Error::InvalidPackage)?;
    Ok((id, relationship::resolve(owner, get(rel, "Target")?)?))
}

pub(super) fn links(
    book: &Opc<'_>,
    out: &mut Parts,
    owner: &str,
    refs: &[(&str, &str)],
) -> Result<()> {
    let rels = relationship::path(owner);
    let mut edges = String::new();
    for (index, (kind, target)) in refs.iter().enumerate() {
        edges.push_str(&attach::relationship_xml(
            book.class,
            &format!("rId{}", index + 1),
            target,
            kind,
        )?);
    }
    out.add(&rels, attach::append_relationships(out, &rels, edges)?)
}

pub(super) fn typed(book: &Opc<'_>, path: &str, mime: &str) -> Result<()> {
    let doc = parse(book.xml(TYPES)?)?;
    ensure(attr(declaration(doc.root_element(), path)?, "ContentType") == Some(mime))
}

pub(super) fn owned(book: &Opc<'_>, owner: &str, path: &str) -> Result<()> {
    let mut seen = false;
    for (origin, rels) in &book.links {
        for rel in rels.values().filter(|e| !e.external) {
            let target = rel.target.split('#').next().unwrap_or_default();
            if !target.is_empty()
                && relationship::resolve(origin, target).is_ok_and(|p| p.eq_ignore_ascii_case(path))
            {
                ensure(!seen && origin == owner)?;
                seen = true;
            }
        }
    }
    ensure(seen)
}

fn details(book: &Opc<'_>, link: &Relation) -> Option<(&'static str, &'static str)> {
    if link.matches(book.class, "notesSlide") {
        Some(("ppt/notesSlides/notesSlide", notes::MIME))
    } else if link.matches(book.class, "comments") {
        Some(("ppt/comments/comments", classic::MIME))
    } else if link.kind == MODERN {
        Some(("ppt/comments/modernComment", modern::MIME))
    } else {
        None
    }
}

/// Notes and comments belong to one page and are never shared.
pub(crate) fn private(book: &Opc<'_>, link: &Relation) -> bool {
    details(book, link).is_some()
}

pub(crate) fn remove_private(
    book: &Opc<'_>,
    owner: &str,
    out: &mut Parts,
    removed: &mut BTreeSet<String>,
) -> Result<()> {
    for edge in book.links.get(owner).into_iter().flat_map(|m| m.values()) {
        let Some((_, mime)) = details(book, edge) else {
            continue;
        };
        let target = edge.internal(owner, book.parts)?;
        typed(book, &target, mime)?;
        owned(book, owner, &target)?;
        let child = relationship::path(&target);
        if out.contains(&child) {
            out.remove(&child)?;
            removed.insert(child);
        }
        out.remove(&target)?;
        removed.insert(target);
    }
    Ok(())
}

pub(super) fn copy_links(
    book: &Opc<'_>,
    out: &mut Parts,
    owners: (&str, &str),
    old: &str,
    new: &str,
) -> Result<()> {
    let rels = relationship::path(old);
    if !book.parts.contains(&rels) {
        return Ok(());
    }
    let doc = parse(book.xml(&rels)?)?;
    let mut edits = Edits::default();
    for node in
        children(doc.root_element()).filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
    {
        let edge = book
            .links
            .get(old)
            .and_then(|m| m.get(attr(node, "Id")?))
            .ok_or(Error::InvalidPackage)?;
        if edge.external {
            continue;
        }
        let value = xml::unqualified(node, "Target").ok_or(Error::InvalidPackage)?;
        let (raw, fragment) = edge
            .target
            .split_once('#')
            .map_or((edge.target.as_str(), ""), |(s, _)| {
                (s, &edge.target[s.len()..])
            });
        if raw.is_empty() {
            continue;
        }
        let path = relationship::resolve(old, raw)?;
        let dest = if edge.matches(book.class, "slide") && path == owners.0 {
            owners.1
        } else if path == old {
            new
        } else if raw.starts_with('/')
            || old.rsplit_once('/').map(|v| v.0) == new.rsplit_once('/').map(|v| v.0)
        {
            continue;
        } else {
            &path
        };
        edits.replace(
            value.range_value(),
            format!("/{}{}", attribute(dest)?, attribute(fragment)?),
        );
    }
    out.add(&relationship::path(new), edits.apply(doc.input_text())?)
}

pub(crate) fn copy_private(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    to: &str,
    edge: &Relation,
    number: u32,
) -> Result<Option<String>> {
    let Some((stem, mime)) = details(book, edge) else {
        return Ok(None);
    };
    let old = edge.internal(from, book.parts)?;
    typed(book, &old, mime)?;
    owned(book, from, &old)?;
    let types = parse(out.text(TYPES)?)?;
    let reserved = attach::reserved_parts(book, out, types.root_element());
    let name = (1..=u16::MAX)
        .map(|n| format!("{stem}{n}.xml"))
        .find(|path| {
            !reserved.contains(&path.to_ascii_lowercase())
                && !reserved.contains(&relationship::path(path).to_ascii_lowercase())
        })
        .ok_or(Error::Limit)?;
    let source = if edge.kind == MODERN {
        ensure(modern::part(book, from)?.as_ref() == Some(&old))?;
        modern::copy(book, &old, number)?
    } else {
        if edge.matches(book.class, "notesSlide") {
            notes::read(book, from, &old, None)?;
        }
        book.xml(&old)?.to_owned()
    };
    let mut edits = Edits::default();
    edits.append(types.root_element(), override_xml(&name, mime)?)?;
    let declarations = edits.apply(types.input_text())?;
    out.set(TYPES, declarations)?;
    out.add(&name, source)?;
    copy_links(book, out, (from, to), &old, &name)?;
    Ok(Some(name))
}
