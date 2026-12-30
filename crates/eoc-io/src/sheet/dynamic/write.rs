use super::{Catalog, EXT, MIME, Metadata, ORDER, REL, TYPE, XDA, attr, child, children, path};
use crate::opc::{self, Opc};
use crate::sheet::update::insert_attr;
use crate::xml::{self, Edits};
use crate::{Error, Parts, Result};
use roxmltree::Node;

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

// XLDAPR uses cell metadata. Each fragment binds its namespace even under a prefixed parent.
fn type_xml(ns: &str) -> String {
    format!(
        r#"<metadataType xmlns="{ns}" name="{TYPE}" minSupportedVersion="120000" copy="1" pasteAll="1" pasteValues="1" merge="1" splitFirst="1" rowColShift="1" clearFormats="1" clearComments="1" assign="1" coerce="1" cellMeta="1"/>"#
    )
}

fn properties_xml(ns: &str) -> String {
    format!(
        r#"<bk xmlns="{ns}"><extLst><ext uri="{EXT}"><xda:dynamicArrayProperties xmlns:xda="{XDA}" fDynamic="1" fCollapsed="0"/></ext></extLst></bk>"#
    )
}

fn append(node: Node<'_, '_>, size: usize, item: String, edits: &mut Edits) -> Result<()> {
    let count = (size + 1).to_string();
    if let Some(attr) = xml::unqualified(node, "count") {
        edits.replace(attr.range_value(), count);
    } else {
        insert_attr(edits, node, format!(r#" count="{count}""#))?;
    }
    if let Some(end) = child(node, "extLst")? {
        let at = end.range().start;
        edits.replace(at..at, item);
        Ok(())
    } else {
        edits.append(node, item)
    }
}

fn insert(
    root: Node<'_, '_>,
    name: &str,
    element: String,
    tail: &mut String,
    edits: &mut Edits,
) -> Result<()> {
    let index = ORDER
        .iter()
        .position(|&key| key == name)
        .ok_or(Error::InvalidXml)?;
    let ns = root.tag_name().namespace();
    if let Some(next) = root.children().find(|n| {
        n.tag_name().namespace() == ns && ORDER[index + 1..].contains(&n.tag_name().name())
    }) {
        let at = next.range().start;
        edits.replace(at..at, element);
    } else {
        tail.push_str(&element);
    }
    Ok(())
}

fn extend(root: Node<'_, '_>, catalog: &Catalog, ns: &str) -> Result<String> {
    // An insertion in only one compatibility branch would leave different cell index spaces.
    if root
        .descendants()
        .any(|n| n.has_tag_name((MC, "AlternateContent")))
    {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    let mut tail = String::new();
    let t = if let Some(t) = catalog.dynamic_type {
        t
    } else {
        let item = type_xml(ns);
        if let Some(types) = child(root, "metadataTypes")? {
            append(types, catalog.type_count as usize, item, &mut edits)?;
        } else {
            let section =
                format!(r#"<metadataTypes xmlns="{ns}" count="1">{item}</metadataTypes>"#);
            insert(root, "metadataTypes", section, &mut tail, &mut edits)?;
        }
        catalog.type_count + 1
    };
    let v = if let Some(i) = catalog.properties.iter().position(|&active| active) {
        i
    } else {
        let item = properties_xml(ns);
        if let Some(future) =
            children(root, "futureMetadata").find(|n| attr(*n, "name") == Some(TYPE))
        {
            append(future, catalog.properties.len(), item, &mut edits)?;
        } else {
            let section = format!(
                r#"<futureMetadata xmlns="{ns}" name="{TYPE}" count="1">{item}</futureMetadata>"#
            );
            insert(root, "futureMetadata", section, &mut tail, &mut edits)?;
        }
        catalog.properties.len()
    };
    let item = format!(r#"<bk xmlns="{ns}"><rc t="{t}" v="{v}"/></bk>"#);
    if let Some(cells) = child(root, "cellMetadata")? {
        append(cells, catalog.cells.len(), item, &mut edits)?;
    } else {
        let section = format!(r#"<cellMetadata xmlns="{ns}" count="1">{item}</cellMetadata>"#);
        insert(root, "cellMetadata", section, &mut tail, &mut edits)?;
    }
    if !tail.is_empty() {
        edits.append(root, tail)?;
    }
    edits.apply(root.document().input_text())
}

pub(super) fn ensure(out: &mut Parts) -> Result<u32> {
    let book = Opc::open(out)?;
    let ns = book.class.sheet();
    let target = path(&book)?;
    let empty = format!(r#"<metadata xmlns="{ns}"/>"#);
    let source = match &target {
        Some(name) => book.xml(name)?,
        None => &empty,
    };
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let catalog = Catalog::parse(root, ns)?;
    if let Some(i) = catalog.cells.iter().position(|&active| active) {
        return Ok(i as u32 + 1);
    }
    let updated = extend(root, &catalog, ns)?;
    let mut next = out.clone();
    if let Some(name) = target {
        next.set(&name, updated)?;
    } else {
        opc::attach_part(
            &book,
            &mut next,
            book.main,
            REL,
            "xml",
            MIME,
            updated.into_bytes(),
        )?;
    }
    next.check_size()?;
    let result = Metadata::read(&Opc::open(&next)?)?;
    if result.cells.len() != catalog.cells.len() + 1
        || !result.cells.starts_with(&catalog.cells)
        || result.cells.last() != Some(&true)
    {
        return Err(Error::Unrepresentable);
    }
    *out = next;
    Ok(result.cells.len() as u32)
}
