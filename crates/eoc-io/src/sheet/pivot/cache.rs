use std::sync::Arc;

use eoc_model::{CalculatedValue as Value, Model, PivotCache, PivotItem};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::{
    Bound, Field, PartsRef, attr, child, children, count, decode_name, fields, flag, index, known,
    number, range, root, spend,
};
use crate::{Error, Result, opc::Opc, xml};

const ITEMS: &[&str] = &["m", "n", "b", "d", "s", "e"];

fn value(node: Node<'_, '_>, system: DateSystem) -> Result<Value> {
    if node.has_tag_name("m") {
        known(node, &[], &[])?;
        return Ok(Value::Blank);
    }
    known(node, &["v"], &[])?;
    let s = attr(node, "v")?;
    Ok(match node.tag_name().name() {
        "s" => Value::Text(decode_name(s)?),
        "e" if !s.is_empty() => Value::Error(decode_name(s)?),
        "n" => Value::Number(xml::finite_number(s)?),
        "b" => Value::Boolean(flag(node, "v")?.ok_or(Error::InvalidXml)?),
        "d" => Value::Number(crate::odf::sheet::dates::date(s, system)?),
        _ => return Err(Error::InvalidXml),
    })
}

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
        result.push(PivotItem::try_from(value(item, system)?)?);
    }
    count(list, result.len())?;
    Ok(result)
}

fn records(
    node: Node<'_, '_>,
    names: Vec<String>,
    fields: &[Field],
    system: DateSystem,
    budget: &mut usize,
) -> Result<PivotCache> {
    known(node, &["count"], &["r"])?;
    let rows = children(node, "r").count();
    count(node, rows)?;
    let width = names.len();
    spend(
        budget,
        rows.saturating_mul(width)
            .saturating_mul(size_of::<PivotItem>()),
    )?;
    let mut iter = children(node, "r");
    let mut cells = node.children().filter(Node::is_element);
    PivotCache::from_fn(names, rows, |_, column| {
        if column == 0 {
            let row = iter.next().ok_or(Error::InvalidXml)?;
            known(row, &[], &["m", "n", "b", "d", "s", "e", "x"])?;
            cells = row.children().filter(Node::is_element);
        }
        let item = cells.next().ok_or(Error::InvalidXml)?;
        if column as usize + 1 == width && cells.next().is_some() {
            return Err(Error::InvalidXml);
        }
        if item.has_tag_name("x") {
            known(item, &["v"], &[])?;
            Ok(fields[column as usize]
                .raw
                .get(index(item, "v")?)
                .ok_or(Error::InvalidXml)?
                .value())
        } else {
            spend(budget, item.attribute("v").map_or(0, str::len))?;
            value(item, system)
        }
    })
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
        Some(uri) => uri != book.class.rel() || a.name() != "id",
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
        ),
    }) || def.children().any(|n| {
        !n.is_text()
            && (!n.is_element()
                || n.tag_name().namespace() != Some(ns)
                || !matches!(n.tag_name().name(), "cacheSource" | "cacheFields"))
    }) || flag(def, "enableRefresh")? == Some(false)
        || flag(def, "refreshOnLoad")? == Some(true)
        || flag(def, "refreshOnChange")? == Some(true)
    {
        return Err(Error::Unsupported);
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
        if flag(node, "databaseField")?.unwrap_or(true) != is_base
            || node
                .attribute("numFmtId")
                .map(number)
                .transpose()?
                .is_some_and(|n| n != 0)
        {
            return Err(Error::Unsupported);
        }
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
        let doc = xml::parse(book.xml(path)?)?;
        let data = records(
            root(&doc, ns, "pivotCacheRecords")?,
            names,
            &fields,
            system,
            budget,
        )?;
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
