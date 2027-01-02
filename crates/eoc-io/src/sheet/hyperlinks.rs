//! ECMA-376-1 §18.3.1.47. Links keep their own markup and change only the cells they cover.
use std::collections::BTreeSet;
use std::sync::Arc;

use eoc_model::{ObjectId, SheetLink};
use roxmltree::Node;

use super::{area, child, children, reference, root, strings};
use crate::opc::{self, Opc, picture::set_attribute};
use crate::xml::{self, Edits, escape};
use crate::{Error, Parts, Result};

/// Parts of a worksheet that come after its links.
const LATER: [&str; 21] = [
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
    "AlternateContent",
];

pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    id: ObjectId,
    remaining: &mut usize,
) -> Result<Vec<SheetLink>> {
    let mut found = Vec::new();
    let Some(list) = child(sheet, "hyperlinks")? else {
        return Ok(found);
    };
    for (index, node) in children(list, "hyperlink").enumerate() {
        // One without a usable place stays in the file and covers no cell.
        let Some((rows, columns)) = node.attribute("ref").and_then(|text| area(text).ok()) else {
            continue;
        };
        let text = |name| -> Result<Option<Arc<str>>> {
            let value = node.attribute(name).map(strings::decode).transpose()?;
            Ok(value.map(Arc::from))
        };
        let address = node
            .attribute((book.class.rel(), "id"))
            .and_then(|key| book.links.get(path)?.get(key))
            .map(|link| Arc::from(link.target.as_str()));
        let link = SheetLink {
            rows,
            columns,
            address,
            location: text("location")?,
            tooltip: text("tooltip")?,
            display: text("display")?,
            origin: Some((id, index as u32)),
        };
        let texts = [&link.address, &link.location, &link.tooltip, &link.display];
        let size = texts.into_iter().flatten().map(|text| text.len());
        *remaining = remaining
            .checked_sub(size_of::<SheetLink>() + size.sum::<usize>())
            .ok_or(Error::Limit)?;
        found.push(link);
    }
    Ok(found)
}

fn bounds(link: &SheetLink) -> String {
    let first = reference(link.rows.start, link.columns.start);
    let last = reference(link.rows.end - 1, link.columns.end - 1);
    if first == last {
        first
    } else {
        format!("{first}:{last}")
    }
}

fn fresh(link: &SheetLink, id: Option<&str>, ns: &str, rel: &str) -> Result<String> {
    let mut text = format!(r#"<hyperlink xmlns="{ns}" ref="{}""#, bounds(link));
    if let Some(id) = id {
        text.push_str(&format!(r#" xmlns:r="{rel}" r:id="{}""#, escape(id)?));
    }
    for (name, value) in [
        ("location", &link.location),
        ("tooltip", &link.tooltip),
        ("display", &link.display),
    ] {
        if let Some(value) = value {
            let value = strings::encode(value)?.replace('\n', "&#10;");
            text.push_str(&format!(r#" {name}="{value}""#));
        }
    }
    text.push_str("/>");
    Ok(text)
}

/// `owner` is the worksheet whose links `xml` still holds, and `path` the part that gets the text.
pub(super) fn write(
    book: &Opc<'_>,
    (owner, path): (ObjectId, &str),
    [old, new]: [&[SheetLink]; 2],
    xml: String,
    out: &mut Parts,
) -> Result<String> {
    let own = |link: &SheetLink| link.origin.filter(|(sheet, _)| *sheet == owner);
    let same = |a: &SheetLink, b: &SheetLink| {
        a.rows == b.rows
            && a.columns == b.columns
            && own(b).is_some()
            && a.origin.map(|at| at.1) == b.origin.map(|at| at.1)
    };
    if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| same(a, b)) {
        return Ok(xml);
    }
    let addresses: BTreeSet<String> = new
        .iter()
        .filter(|link| own(link).is_none())
        .filter_map(|link| link.address.as_deref().map(str::to_owned))
        .collect();
    let ids = opc::attach_sheet_hyperlinks(book, out, path, &addresses)?;
    let (ns, rel) = (book.class.sheet(), book.class.rel());
    crate::xml::blocks::in_frame(xml, |source| {
        let doc = xml::parse(&source)?;
        let sheet = root(&doc, ns, "worksheet")?;
        let list = child(sheet, "hyperlinks")?;
        let nodes: Vec<_> = list
            .into_iter()
            .flat_map(|list| children(list, "hyperlink"))
            .collect();
        let mut edits = Edits::default();
        let mut used = BTreeSet::new();
        let mut added = String::new();
        for link in new {
            let Some((_, index)) = own(link) else {
                let id = link.address.as_deref().and_then(|address| ids.get(address));
                added.push_str(&fresh(link, id.map(String::as_str), ns, rel)?);
                continue;
            };
            let node = *nodes.get(index as usize).ok_or(Error::Unrepresentable)?;
            if used.insert(index) {
                if node.attribute("ref") != Some(bounds(link).as_str()) {
                    set_attribute(node, "ref", &bounds(link), &mut edits)?;
                }
            } else {
                let mut copy = Edits::default();
                set_attribute(node, "ref", &bounds(link), &mut copy)?;
                added.push_str(&copy.apply_node(node)?);
            }
        }
        for link in old {
            if let Some((_, index)) = link.origin
                && !used.contains(&index)
            {
                let node = nodes.get(index as usize).ok_or(Error::Unrepresentable)?;
                edits.replace(node.range(), String::new());
            }
        }
        match list {
            Some(list) if new.is_empty() && nodes.len() == old.len() => {
                let mut whole = Edits::default();
                whole.replace(list.range(), String::new());
                return whole.apply(&source);
            }
            Some(list) if !added.is_empty() => edits.append(list, added)?,
            None if !added.is_empty() => {
                let tag = format!(r#"<hyperlinks xmlns="{ns}">{added}</hyperlinks>"#);
                let later = |n: &Node<'_, '_>| LATER.contains(&n.tag_name().name());
                match sheet.children().filter(Node::is_element).find(later) {
                    Some(next) => edits.replace(next.range().start..next.range().start, tag),
                    None => edits.append(sheet, tag)?,
                }
            }
            _ => {}
        }
        edits.apply(&source)
    })
}
