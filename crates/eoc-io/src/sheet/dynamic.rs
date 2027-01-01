//! ECMA-376-1 §§12.3.10, 18.9 and MS-XLSX §§2.2.4.4, 2.6.208.
use roxmltree::Node;

use super::{child, children, constraints::flag};
use crate::opc::{self, Opc};
use crate::{Conformance, Error, Parts, Result, xml};

mod rich;
#[cfg(test)]
mod tests;
mod write;

const REL: &str = "sheetMetadata";
const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml";
const TYPE: &str = "XLDAPR";
const EXT: &str = "{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}";
const XDA: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray";
const ORDER: [&str; 7] = [
    "metadataTypes",
    "metadataStrings",
    "mdxMetadata",
    "futureMetadata",
    "cellMetadata",
    "valueMetadata",
    "extLst",
];

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    xml::unqualified(node, key).map(|a| a.value())
}

fn unsigned(node: Node<'_, '_>, key: &str) -> Result<u32> {
    attr(node, key)
        .ok_or(Error::InvalidXml)?
        .trim_ascii()
        .parse()
        .map_err(|_| Error::InvalidXml)
}

fn count(node: Node<'_, '_>, actual: usize) -> Result<()> {
    if attr(node, "count").is_some() && unsigned(node, "count")? as usize != actual {
        return Err(Error::InvalidXml);
    }
    Ok(())
}

fn path(book: &Opc<'_>) -> Result<Option<String>> {
    let target = book.single_related(book.main, REL)?;
    let other = match book.class {
        Conformance::Strict => Conformance::Transitional,
        Conformance::Transitional => Conformance::Strict,
    };
    for (source, links) in &book.links {
        if links.values().any(|link| {
            link.matches(other, REL) || source != book.main && link.matches(book.class, REL)
        }) {
            return Err(Error::InvalidPackage);
        }
    }
    let types = xml::parse(book.xml(opc::TYPES)?)?;
    let root = types.root_element();
    if let Some(name) = &target
        && attr(opc::declaration(root, name)?, "ContentType") != Some(MIME)
    {
        return Err(Error::InvalidPackage);
    }
    for item in root
        .children()
        .filter(|n| n.has_tag_name((opc::NS, "Override")))
    {
        if attr(item, "ContentType") == Some(MIME)
            && (target.is_none()
                || attr(item, "PartName").and_then(|s| s.strip_prefix('/')) != target.as_deref())
        {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(target)
}

fn active(block: Node<'_, '_>) -> Result<bool> {
    let Some(list) = child(block, "extLst")? else {
        return Ok(false);
    };
    let mut dynamic = None;
    for ext in children(list, "ext") {
        if !attr(ext, "uri").is_some_and(|s| s.eq_ignore_ascii_case(EXT)) {
            continue;
        }
        let mut payload = xml::children(ext).filter(Node::is_element);
        let marker = payload.next().ok_or(Error::InvalidXml)?;
        if dynamic.is_some()
            || payload.next().is_some()
            || !marker.has_tag_name((XDA, "dynamicArrayProperties"))
            || flag(marker, "fCollapsed")? == Some(true)
        {
            return Err(Error::InvalidXml);
        }
        dynamic = Some(flag(marker, "fDynamic")? == Some(true));
    }
    Ok(dynamic.unwrap_or(false))
}

struct Catalog {
    type_count: u32,
    dynamic_type: Option<u32>,
    properties: Vec<bool>,
    cells: Vec<bool>,
}

impl Catalog {
    fn parse(root: Node<'_, '_>, ns: &str) -> Result<Self> {
        if !root.has_tag_name((ns, "metadata")) {
            return Err(Error::InvalidXml);
        }
        let mut previous = None;
        for item in xml::children(root).filter(|n| n.tag_name().namespace() == Some(ns)) {
            let name = item.tag_name().name();
            let index = ORDER
                .iter()
                .position(|&key| key == name)
                .ok_or(Error::Unsupported)?;
            if previous.is_some_and(|i| i > index || i == index && name != "futureMetadata") {
                return Err(Error::InvalidXml);
            }
            previous = Some(index);
        }
        let mut dynamic_type = None;
        let mut type_count = 0;
        if let Some(types) = child(root, "metadataTypes")? {
            for item in children(types, "metadataType") {
                type_count += 1;
                let name = attr(item, "name").ok_or(Error::InvalidXml)?;
                if name == TYPE {
                    unsigned(item, "minSupportedVersion")?;
                    if dynamic_type.replace(type_count).is_some()
                        || flag(item, "cellMeta")? != Some(true)
                    {
                        return Err(Error::InvalidXml);
                    }
                }
            }
            if type_count == 0 {
                return Err(Error::InvalidXml);
            }
            count(types, type_count as usize)?;
        }
        let mut found = false;
        let mut properties = Vec::new();
        for future in children(root, "futureMetadata") {
            if attr(future, "name").ok_or(Error::InvalidXml)? != TYPE {
                continue;
            }
            if found || dynamic_type.is_none() {
                return Err(Error::InvalidXml);
            }
            found = true;
            for block in children(future, "bk") {
                properties.push(active(block)?);
            }
            count(future, properties.len())?;
        }
        let mut result = Self {
            type_count,
            dynamic_type,
            properties,
            cells: Vec::new(),
        };
        if let Some(list) = child(root, "cellMetadata")? {
            for block in children(list, "bk") {
                let dedicated = result.dedicated(block)?;
                result.cells.push(dedicated);
            }
            if result.cells.is_empty() {
                return Err(Error::InvalidXml);
            }
            count(list, result.cells.len())?;
        }
        Ok(result)
    }

    // A second record in the block would copy unrelated semantics to a new anchor.
    fn dedicated(&self, block: Node<'_, '_>) -> Result<bool> {
        let mut records = 0;
        let mut active = None;
        for record in children(block, "rc") {
            records += 1;
            let id = unsigned(record, "t")?;
            let v = unsigned(record, "v")?;
            if id == 0 || id > self.type_count {
                return Err(Error::InvalidXml);
            }
            if self.dynamic_type == Some(id) {
                let property = *self.properties.get(v as usize).ok_or(Error::InvalidXml)?;
                if active.replace(property).is_some() {
                    return Err(Error::InvalidXml);
                }
            }
        }
        if records == 0 {
            return Err(Error::InvalidXml);
        }
        Ok(records == 1 && active == Some(true))
    }
}

pub(super) struct Metadata {
    ns: &'static str,
    cells: Vec<bool>,
    errors: Vec<Option<&'static str>>,
}

impl Metadata {
    pub(super) fn read(book: &Opc<'_>) -> Result<Self> {
        let ns = book.class.sheet();
        let (cells, errors) = match path(book)? {
            Some(target) => {
                let doc = xml::parse(book.xml(&target)?)?;
                let root = doc.root_element();
                (Catalog::parse(root, ns)?.cells, rich::errors(book, root)?)
            }
            None => Default::default(),
        };
        Ok(Self { ns, cells, errors })
    }

    // MS-OI29500 §2.1.590: Office uses a one-based cm. rc/@t is one-based and rc/@v is zero-based.
    pub(super) fn dynamic(&self, cell: Node<'_, '_>) -> Result<bool> {
        if !cell.has_tag_name((self.ns, "c"))
            || attr(cell, "cm").is_none()
            || !child(cell, "f")?.is_some_and(|f| attr(f, "t") == Some("array"))
        {
            return Ok(false);
        }
        let index = unsigned(cell, "cm")?
            .checked_sub(1)
            .ok_or(Error::InvalidXml)?;
        let dynamic = *self.cells.get(index as usize).ok_or(Error::InvalidXml)?;
        Ok(dynamic && self.plain(cell)?)
    }

    /// The error behind a stored #VALUE!, for example #SPILL!.
    pub(super) fn error(&self, cell: Node<'_, '_>) -> Result<Option<&'static str>> {
        if attr(cell, "vm").is_none() || attr(cell, "t") != Some("e") {
            return Ok(None);
        }
        let index = unsigned(cell, "vm")?
            .checked_sub(1)
            .ok_or(Error::InvalidXml)?;
        Ok(self.errors.get(index as usize).copied().flatten())
    }

    /// False for rich content that is not an error, for example a picture.
    pub(super) fn plain(&self, cell: Node<'_, '_>) -> Result<bool> {
        Ok(attr(cell, "vm").is_none() || self.error(cell)?.is_some())
    }
}

pub(super) fn ensure(out: &mut Parts) -> Result<u32> {
    write::ensure(out)
}
