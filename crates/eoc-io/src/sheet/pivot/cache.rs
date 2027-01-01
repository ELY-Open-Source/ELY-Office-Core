use std::sync::Arc;

use eoc_model::{Model, PivotCache, PivotItem};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::records::{ITEMS, records, value};

use super::{
    Bound, Field, PartsRef, attr, child, children, count, decode_name, extension, fields, flag,
    known, number, range, root, spend,
};
use crate::{Error, Result, opc::Opc, xml};

pub(super) fn items(
    list: Node<'_, '_>,
    system: DateSystem,
    budget: &mut usize,
) -> Result<Vec<PivotItem>> {
    if list.has_tag_name("sharedItems") {
        known(
            list,
            &[
                "count",
                "containsSemiMixedTypes",
                "containsNonDate",
                "containsDate",
                "containsString",
                "containsBlank",
                "containsMixedTypes",
                "containsNumber",
                "containsInteger",
                "minValue",
                "maxValue",
                "minDate",
                "maxDate",
                "longText",
            ],
            ITEMS,
        )?;
    } else {
        known(list, &["count"], ITEMS)?;
    }
    let mut result = Vec::new();
    for item in list.children().filter(Node::is_element) {
        spend(budget, size_of::<PivotItem>() + item.range().len())?;
        let attributes: &[&str] = if item.has_tag_name("m") {
            &["u"]
        } else {
            &["v", "u"]
        };
        known(item, attributes, &[])?;
        let stored = item.attribute("v");
        result.push(PivotItem::try_from(value(
            item.tag_name().name(),
            stored,
            system,
        )?)?);
    }
    count(list, result.len())?;
    Ok(result)
}

pub(super) fn read(
    book: &Opc<'_>,
    model: &Model,
    parts: &PartsRef,
    system: DateSystem,
    budget: &mut usize,
) -> Result<Bound> {
    let ns = book.class.sheet();
    let tree = xml::parse(book.xml(&parts.definition)?)?;
    let def = root(&tree, ns, "pivotCacheDefinition")?;
    if def.attributes().any(|a| match a.namespace() {
        Some(uri) => (uri != book.class.rel() || a.name() != "id") && !super::revision(a),
        None => !matches!(
            a.name(),
            "recordCount"
                | "saveData"
                | "refreshOnLoad"
                | "enableRefresh"
                | "createdVersion"
                | "refreshedVersion"
                | "minRefreshableVersion"
                | "refreshOnChange"
                | "invalid"
                | "refreshedBy"
                | "refreshedDate"
        ),
    }) || def.children().any(|n| {
        !n.is_text()
            && (!n.is_element()
                || n.tag_name().namespace() != Some(ns)
                || !matches!(
                    n.tag_name().name(),
                    "cacheSource" | "cacheFields" | "extLst"
                ))
    }) || flag(def, "enableRefresh")? == Some(false)
        || flag(def, "refreshOnLoad")? == Some(true)
        || flag(def, "refreshOnChange")? == Some(true)
    {
        return Err(Error::Unsupported);
    }
    if let Some(list) = child(def, "extLst")? {
        extension::check(list)?;
    }
    let input = child(def, "cacheSource")?.ok_or(Error::InvalidXml)?;
    if attr(input, "type")? != "worksheet" {
        return Err(Error::Unsupported);
    }
    known(input, &["type"], &["worksheetSource"])?;
    let sheet = child(input, "worksheetSource")?.ok_or(Error::InvalidXml)?;
    known(sheet, &["sheet", "ref"], &[])?;
    let owner = decode_name(attr(sheet, "sheet")?)?;
    let id = model.sheet_by_name(&owner).ok_or(Error::Incomplete)?;
    let source = range(id, sheet)?;
    let list = child(def, "cacheFields")?.ok_or(Error::InvalidXml)?;
    known(list, &["count"], &["cacheField"])?;
    let width = source.column_count as usize;
    let mut names = Vec::new();
    let mut fields = Vec::new();
    for (i, node) in children(list, "cacheField").enumerate() {
        known(
            node,
            &["name", "databaseField", "numFmtId"],
            &["sharedItems", "fieldGroup"],
        )?;
        let is_base = i < width;
        if flag(node, "databaseField")?.unwrap_or(true) != is_base {
            return Err(Error::Unsupported);
        }
        let format = node.attribute("numFmtId").map(number).transpose()?;
        spend(budget, size_of::<Field>() + attr(node, "name")?.len())?;
        if is_base {
            names.push(decode_name(attr(node, "name")?)?);
        }
        let raw = child(node, "sharedItems")?
            .map(|n| items(n, system, budget))
            .transpose()?
            .unwrap_or_default();
        fields.push(Field {
            source: i as u32,
            raw,
            formatted: format.is_some_and(|n| n != 0),
            ..Field::default()
        });
    }
    count(list, fields.len())?;
    if names.len() != width {
        return Err(Error::InvalidXml);
    }
    for (i, node) in children(list, "cacheField").enumerate() {
        if let Some(group) = child(node, "fieldGroup")? {
            fields::group(&mut fields, i, width, group, system, budget)?;
        } else if i >= width {
            return Err(Error::Unsupported);
        }
    }
    let cache = if let Some(path) = &parts.records
        && flag(def, "invalid")? != Some(true)
        && flag(def, "saveData")? != Some(false)
    {
        let data = records(book.xml(path)?, ns, names, &fields, system, budget)?;
        if let Some(n) = def.attribute("recordCount")
            && number(n)? as usize != data.len()
        {
            return Err(Error::InvalidXml);
        }
        data
    } else {
        PivotCache::unavailable(names)?
    };
    Ok(Bound {
        source,
        cache: Arc::new(cache),
        fields,
    })
}
