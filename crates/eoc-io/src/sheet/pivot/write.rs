mod dictionary;
mod filters;
mod notes;
mod parts;
mod report;
mod table;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellRange, Model, Object, ObjectId, PivotField, PivotTable};
use eoc_table::format::DateSystem;

use super::{PartsRef, Reader, date_system, excel, origin, output};
use crate::opc::{Opc, pivot};
use crate::sheet::{encode_name, reference, worksheets};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result, xml};
use notes::Notes;

fn name(value: &str) -> Result<String> {
    Ok(encode_name(value)?
        .replace('\t', "&#9;")
        .replace('\n', "&#10;"))
}

fn pair(area: CellRange) -> String {
    let first = reference(area.first_row, area.first_column);
    if area.row_count == 1 && area.column_count == 1 {
        return first;
    }
    let last = reference(
        area.first_row + area.row_count - 1,
        area.first_column + area.column_count - 1,
    );
    format!("{first}:{last}")
}

fn all(model: &Model, id: ObjectId) -> &[PivotTable] {
    match model.object(id) {
        Ok(Object::Table(sheet)) => sheet.pivots(),
        _ => &[],
    }
}

fn ids(model: &Model) -> Vec<ObjectId> {
    model
        .order()
        .iter()
        .copied()
        .filter(|&id| matches!(model.object(id), Ok(Object::Table(_))))
        .collect()
}

fn changed(before: &Model, after: &Model, id: ObjectId) -> bool {
    all(before, id) != all(after, id)
        || all(after, id).iter().any(|p| {
            let source = p.layout.source.table;
            before.sheet(source).map(|s| &s.name) != after.sheet(source).map(|s| &s.name)
        })
}

fn shared(book: &Opc<'_>, links: &PartsRef) -> Result<bool> {
    let mut definitions = 0;
    let mut records = 0;
    for (from, rels) in &book.links {
        for (id, rel) in rels {
            if rel.matches(book.class, "pivotCacheDefinition")
                && from != book.main
                && book.related(from, id, "pivotCacheDefinition")? == links.definition
            {
                definitions += 1;
            }
            if rel.matches(book.class, "pivotCacheRecords")
                && Some(&book.related(from, id, "pivotCacheRecords")?) == links.records.as_ref()
            {
                records += 1;
            }
        }
    }
    Ok(definitions > 1 || records > 1)
}

fn store(
    book: &Opc<'_>,
    after: &Model,
    report: &PivotTable,
    links: &PartsRef,
    previous: Option<&PartsRef>,
    system: DateSystem,
    out: &mut Parts,
) -> Result<()> {
    let source = after
        .sheet(report.layout.source.table)
        .ok_or(Error::Unrepresentable)?;
    let data =
        eoc_table::pivot::summarize(&report.layout, &report.cache).map_err(
            |error| match error {
                eoc_table::pivot::Error::Table(eoc_model::TableError::ResourceLimit) => {
                    Error::Limit
                }
                _ => Error::Unrepresentable,
            },
        )?;
    if data.range != report.output {
        return Err(Error::Unrepresentable);
    }
    let trees = previous
        .filter(|_| report.layout.report.is_some())
        .map(|old| {
            let table = xml::parse(book.xml(&old.table)?)?;
            Ok::<_, Error>((table, xml::parse(book.xml(&old.definition)?)?))
        })
        .transpose()?;
    let notes = trees
        .as_ref()
        .filter(|(table, _)| excel(table.root_element()))
        .map(|(table, cache)| Notes::read(table.root_element(), cache.root_element()))
        .transpose()?;
    let notes = notes.as_ref();
    let maps = dictionary::build(report, system, notes)?;
    let record = links.records.as_deref().ok_or(Error::InvalidPackage)?;
    let rid = links.records_rel.as_deref().ok_or(Error::InvalidPackage)?;
    out.set(record, parts::records(book.class, report, &maps)?)?;
    out.set(
        &links.definition,
        parts::definition(book.class, report, &maps, &source.name, rid, system, notes)?,
    )?;
    let body = if report.layout.report.is_some() {
        report::definition(book.class, report, &data, &maps, links.cache_id, notes)?
    } else {
        table::definition(book.class, report, &data, &maps, links.cache_id)?
    };
    out.set(&links.table, body)?;
    Ok(())
}

// A stored order names every key. The layout may leave new keys to the sort.
fn same_order(a: &PivotField, b: &PivotField) -> bool {
    let mut left = if a.order.is_empty() {
        &b.order
    } else {
        &a.order
    }
    .clone();
    let mut right = left.clone();
    eoc_table::pivot::arrange_keys(a, &mut left);
    eoc_table::pivot::arrange_keys(b, &mut right);
    left == right
}

fn same_report(mut saved: PivotTable, report: &PivotTable) -> bool {
    let Some(texts) = &report.layout.report else {
        return saved == *report;
    };
    let layout = &mut saved.layout;
    // Texts without a cell in this state of the report cannot be read back.
    if layout.report.as_ref().map(|r| r.values_row) != Some(texts.values_row) {
        return false;
    }
    layout.report = Some(texts.clone());
    let fields =
        |l: &eoc_model::PivotLayout| [&l.rows, &l.columns, &l.pages, &l.filters].map(Vec::len);
    if fields(layout) != fields(&report.layout) {
        return false;
    }
    let pairs = [
        (&mut layout.rows, &report.layout.rows),
        (&mut layout.columns, &report.layout.columns),
        (&mut layout.pages, &report.layout.pages),
        (&mut layout.filters, &report.layout.filters),
    ];
    for (saved, expected) in pairs {
        for (saved, expected) in saved.iter_mut().zip(expected) {
            if !same_order(saved, expected) {
                return false;
            }
            saved.order.clone_from(&expected.order);
            // The selected items are a set. The file lists them in the order of the field.
            let members = |field: &PivotField| {
                let items = field.include.as_ref()?;
                Some(items.iter().cloned().collect::<BTreeSet<_>>())
            };
            if members(saved) == members(expected) {
                saved.include.clone_from(&expected.include);
            }
        }
    }
    saved == *report
}

// Verify actual worksheet relationships and typed contents together after the last change on a sheet.
fn verify(
    out: &Parts,
    sheet: &str,
    after: &Model,
    written: &[(PartsRef, &PivotTable)],
    system: DateSystem,
) -> Result<()> {
    let staged = Opc::open(out)?;
    let paths = pivot::list(&staged, sheet)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut reader = Reader {
        book: &staged,
        system,
        remaining: &mut remaining,
        caches: BTreeMap::new(),
    };
    for (links, report) in written {
        if !paths.contains(links) {
            return Err(Error::Unrepresentable);
        }
        let doc = xml::parse(staged.xml(&links.table)?)?;
        let node = doc.root_element();
        let area = output(report.output.table, node)?;
        if !same_report(reader.open(after, links, node, area)?, report) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

pub(in crate::sheet) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let current = ids(after);
    let original = ids(before);
    if !current
        .iter()
        .chain(&original)
        .any(|&id| changed(before, after, id))
    {
        return Ok(());
    }
    let system = date_system(book)?;
    let (_, paths) = worksheets(book)?;
    let latest = Opc::open(out)?;
    let (_, targets) = worksheets(&latest)?;
    if paths.len() != original.len() || targets.len() != current.len() {
        return Err(Error::Unrepresentable);
    }
    let paths: BTreeMap<_, _> = original.into_iter().zip(paths).collect();
    for (id, sheet) in current.into_iter().zip(targets) {
        if !changed(before, after, id) {
            continue;
        }
        let old = all(before, id);
        let new = all(after, id);
        let mut existing = BTreeMap::new();
        if !old.is_empty() {
            let from = paths.get(&id).ok_or(Error::Unrepresentable)?;
            for links in pivot::list(book, from)? {
                let doc = xml::parse(book.xml(&links.table)?)?;
                let base = origin(output(id, doc.root_element())?);
                if existing.insert(base, links).is_some() {
                    return Err(Error::Unrepresentable);
                }
            }
        }
        for item in old {
            if !new.iter().any(|p| p.layout.anchor == item.layout.anchor) {
                let links = existing
                    .remove(&item.layout.anchor)
                    .ok_or(Error::Unrepresentable)?;
                pivot::remove(book, out, &sheet, &links.table)?;
            }
        }
        let mut written = Vec::new();
        for item in new {
            let anchor = item.layout.anchor;
            let source = item.layout.source.table;
            let previous = old.iter().find(|p| p.layout.anchor == anchor);
            if previous == Some(item)
                && before.sheet(source).map(|s| &s.name) == after.sheet(source).map(|s| &s.name)
            {
                continue;
            }
            let mut origin = None;
            let links = if previous.is_some() {
                let parts = existing.remove(&anchor).ok_or(Error::Unrepresentable)?;
                origin = Some(parts.clone());
                if parts.records.is_none() || shared(book, &parts)? {
                    pivot::remove(book, out, &sheet, &parts.table)?;
                    pivot::attach(book, out, &sheet)?
                } else {
                    parts
                }
            } else {
                if existing.contains_key(&anchor) {
                    return Err(Error::Unrepresentable);
                }
                pivot::attach(book, out, &sheet)?
            };
            store(book, after, item, &links, origin.as_ref(), system, out)?;
            written.push((links, item));
        }
        verify(out, &sheet, after, &written, system)?;
    }
    Ok(())
}

/// Add fresh OPC relationships only after source and destination names have been materialized.
pub(in crate::sheet) fn convert(model: &Model, parts: &mut Parts) -> Result<()> {
    if model.order().iter().all(|&id| all(model, id).is_empty()) {
        return Ok(());
    }
    let mut out = parts.clone();
    let book = Opc::open(parts)?;
    let (doc, paths) = worksheets(&book)?;
    let tabs = super::child(doc.root_element(), "sheets")?.ok_or(Error::InvalidPackage)?;
    if paths.len() != model.order().len() {
        return Err(Error::Unrepresentable);
    }
    for (&id, tab) in model.order().iter().zip(super::children(tabs, "sheet")) {
        let name = super::decode_name(super::attr(tab, "name")?)?;
        if model.sheet(id).is_none_or(|sheet| sheet.name != name)
            || all(model, id).iter().any(|p| !p.cache.available())
        {
            return Err(Error::Unrepresentable);
        }
    }
    let system = date_system(&book)?;
    for (&id, path) in model.order().iter().zip(paths) {
        let reports = all(model, id);
        if reports.is_empty() {
            continue;
        }
        if !pivot::list(&book, &path)?.is_empty() {
            return Err(Error::Unrepresentable);
        }
        let mut written = Vec::new();
        for report in reports {
            let links = pivot::attach(&book, &mut out, &path)?;
            store(&book, model, report, &links, None, system, &mut out)?;
            written.push((links, report));
        }
        verify(&out, &path, model, &written, system)?;
    }
    out.check_size()?;
    *parts = out;
    Ok(())
}
