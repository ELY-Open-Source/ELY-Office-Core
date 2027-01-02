use super::{NS, Opc, TYPES, override_xml, relationship};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn attach_word_xml(
    book: &Opc<'_>,
    out: &mut Parts,
    kind: &str,
    xml: String,
) -> Result<String> {
    if book.input.app() != DocumentApp::Doc {
        return Err(Error::Unrepresentable);
    }
    let doc = parse(&xml)?;
    let root = doc.root_element().tag_name();
    let expected = match kind {
        "commentsExtended" => "commentsEx",
        "comments" => "comments",
        "header" => "hdr",
        "footer" => "ftr",
        "settings" | "styles" | "numbering" | "theme" | "footnotes" | "endnotes" => kind,
        _ => return Err(Error::Unrepresentable),
    };
    let ns = if kind == "commentsExtended" {
        relationship::COMMENT_EX_NS
    } else if kind == "theme" {
        book.class.drawing()
    } else {
        book.class.word()
    };
    if root.namespace() != Some(ns) || root.name() != expected {
        return Err(Error::InvalidXml);
    }
    let ty = if kind == "theme" {
        "application/vnd.openxmlformats-officedocument.theme+xml".to_owned()
    } else {
        format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml")
    };
    attach_part(book, out, book.main, kind, "xml", &ty, xml.into_bytes())
}

pub(crate) fn reserved_parts(book: &Opc<'_>, out: &Parts, types: Node<'_, '_>) -> BTreeSet<String> {
    let mut names: BTreeSet<_> = out.names().map(str::to_ascii_lowercase).collect();
    for node in types
        .children()
        .filter(|n| n.has_tag_name((NS, "Override")))
    {
        if let Some(path) = node.attribute("PartName") {
            names.insert(path.trim_start_matches('/').to_ascii_lowercase());
        }
    }
    // Adding a part must not accidentally repair an unrelated dangling reference.
    for (from, links) in &book.links {
        for link in links.values().filter(|link| !link.external) {
            let target = link.target.split('#').next().unwrap_or_default();
            if let Ok(name) = relationship::resolve(from, target) {
                names.insert(name.to_ascii_lowercase());
            }
        }
    }
    names
}

pub(crate) fn relationship_xml(
    class: Conformance,
    id: &str,
    path: &str,
    kind: &str,
) -> Result<String> {
    Ok(format!(
        r#"<Relationship xmlns="{}" Id="{}" Type="{}/{kind}" Target="/{}"/>"#,
        relationship::NS,
        escape(id)?,
        relationship::base(class, kind),
        escape(path)?
    ))
}

pub(crate) fn append_relationships(parts: &Parts, path: &str, links: String) -> Result<String> {
    if !parts.contains(path) {
        return Ok(format!(
            r#"<Relationships xmlns="{}">{links}</Relationships>"#,
            relationship::NS
        ));
    }
    let doc = parse(parts.text(path)?)?;
    let mut edits = Edits::default();
    edits.append(doc.root_element(), links)?;
    edits.apply(doc.input_text())
}

pub(crate) fn reserved_ids(
    out: &Parts,
    from: &str,
    rel: &str,
    rels: &str,
    reserved: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    // Row markup has no relationship attributes.
    let frame = Blocks::split(out.text(from)?, List::Rows)?.frame();
    let owner = parse(&frame)?;
    let mut ids: BTreeSet<_> = owner
        .descendants()
        .flat_map(|node| node.attributes())
        .filter(|attr| attr.namespace() == Some(rel))
        .map(|attr| attr.value().to_owned())
        .collect();
    if out.contains(rels) {
        let doc = parse(out.text(rels)?)?;
        for id in doc
            .root_element()
            .children()
            .filter_map(|n| n.attribute("Id"))
        {
            ids.insert(id.into());
        }
    } else if reserved.contains(&rels.to_ascii_lowercase()) {
        return Err(Error::Unrepresentable);
    }
    Ok(ids)
}

pub(crate) fn attach_word_hyperlinks(
    book: &Opc<'_>,
    out: &mut Parts,
    targets: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    if !targets.is_empty() && book.input.app() != DocumentApp::Doc {
        return Err(Error::Unrepresentable);
    }
    attach_hyperlinks(book, out, book.main, targets)
}

/// The part of the sheet may exist in `out` only.
pub(crate) fn attach_sheet_hyperlinks(
    book: &Opc<'_>,
    out: &mut Parts,
    sheet: &str,
    targets: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    attach_hyperlinks(book, out, sheet, targets)
}

fn attach_hyperlinks(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    targets: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    if targets.is_empty() {
        return Ok(result);
    }
    let rels = relationship::path(from);
    let types = parse(out.text(TYPES)?)?;
    let reserved = reserved_parts(book, out, types.root_element());
    let ids = reserved_ids(out, from, book.class.rel(), &rels, &reserved)?;
    if let Some(links) = book.links.get(from) {
        for (id, link) in links {
            if link.external
                && link.matches(book.class, "hyperlink")
                && targets.contains(&link.target)
            {
                result
                    .entry(link.target.clone())
                    .or_insert_with(|| id.clone());
            }
        }
    }
    let mut available = (1..=u16::MAX)
        .map(|n| format!("rIdLink{n}"))
        .filter(|id| !ids.contains(id));
    let mut added = String::new();
    for target in targets {
        if target.trim().is_empty()
            || target.starts_with('#')
            || target.chars().any(char::is_control)
        {
            return Err(Error::Unrepresentable);
        }
        if result.contains_key(target) {
            continue;
        }
        let id = available.next().ok_or(Error::Limit)?;
        let link = format!(
            r#"<Relationship xmlns="{}" Id="{id}" Type="{}/hyperlink" Target="{}" TargetMode="External"/>"#,
            relationship::NS,
            book.class.rel(),
            escape(target)?
        );
        if link.len() > MAX_EXPANDED_BYTES - added.len() {
            return Err(Error::Limit);
        }
        added.try_reserve(link.len()).map_err(|_| Error::Limit)?;
        added.push_str(&link);
        result.insert(target.clone(), id);
    }
    if !added.is_empty() {
        let data = append_relationships(out, &rels, added)?;
        let size = out
            .entries()
            .filter(|p| p.name != rels)
            .try_fold(data.len(), |n, part| {
                n.checked_add(part.size).ok_or(Error::Limit)
            })?;
        if size > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        if out.contains(&rels) {
            out.set(&rels, data)?;
        } else {
            out.add(&rels, data)?;
        }
    }
    Ok(result)
}

pub(crate) fn attach_part(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    kind: &str,
    extension: &str,
    media_type: &str,
    data: Vec<u8>,
) -> Result<String> {
    let dir = if kind == "image" {
        super::picture::directory(book)?
    } else if book.input.app() == crate::DocumentApp::Table {
        match kind {
            "table" => "xl/tables",
            "ctrlProp" => "xl/ctrlProps",
            "theme" => "xl/theme",
            "drawing" => "xl/drawings",
            "slicer" => "xl/slicers",
            "slicerCache" => "xl/slicerCaches",
            "pivotTable" => "xl/pivotTables",
            "pivotCacheDefinition" | "pivotCacheRecords" => "xl/pivotCache",
            "threadedComment" => "xl/threadedComments",
            "person" => "xl/persons",
            _ => "xl",
        }
    } else if book.input.app() == crate::DocumentApp::Show {
        match kind {
            "chart" => "ppt/charts",
            "package" => "ppt/embeddings",
            "slide" => "ppt/slides",
            "notesSlide" => "ppt/notesSlides",
            "notesMaster" => "ppt/notesMasters",
            "theme" | "themeOverride" => "ppt/theme",
            "comments" => "ppt/comments",
            "commentAuthors" | "presProps" => "ppt",
            _ => return Err(Error::Unrepresentable),
        }
    } else {
        "word"
    };
    let rels = relationship::path(from);
    let extra = if out.contains(&rels) { 1 } else { 2 };
    if out.entries().len() + extra > usize::from(u16::MAX) {
        return Err(Error::Limit);
    }
    let mut remaining = MAX_EXPANDED_BYTES
        .checked_sub(data.len())
        .ok_or(Error::Limit)?;
    for part in out.entries().filter(|p| p.name != TYPES && p.name != rels) {
        remaining = remaining.checked_sub(part.size).ok_or(Error::Limit)?;
    }
    let types = parse(out.text(TYPES)?)?;
    let root = types.root_element();
    let reserved = reserved_parts(book, out, root);
    let ids = reserved_ids(out, from, book.class.rel(), &rels, &reserved)?;
    let stem = if kind == "image" { "Image" } else { kind };
    let id = (1..=u16::MAX)
        .map(|n| format!("rId{stem}{n}"))
        .find(|id| !ids.contains(id))
        .ok_or(Error::Limit)?;
    let path = (1..=u16::MAX)
        .map(|n| format!("{dir}/{kind}{n}.{extension}"))
        .find(|path| {
            !reserved.contains(&path.to_ascii_lowercase())
                && !reserved.contains(&relationship::path(path).to_ascii_lowercase())
        })
        .ok_or(Error::Limit)?;
    let links = append_relationships(out, &rels, relationship_xml(book.class, &id, &path, kind)?)?;
    let mut edits = Edits::default();
    edits.append(root, override_xml(&path, media_type)?)?;
    let declarations = edits.apply(types.input_text())?;
    if remaining < declarations.len() + links.len() {
        return Err(Error::Limit);
    }
    out.add_bytes(&path, data)?;
    if out.contains(&rels) {
        out.set(&rels, links)?;
    } else {
        out.add(&rels, links)?;
    }
    out.set(TYPES, declarations)?;
    Ok(id)
}
