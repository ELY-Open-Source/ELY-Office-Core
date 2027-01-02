use super::{Opc, TYPES, attach, attach_part, relationship, table};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, parse};
use crate::{Error, Parts, Result, sheet};
use std::collections::{BTreeMap, BTreeSet};

const TABLE: &str = "pivotTable";
const DEFINITION: &str = "pivotCacheDefinition";
const RECORDS: &str = "pivotCacheRecords";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PartsRef {
    pub table: String,
    pub definition: String,
    pub records: Option<String>,
    pub cache_id: u32,
    pub records_rel: Option<String>,
}

fn cache_id(node: roxmltree::Node<'_, '_>) -> Result<u32> {
    node.attribute("cacheId")
        .ok_or(Error::InvalidXml)?
        .parse()
        .map_err(|_| Error::InvalidXml)
}

fn caches(book: &Opc<'_>) -> Result<BTreeMap<u32, String>> {
    let tree = parse(book.xml(book.main)?)?;
    let mut ids = BTreeMap::new();
    let mut paths = BTreeSet::new();
    if let Some(list) = sheet::child(tree.root_element(), "pivotCaches")? {
        for node in sheet::children(list, "pivotCache") {
            let id = node
                .attribute((book.class.rel(), "id"))
                .ok_or(Error::InvalidPackage)?;
            let path = book.related(book.main, id, DEFINITION)?;
            if !paths.insert(path) || ids.insert(cache_id(node)?, id.to_owned()).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
    }
    Ok(ids)
}

pub(crate) fn list(book: &Opc<'_>, sheet: &str) -> Result<Vec<PartsRef>> {
    let mut output = Vec::new();
    let mut seen = BTreeSet::new();
    let Some(links) = book.links.get(sheet) else {
        return Ok(output);
    };
    if !links.values().any(|rel| rel.matches(book.class, TABLE)) {
        return Ok(output);
    }
    let cache_ids = caches(book)?;
    for rel in links.values().filter(|rel| rel.matches(book.class, TABLE)) {
        let path = rel.internal(sheet, book.parts)?;
        if !seen.insert(path.clone()) {
            return Err(Error::InvalidPackage);
        }
        if book.parts.absent(&path) {
            continue;
        }
        table::check(book, &path, TABLE, "pivotTableDefinition")?;
        let xml = parse(book.xml(&path)?)?;
        let cache_id = cache_id(xml.root_element())?;
        let id = cache_ids.get(&cache_id).ok_or(Error::InvalidPackage)?;
        let definition = book.related(book.main, id, DEFINITION)?;
        if book.single_related(&path, DEFINITION)?.as_ref() != Some(&definition) {
            return Err(Error::InvalidPackage);
        }
        table::check(book, &definition, DEFINITION, DEFINITION)?;
        let definition_xml = parse(book.xml(&definition)?)?;
        let records_rel = definition_xml
            .root_element()
            .attribute((book.class.rel(), "id"))
            .map(str::to_owned);
        let records = records_rel
            .as_deref()
            .map(|r| book.related(&definition, r, RECORDS))
            .transpose()?;
        let lost = records
            .as_ref()
            .is_some_and(|records| book.parts.absent(records));
        if !lost
            && !book.parts.absent(&definition)
            && book.single_related(&definition, RECORDS)? != records
        {
            return Err(Error::InvalidPackage);
        }
        if let Some(records) = records.as_ref().filter(|_| !lost) {
            table::declared(book, records, RECORDS)?;
        }
        output.push(PartsRef {
            table: path,
            definition,
            // Excel opens a report whose records are gone, and so does a definition that names none.
            records: records.filter(|_| !lost),
            cache_id,
            records_rel,
        });
    }
    Ok(output)
}

fn allocate(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    kind: &str,
    xml: String,
) -> Result<(String, String)> {
    let id = attach_part(
        book,
        out,
        from,
        kind,
        "xml",
        &table::content(kind),
        xml.into_bytes(),
    )?;
    let all = relationship::read(out)?;
    let path = all
        .get(from)
        .and_then(|m| m.get(&id))
        .ok_or(Error::InvalidPackage)?
        .internal(from, out)?;
    Ok((id, path))
}

fn index_cache(book: &Opc<'_>, out: &mut Parts, id: &str, key: u32) -> Result<()> {
    let ns = book.class.sheet();
    let rel = book.class.rel();
    let text = out.text(book.main)?;
    let doc = parse(text)?;
    let root = doc.root_element();
    let mut edits = Edits::default();
    let item = format!(r#"<pivotCache xmlns="{ns}" xmlns:r="{rel}" cacheId="{key}" r:id="{id}"/>"#);
    if let Some(list) = sheet::child(root, "pivotCaches")? {
        edits.append(list, item)?;
    } else {
        let list = format!(r#"<pivotCaches xmlns="{ns}">{item}</pivotCaches>"#);
        if let Some(next) = root.children().find(|n| {
            n.tag_name().namespace() == Some(ns)
                && matches!(
                    n.tag_name().name(),
                    "smartTagPr"
                        | "smartTagTypes"
                        | "webPublishing"
                        | "fileRecoveryPr"
                        | "webPublishObjects"
                        | "extLst"
                )
        }) {
            let pos = next.range().start;
            edits.replace(pos..pos, list);
        } else {
            edits.append(root, list)?;
        }
    }
    out.set(book.main, edits.apply(text)?)
}

pub(crate) fn attach(book: &Opc<'_>, out: &mut Parts, sheet: &str) -> Result<PartsRef> {
    let ns = book.class.sheet();
    if !parse(&Blocks::split(out.text(sheet)?, List::Rows)?.frame())?
        .root_element()
        .has_tag_name((ns, "worksheet"))
    {
        return Err(Error::InvalidPackage);
    }
    let cache = cache(book, out)?;
    join(book, out, sheet, &cache)
}

/// Adds the empty parts of a cache that no report uses yet.
pub(crate) fn cache(book: &Opc<'_>, out: &mut Parts) -> Result<PartsRef> {
    let ns = book.class.sheet();
    let current = Opc::open(out)?;
    // Caches without a report stand in extensions of the workbook.
    let main = parse(current.xml(current.main)?)?;
    let all = main
        .descendants()
        .filter(|n| n.has_tag_name((ns, "pivotCache")));
    let ids = all.map(cache_id).collect::<Result<BTreeSet<_>>>()?;
    let cache_id = (1..=u32::from(u16::MAX))
        .find(|key| !ids.contains(key))
        .ok_or(Error::Limit)?;
    let (rid, definition) = allocate(
        book,
        out,
        book.main,
        DEFINITION,
        format!(r#"<pivotCacheDefinition xmlns="{ns}"/>"#),
    )?;
    let (records_rel, records) = allocate(
        book,
        out,
        &definition,
        RECORDS,
        format!(r#"<pivotCacheRecords xmlns="{ns}"/>"#),
    )?;
    index_cache(book, out, &rid, cache_id)?;
    Ok(PartsRef {
        table: String::new(),
        definition,
        cache_id,
        records: Some(records),
        records_rel: Some(records_rel),
    })
}

/// Adds the part of a further report to a cache that is in the package.
pub(crate) fn join(
    book: &Opc<'_>,
    out: &mut Parts,
    sheet: &str,
    cache: &PartsRef,
) -> Result<PartsRef> {
    let ns = book.class.sheet();
    let cache_id = cache.cache_id;
    let (_, table) = allocate(
        book,
        out,
        sheet,
        TABLE,
        format!(r#"<pivotTableDefinition xmlns="{ns}" cacheId="{cache_id}"/>"#),
    )?;
    let path = relationship::path(&table);
    let types = parse(out.text(TYPES)?)?;
    let reserved = attach::reserved_parts(book, out, types.root_element());
    let existing = attach::reserved_ids(out, &table, book.class.rel(), &path, &reserved)?;
    let id = (1..=u16::MAX)
        .map(|i| format!("rId{i}"))
        .find(|id| !existing.contains(id))
        .ok_or(Error::Limit)?;
    let link = attach::relationship_xml(book.class, &id, &cache.definition, DEFINITION)?;
    out.add(&path, attach::append_relationships(out, &path, link)?)?;
    Ok(PartsRef {
        table,
        ..cache.clone()
    })
}

fn unindex(book: &Opc<'_>, out: &mut Parts, cache: u32) -> Result<()> {
    let doc = parse(out.text(book.main)?)?;
    let list = sheet::child(doc.root_element(), "pivotCaches")?.ok_or(Error::InvalidPackage)?;
    let node = sheet::children(list, "pivotCache")
        .find(|n| cache_id(*n) == Ok(cache))
        .ok_or(Error::InvalidPackage)?;
    let bounds = if list.attributes().len() == 0
        && list
            .children()
            .all(|n| n == node || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()))
    {
        list.range()
    } else {
        node.range()
    };
    let mut edits = Edits::default();
    edits.replace(bounds, String::new());
    out.set(book.main, edits.apply(doc.input_text())?)
}

pub(crate) fn remove(book: &Opc<'_>, out: &mut Parts, sheet: &str, table: &str) -> Result<()> {
    let current = Opc::open(out)?;
    let entry = list(&current, sheet)?
        .into_iter()
        .find(|p| p.table == table)
        .ok_or(Error::InvalidPackage)?;
    let incoming = table::incoming(out, table)?;
    let [(owner, id)] = incoming.as_slice() else {
        return Err(Error::Unrepresentable);
    };
    if owner != sheet {
        return Err(Error::Unrepresentable);
    }
    let Some(links) = current.links.get(table) else {
        return Err(Error::InvalidPackage);
    };
    if links.len() != 1 {
        return Err(Error::Unrepresentable);
    }
    let link = links.keys().next().ok_or(Error::InvalidPackage)?.to_owned();
    let ids = caches(&current)?;
    let cache_rel = ids.get(&entry.cache_id).ok_or(Error::InvalidPackage)?;
    table::unlink(out, sheet, id)?;
    table::unlink(out, table, &link)?;
    table::drop_part(out, table, TABLE)?;
    if table::incoming(out, &entry.definition)? != [(book.main.to_owned(), cache_rel.clone())] {
        return Ok(());
    }
    if let Some(records) = &entry.records {
        let id = entry.records_rel.as_deref().ok_or(Error::InvalidPackage)?;
        table::unlink(out, &entry.definition, id)?;
        if table::incoming(out, records)?.is_empty() {
            table::drop_part(out, records, RECORDS)?;
        }
    }
    unindex(book, out, entry.cache_id)?;
    table::unlink(out, book.main, cache_rel)?;
    table::drop_part(out, &entry.definition, DEFINITION)
}
