mod dictionary;
mod filters;
mod notes;
mod parts;
mod report;
mod table;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{CellRange, Model, Object, ObjectId, PivotField, PivotGroup, PivotTable};
use eoc_table::format::DateSystem;

use super::show::Formats;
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

/// How many reports of the package use a cache part.
fn users(book: &Opc<'_>, definition: &str) -> Result<usize> {
    let mut count = 0;
    for (from, rels) in &book.links {
        for (id, rel) in rels {
            if rel.matches(book.class, "pivotCacheDefinition")
                && from != book.main
                && book.related(from, id, "pivotCacheDefinition")? == definition
            {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// A report of the workbook, with the parts it had in the file.
struct Job<'a> {
    sheet: &'a str,
    report: &'a PivotTable,
    old: Option<PartsRef>,
    changed: bool,
}

/// Reports that share a cache in memory share one in the file, unless their groups differ.
fn grouped<'j, 'a>(jobs: &'j [Job<'a>]) -> Vec<Vec<&'j Job<'a>>> {
    let mut groups = Vec::<Vec<&Job<'_>>>::new();
    for job in jobs {
        let joins = |other: &&Job<'_>| {
            let (a, b) = (job.report, other.report);
            Arc::ptr_eq(&a.cache, &b.cache)
                && a.layout.same_source(&b.layout)
                && dictionary::compatible(a, b)
        };
        match groups.iter_mut().find(|group| group.iter().all(joins)) {
            Some(group) => group.push(job),
            None => groups.push(vec![job]),
        }
    }
    groups
}

/// Writes the changed reports and returns the parts of each. `removed` has the cache parts of deleted reports.
fn place<'a>(
    book: &Opc<'_>,
    after: &Model,
    jobs: &[Job<'a>],
    removed: &[String],
    system: DateSystem,
    out: &mut Parts,
) -> Result<Vec<(&'a str, PartsRef, &'a PivotTable)>> {
    let mut written = Vec::new();
    for mut group in grouped(jobs) {
        if !group.iter().any(|job| job.changed) {
            continue;
        }
        let on = |job: &Job<'_>, cache: &PartsRef| {
            let old = job.old.as_ref();
            old.is_some_and(|old| old.definition == cache.definition)
        };
        let mut olds = group.iter().filter_map(|job| job.old.as_ref());
        let mut cache = olds.find(|old| old.records.is_some()).cloned();
        if let Some(own) = &cache {
            let known = group.iter().filter(|job| on(job, own)).count()
                + removed
                    .iter()
                    .filter(|path| **path == own.definition)
                    .count();
            // A report that is not in this group still needs the part as it is.
            if known != users(book, &own.definition)? {
                cache = None;
            }
        }
        group.retain(|job| job.changed || cache.as_ref().is_some_and(|cache| on(job, cache)));
        let mut links = Vec::new();
        for job in &group {
            if let (Some(own), Some(old)) = (&cache, &job.old)
                && on(job, own)
            {
                links.push(old.clone());
                continue;
            }
            if let Some(old) = &job.old {
                pivot::remove(book, out, job.sheet, &old.table)?;
            }
            let parts = match &cache {
                Some(cache) => pivot::join(book, out, job.sheet, cache)?,
                None => pivot::attach(book, out, job.sheet)?,
            };
            cache.get_or_insert_with(|| parts.clone());
            links.push(parts);
        }
        store(book, after, &group, &links, system, out)?;
        let parts = group.iter().zip(links);
        written.extend(parts.map(|(job, links)| (job.sheet, links, job.report)));
    }
    Ok(written)
}

/// Writes the records of a report for objects that go on without it, and returns the part.
pub(in crate::sheet) fn detached(
    book: &Opc<'_>,
    after: &Model,
    report: &PivotTable,
    out: &mut Parts,
) -> Result<String> {
    let system = date_system(&Opc::open(out)?)?;
    let links = pivot::cache(book, out)?;
    let maps = dictionary::build(&[report], system, None)?;
    let formats = Formats::read(&Opc::open(out)?, system)?;
    filed(
        (book, after, system),
        (report, &maps[0], &links),
        &formats,
        None,
        out,
    )?;
    Ok(links.definition)
}

/// Writes the definition and the records of a cache.
fn filed(
    (book, after, system): (&Opc<'_>, &Model, DateSystem),
    (first, maps, links): (&PivotTable, &dictionary::Fields<'_>, &PartsRef),
    formats: &Formats,
    stored: Option<&Notes<'_, '_>>,
    out: &mut Parts,
) -> Result<()> {
    let source = match &first.layout.lost {
        // Without the name of a worksheet the source has one of its own.
        Some(lost) => lost.sheet.as_deref().unwrap_or_default(),
        None => {
            let sheet = after.sheet(first.layout.source.table);
            sheet.ok_or(Error::Unrepresentable)?.name.as_str()
        }
    };
    let record = links.records.as_deref().ok_or(Error::InvalidPackage)?;
    let rid = links.records_rel.as_deref().ok_or(Error::InvalidPackage)?;
    out.set(record, parts::records(book.class, first, maps)?)?;
    let formats = (system, formats);
    let text = parts::definition(book.class, first, maps, source, rid, formats, stored)?;
    out.set(&links.definition, text)
}

/// Writes one cache part and the parts of all reports on it.
fn store(
    book: &Opc<'_>,
    after: &Model,
    jobs: &[&Job<'_>],
    links: &[PartsRef],
    system: DateSystem,
    out: &mut Parts,
) -> Result<()> {
    // Excel would write over the cells beside a report that lacks rows. Only the file that has it keeps it.
    let lacks = |job: &&Job<'_>| job.report.layout.tight || job.report.layout.close;
    if jobs.iter().any(|job| lacks(job) && job.old.is_none()) {
        return Err(Error::Unrepresentable);
    }
    let first = jobs[0].report;
    let mut trees = Vec::new();
    for job in jobs {
        let old = job.old.as_ref();
        let old = old.filter(|_| job.report.layout.report.is_some());
        trees.push(match old {
            Some(old) => {
                let table = xml::parse(book.xml(&old.table)?)?;
                Some((table, xml::parse(book.xml(&old.definition)?)?))
            }
            None => None,
        });
    }
    let notes = trees
        .iter()
        .map(|trees| {
            trees
                .as_ref()
                .filter(|(table, _)| excel(table.root_element()))
                .map(|(table, cache)| Notes::read(table.root_element(), cache.root_element()))
                .transpose()
        })
        .collect::<Result<Vec<_>>>()?;
    let stored = notes.iter().flatten().next();
    let reports: Vec<_> = jobs.iter().map(|job| job.report).collect();
    let maps = dictionary::build(&reports, system, stored)?;
    let format = |job: &&Job<'_>| {
        let layout = &job.report.layout;
        layout.lost.is_some()
            || layout.values.iter().any(|v| v.format.is_some())
            || layout.placed().any(|f| f.format.is_some())
    };
    let formats = if jobs.iter().any(format) {
        Formats::read(&Opc::open(out)?, system)?
    } else {
        Formats::default()
    };
    filed(
        (book, after, system),
        (first, &maps[0], &links[0]),
        &formats,
        stored,
        out,
    )?;
    for (((report, links), maps), notes) in reports.into_iter().zip(links).zip(&maps).zip(&notes) {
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
        let body = if report.layout.report.is_some() {
            report::definition(
                book.class,
                report,
                &data,
                maps,
                links.cache_id,
                notes.as_ref(),
                &formats,
            )?
        } else {
            table::definition(book.class, report, &data, maps, links.cache_id)?
        };
        out.set(&links.table, body)?;
    }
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
    // The place of the values is not stored when there is only one.
    if layout.stack == report.layout.stack() {
        layout.stack = report.layout.stack;
    }
    // The file holds the formats as far as its styles have them, and one name of a source.
    if let (Some(saved), Some(lost)) = (&mut layout.lost, &report.layout.lost)
        && saved.linked == lost.linked
        && (saved.sheet == lost.sheet || layout.source_name.is_some())
    {
        saved.clone_from(lost);
    }
    // A table may have grown since the last refresh. The file has only its name.
    if layout.source_name.is_some() && layout.source_name == report.layout.source_name {
        layout.source = report.layout.source;
    }
    // Texts without a cell in this state of the report cannot be read back.
    if layout.report.as_ref().map(|r| r.values_row) != Some(texts.values_row) {
        return false;
    }
    layout.report = Some(texts.clone());
    for (saved, expected) in layout.painted.iter_mut().zip(&report.layout.painted) {
        saved.place = expected.place;
    }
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
            // The file gives every group of items a name. The layout may leave it to the writer.
            let items = matches!(expected.group, Some(PivotGroup::Items(_)));
            if items && expected.texts.is_none() {
                saved.texts = None;
            }
            // An item without records leaves the file. Its caption waits for it in the report.
            if saved
                .captions
                .iter()
                .all(|own| expected.captions.contains(own))
            {
                saved.captions.clone_from(&expected.captions);
            }
            let closed = |field: &PivotField| field.closed.iter().cloned().collect::<BTreeSet<_>>();
            if closed(saved) == closed(expected) {
                saved.closed.clone_from(&expected.closed);
            }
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

// Verify actual worksheet relationships and typed contents together after the last change of a pivot part.
fn verify(
    out: &Parts,
    after: &Model,
    written: &[(&str, PartsRef, &PivotTable)],
    system: DateSystem,
) -> Result<()> {
    let staged = Opc::open(out)?;
    let mut paths = BTreeMap::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut reader = Reader {
        book: &staged,
        system,
        remaining: &mut remaining,
        complete: true,
        formats: Formats::read(&staged, system)?,
        caches: BTreeMap::new(),
        loaded: BTreeMap::new(),
    };
    for (sheet, links, report) in written {
        if !paths.contains_key(sheet) {
            paths.insert(sheet, pivot::list(&staged, sheet)?);
        }
        if !paths[sheet].contains(links) {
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

/// Writes the new place of their source into the cache parts of reports that are only kept.
fn follow(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let ns = book.class.sheet();
    let mut done = BTreeSet::new();
    for pivot in after.kept_pivots().iter().filter(|pivot| !pivot.lost) {
        let title = |model: &Model| {
            model
                .sheet(pivot.source.table)
                .map(|sheet| sheet.name.clone())
        };
        let same = |old: &eoc_model::KeptPivot| {
            old.part == pivot.part
                && old.source_name == pivot.source_name
                && (pivot.source_name.is_some()
                    || old.source == pivot.source && title(before) == title(after))
        };
        // Excel keeps the name of a deleted sheet too.
        let Some(sheet) = title(after) else { continue };
        if before.kept_pivots().iter().any(same)
            || !out.contains(&pivot.part)
            || !done.insert(&pivot.part)
        {
            continue;
        }
        let source = match &pivot.source_name {
            Some(own) => format!(r#"name="{}""#, name(own)?),
            None => format!(r#"ref="{}" sheet="{}""#, pair(pivot.source), name(&sheet)?),
        };
        let doc = xml::parse(out.text(&pivot.part)?)?;
        let input = super::child(doc.root_element(), "cacheSource")?.ok_or(Error::InvalidXml)?;
        let node = super::child(input, "worksheetSource")?.ok_or(Error::InvalidXml)?;
        let mut edits = xml::Edits::default();
        let text = format!(r#"<worksheetSource xmlns="{ns}" {source}/>"#);
        edits.replace(node.range(), text);
        let next = edits.apply(doc.input_text())?;
        out.set(&pivot.part, next)?;
    }
    Ok(())
}

pub(in crate::sheet) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    follow(book, before, after, out)?;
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
    let mut jobs = Vec::new();
    let mut removed = Vec::new();
    for (id, sheet) in current.into_iter().zip(&targets) {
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
        // A report that moved has its name, a renamed one its place.
        let named = |name: &str| old.iter().find(|p| p.layout.name == name);
        let mut kept = Vec::new();
        for report in new {
            let previous = named(&report.layout.name).or_else(|| {
                old.iter().find(|p| {
                    p.layout.anchor == report.layout.anchor
                        && !new.iter().any(|n| n.layout.name == p.layout.name)
                })
            });
            let parts = previous
                .map(|p| {
                    let anchor = p.layout.anchor;
                    kept.push(anchor);
                    existing.get(&anchor).cloned().ok_or(Error::Unrepresentable)
                })
                .transpose()?;
            let source = report.layout.source.table;
            let title = |model: &Model| model.sheet(source).map(|sheet| sheet.name.clone());
            jobs.push(Job {
                sheet,
                report,
                old: parts,
                changed: previous != Some(report) || title(before) != title(after),
            });
        }
        for report in old {
            if kept.contains(&report.layout.anchor) {
                continue;
            }
            let links = existing
                .get(&report.layout.anchor)
                .ok_or(Error::Unrepresentable)?;
            pivot::remove(book, out, sheet, &links.table)?;
            removed.push(links.definition.clone());
        }
    }
    let written = place(book, after, &jobs, &removed, system, out)?;
    verify(out, after, &written, system)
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
    let mut jobs = Vec::new();
    for (&id, path) in model.order().iter().zip(&paths) {
        let reports = all(model, id);
        if !reports.is_empty() && !pivot::list(&book, path)?.is_empty() {
            return Err(Error::Unrepresentable);
        }
        jobs.extend(reports.iter().map(|report| Job {
            sheet: path,
            report,
            old: None,
            changed: true,
        }));
    }
    let written = place(&book, model, &jobs, &[], system, &mut out)?;
    verify(&out, model, &written, system)?;
    out.check_size()?;
    *parts = out;
    Ok(())
}
