//! MS-XLSX rich values. Errors newer than Excel 2007 are stored as #VALUE! with a rich value behind it.
use super::{Error, Node, Opc, Result, attr, child, children, count, unsigned, xml};

const TYPE: &str = "XLRICHVALUE";
const EXT: &str = "{3e2802c4-a4d2-4d8b-9148-e3be6c30e623}";
const NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata";
const VALUES: &str = "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValue";
const SHAPES: &str =
    "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValueStructure";

fn code(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "8" => "#SPILL!",
        "9" => "#CONNECT!",
        "10" => "#BLOCKED!",
        "11" => "#UNKNOWN!",
        "12" => "#FIELD!",
        "13" => "#CALC!",
        _ => return None,
    })
}

fn linked<'a>(book: &'a Opc<'_>, kind: &str) -> Result<Option<&'a str>> {
    let mut links = book
        .links
        .get(book.main)
        .into_iter()
        .flat_map(|links| links.values())
        .filter(|link| link.kind == kind);
    let Some(link) = links.next() else {
        return Ok(None);
    };
    if links.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    book.xml(&link.internal(book.main, book.parts)?).map(Some)
}

// The place of errorType within each structure that describes an error.
fn shapes(source: &str) -> Result<Vec<Option<usize>>> {
    let doc = xml::parse(source)?;
    Ok(children(doc.root_element(), "s")
        .map(|shape| {
            (attr(shape, "t") == Some("_error"))
                .then(|| children(shape, "k").position(|key| attr(key, "n") == Some("errorType")))
                .flatten()
        })
        .collect())
}

fn values(source: &str, shapes: &[Option<usize>]) -> Result<Vec<Option<&'static str>>> {
    let doc = xml::parse(source)?;
    children(doc.root_element(), "rv")
        .map(|value| {
            let shape = unsigned(value, "s")? as usize;
            Ok(shapes
                .get(shape)
                .copied()
                .flatten()
                .and_then(|place| children(value, "v").nth(place)?.text())
                .and_then(|kind| code(kind.trim())))
        })
        .collect()
}

fn record(block: Node<'_, '_>) -> Result<Option<usize>> {
    let Some(list) = child(block, "extLst")? else {
        return Ok(None);
    };
    for ext in children(list, "ext") {
        if attr(ext, "uri").is_some_and(|uri| uri.eq_ignore_ascii_case(EXT))
            && let Some(link) = xml::children(ext).find(|n| n.has_tag_name((NS, "rvb")))
        {
            return Ok(Some(unsigned(link, "i")? as usize));
        }
    }
    Ok(None)
}

/// One entry for each value of the one-based vm. None is rich content other than an error.
pub(super) fn errors(book: &Opc<'_>, root: Node<'_, '_>) -> Result<Vec<Option<&'static str>>> {
    let Some(list) = child(root, "valueMetadata")? else {
        return Ok(Vec::new());
    };
    let kind = child(root, "metadataTypes")?.and_then(|types| {
        children(types, "metadataType").position(|item| attr(item, "name") == Some(TYPE))
    });
    let known = match (linked(book, SHAPES)?, linked(book, VALUES)?) {
        (Some(described), Some(stored)) => values(stored, &shapes(described)?)?,
        _ => Vec::new(),
    };
    let records = children(root, "futureMetadata")
        .find(|list| attr(*list, "name") == Some(TYPE))
        .map(|list| children(list, "bk").map(record).collect::<Result<Vec<_>>>())
        .transpose()?
        .unwrap_or_default();
    let mut found = Vec::new();
    for block in children(list, "bk") {
        let mut entries = children(block, "rc");
        let error = match (entries.next(), entries.next()) {
            (Some(only), None) if Some(unsigned(only, "t")? as usize) == kind.map(|i| i + 1) => {
                records
                    .get(unsigned(only, "v")? as usize)
                    .copied()
                    .flatten()
                    .and_then(|index| known.get(index).copied().flatten())
            }
            _ => None,
        };
        found.push(error);
    }
    count(list, found.len())?;
    Ok(found)
}
