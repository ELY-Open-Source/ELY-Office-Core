use super::{Opc, TYPES, attach_part, declaration, relationship};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, Parts, Result};

pub(super) fn content(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml")
}

/// Checks the content type alone. Reading the part checks the rest.
pub(super) fn declared(book: &Opc<'_>, path: &str, kind: &str) -> Result<()> {
    let types = parse(book.xml(TYPES)?)?;
    if declaration(types.root_element(), path)?.attribute("ContentType")
        != Some(content(kind).as_str())
    {
        return Err(Error::InvalidPackage);
    }
    Ok(())
}

pub(super) fn check(book: &Opc<'_>, path: &str, kind: &str, root: &str) -> Result<()> {
    declared(book, path, kind)?;
    if !parse(book.xml(path)?)?
        .root_element()
        .has_tag_name((book.class.sheet(), root))
    {
        return Err(Error::InvalidXml);
    }
    Ok(())
}

pub(crate) fn attach_sheet_table(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    xml: String,
) -> Result<String> {
    if book.input.app() != DocumentApp::Table
        || !parse(&xml)?
            .root_element()
            .has_tag_name((book.class.sheet(), "table"))
        || !parse(&Blocks::split(out.text(from)?, List::Rows)?.frame())?
            .root_element()
            .has_tag_name((book.class.sheet(), "worksheet"))
    {
        return Err(Error::InvalidPackage);
    }
    attach_part(
        book,
        out,
        from,
        "table",
        "xml",
        &content("table"),
        xml.into_bytes(),
    )
}

pub(crate) fn unlink(out: &mut Parts, from: &str, id: &str) -> Result<()> {
    let path = relationship::path(from);
    let doc = parse(out.text(&path)?)?;
    let root = doc.root_element();
    let node = root
        .children()
        .find(|n| {
            n.has_tag_name((relationship::NS, "Relationship")) && n.attribute("Id") == Some(id)
        })
        .ok_or(Error::InvalidPackage)?;
    if root.attributes().len() == 0
        && root
            .children()
            .all(|n| n == node || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()))
    {
        if let Some(kind) = parse(out.text(TYPES)?)?
            .root_element()
            .children()
            .find(|n| {
                n.has_tag_name((super::NS, "Override"))
                    && n.attribute("PartName").and_then(|s| s.strip_prefix('/')) == Some(&path)
            })
        {
            if kind.attribute("ContentType")
                != Some("application/vnd.openxmlformats-package.relationships+xml")
            {
                return Err(Error::Unrepresentable);
            }
            let mut edits = Edits::default();
            edits.replace(kind.range(), String::new());
            let updated = edits.apply(out.text(TYPES)?)?;
            out.set(TYPES, updated)?;
        }
        out.remove(&path)?;
    } else {
        let mut edits = Edits::default();
        edits.replace(node.range(), String::new());
        out.set(&path, edits.apply(doc.input_text())?)?;
    }
    Ok(())
}

pub(super) fn incoming(out: &Parts, path: &str) -> Result<Vec<(String, String)>> {
    incoming_links(&relationship::read(out)?, path)
}

pub(super) fn incoming_links(
    relations: &relationship::Relations,
    path: &str,
) -> Result<Vec<(String, String)>> {
    let mut links = Vec::new();
    for (from, entries) in relations {
        for (id, rel) in entries {
            if !rel.external {
                let target = rel.target.split('#').next().ok_or(Error::InvalidPackage)?;
                if !target.is_empty()
                    && relationship::resolve(from, target)?.eq_ignore_ascii_case(path)
                {
                    links.push((from.clone(), id.clone()));
                }
            }
        }
    }
    Ok(links)
}

pub(super) fn drop_part(out: &mut Parts, path: &str, kind: &str) -> Result<()> {
    if out.contains(&relationship::path(path)) || !incoming(out, path)?.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let types = parse(out.text(TYPES)?)?;
    let node = declaration(types.root_element(), path)?;
    if node.attribute("ContentType") != Some(content(kind).as_str()) {
        return Err(Error::InvalidPackage);
    }
    if node.has_tag_name((super::NS, "Override")) {
        let mut edits = Edits::default();
        edits.replace(node.range(), String::new());
        out.set(TYPES, edits.apply(types.input_text())?)?;
    }
    out.remove(path)
}

/// The table stays, or goes in a next step. The connection of the query always stays, as in Excel.
pub(crate) fn remove_table_query(
    book: &Opc<'_>,
    out: &mut Parts,
    table: &str,
    path: &str,
) -> Result<()> {
    check(book, path, "queryTable", "queryTable")?;
    let links = incoming(out, path)?;
    let [(from, rid)] = &links[..] else {
        return Err(Error::Unrepresentable);
    };
    if from != table {
        return Err(Error::Unrepresentable);
    }
    unlink(out, table, rid)?;
    drop_part(out, path, "queryTable")
}

pub(crate) fn remove_sheet_table(
    book: &Opc<'_>,
    out: &mut Parts,
    sheet: &str,
    rid: &str,
) -> Result<()> {
    let path = book.related(sheet, rid, "table")?;
    check(book, &path, "table", "table")?;
    if incoming(out, &path)? != [(sheet.to_owned(), rid.to_owned())]
        || out.contains(&relationship::path(&path))
    {
        return Err(Error::Unrepresentable);
    }
    unlink(out, sheet, rid)?;
    drop_part(out, &path, "table")
}
