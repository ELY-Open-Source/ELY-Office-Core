use super::*;
use crate::opc::Relation;

const KINDS: [&str; 10] = [
    "comments",
    "commentsExtended",
    "footnotes",
    "endnotes",
    "styles",
    "theme",
    "header",
    "footer",
    "numbering",
    "settings",
];

fn link_kind(book: &Opc<'_>, link: &Relation) -> Option<&'static str> {
    KINDS
        .into_iter()
        .find(|kind| link.matches(book.class, kind))
}

fn compare_references(old: &Opc<'_>, new: &Opc<'_>, name: &str) -> Result<()> {
    let prior = old
        .parts
        .contains(name)
        .then(|| parse(old.xml(name)?))
        .transpose()?;
    let result = parse(new.xml(name)?)?;
    fn refs<'a>(
        doc: &'a roxmltree::Document<'_>,
        book: &Opc<'_>,
        name: &str,
    ) -> Result<Vec<Reference<'a>>> {
        let mut list = Vec::new();
        for reference in references(doc, book, &BTreeSet::new(), &BTreeSet::new(), &[]) {
            if name == book.main
                && reference.namespace == Some(book.class.word())
                && reference.element == "hyperlink"
                && reference.attribute == "id"
                && book
                    .links
                    .get(name)
                    .and_then(|links| links.get(reference.id))
                    .is_some_and(|link| link.external && link.matches(book.class, "hyperlink"))
            {
                continue;
            }
            if name == book.main
                && reference.attribute == "id"
                && reference.namespace == Some(book.class.word())
                && matches!(reference.element, "headerReference" | "footerReference")
            {
                let expected = if reference.element == "headerReference" {
                    "header"
                } else {
                    "footer"
                };
                let relation = book
                    .links
                    .get(name)
                    .and_then(|edges| edges.get(reference.id))
                    .ok_or(Error::InvalidPackage)?;
                if !relation.matches(book.class, expected) {
                    return Err(Error::InvalidPackage);
                }
                relation.internal(name, book.parts)?;
            } else {
                list.push(reference);
            }
        }
        Ok(list)
    }
    let original = prior
        .as_ref()
        .map(|doc| refs(doc, old, name))
        .transpose()?
        .unwrap_or_default();
    if original != refs(&result, new, name)? {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(crate) fn check_word_structure(original: &Parts, out: &Parts) -> Result<()> {
    if original.entries().len() == out.entries().len()
        && original.names().all(|path| original.unchanged(out, path))
    {
        return Ok(());
    }
    let old = Opc::open(original)?;
    let new = Opc::open(out)?;
    if old.input != new.input
        || old.main != new.main
        || old.class != new.class
        || old.input.app() != DocumentApp::Doc
    {
        return Err(Error::Unrepresentable);
    }
    let rels = relationship::path(old.main);
    let types_doc = parse(out.text(TYPES)?)?;
    let mut added = BTreeMap::new();
    let mut writable = BTreeSet::from([old.main.to_owned()]);
    for (from, links) in &old.links {
        for (id, link) in links {
            let current = new
                .links
                .get(from)
                .and_then(|edges| edges.get(id))
                .ok_or(Error::Unrepresentable)?;
            if link.kind != current.kind
                || link.external != current.external
                || link.target != current.target
                || link.broken_link(from, original) != current.broken_link(from, out)
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    let main = parse(new.xml(new.main)?)?;
    let hyperlinks: BTreeSet<_> = main
        .descendants()
        .filter(|node| {
            node.has_tag_name((new.class.word(), "hyperlink")) && crate::xml::selected(*node)
        })
        .filter_map(|node| node.attribute((new.class.rel(), "id")))
        .collect();
    for (from, links) in &new.links {
        for (id, link) in links {
            let exists = old
                .links
                .get(from)
                .is_some_and(|edges| edges.contains_key(id));
            if from == new.main
                && !exists
                && link.external
                && link.matches(new.class, "hyperlink")
                && hyperlinks.contains(id.as_str())
            {
                continue;
            }
            let Some(kind) = link_kind(&new, link).filter(|_| from == new.main && !link.external)
            else {
                if !exists {
                    return Err(Error::Unrepresentable);
                }
                continue;
            };
            if exists && link.broken_link(from, out) {
                continue;
            }
            let path = link.internal(from, out)?;
            if !exists {
                let media = declaration(types_doc.root_element(), &path)?
                    .attribute("ContentType")
                    .ok_or(Error::InvalidPackage)?;
                let required = if kind == "theme" {
                    "application/vnd.openxmlformats-officedocument.theme+xml".into()
                } else {
                    format!(
                        "application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml"
                    )
                };
                if media != required
                    || original.contains(&path)
                    || added.insert(path.clone(), media).is_some()
                {
                    return Err(Error::Unrepresentable);
                }
            }
            if !original.unchanged(out, &path) {
                let doc = parse(out.text(&path)?)?;
                let ns = if kind == "commentsExtended" {
                    relationship::COMMENT_EX_NS
                } else if kind == "theme" {
                    new.class.drawing()
                } else {
                    new.class.word()
                };
                let tag = match kind {
                    "commentsExtended" => "commentsEx",
                    "header" => "hdr",
                    "footer" => "ftr",
                    _ => kind,
                };
                if !doc.root_element().has_tag_name((ns, tag)) {
                    return Err(Error::Unrepresentable);
                }
            }
            writable.insert(path);
        }
    }
    if types(&new, &BTreeMap::new(), Template::Keep, &added)? != original.text(TYPES)?
        || original.names().any(|p| !out.contains(p))
    {
        return Err(Error::Unrepresentable);
    }
    for name in out.names() {
        if name == TYPES || name == rels || original.unchanged(out, name) {
            continue;
        }
        if !writable.contains(name) {
            return Err(Error::Unrepresentable);
        }
        compare_references(&old, &new, name)?;
    }
    Ok(())
}
