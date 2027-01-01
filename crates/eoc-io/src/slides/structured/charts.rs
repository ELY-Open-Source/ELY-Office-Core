use std::collections::{BTreeMap, BTreeSet};

use std::sync::Arc;

use eoc_model::{
    Chart, DiagnosticKind, Document, Location, Model, Object, ObjectId, SheetVisibility,
};
use roxmltree::Node;

use super::set_attribute;
use crate::conversion::Sheet;
use crate::opc::{self, Opc, relationship};
use crate::xml::{Edits, parse};
use crate::{Error, Package, Parts, Result, chart};

/// Where the chart part of a frame holds what the model does not.
#[derive(Default)]
pub(super) struct Place {
    part: String,
    notes: chart::Notes,
}

impl Place {
    /// Report decoration that is drawn without, or the markup that keeps the chart as it is.
    pub fn report(self, model: &mut Model, id: Option<ObjectId>) -> Result<()> {
        let visible = self.notes.visible();
        let refused = self.notes.into_inner().refused;
        let part: Arc<str> = self.part.into();
        let place = |bytes| Location::Source {
            part: part.clone(),
            bytes,
            object: id,
        };
        if id.is_some() {
            for bytes in visible {
                model.report(DiagnosticKind::UnknownLayoutOption, place(bytes))?;
            }
        } else if let Some(bytes) = refused {
            model.report(DiagnosticKind::UnknownLayoutOption, place(bytes))?;
        }
        Ok(())
    }
}

fn references(chart: &Chart) -> impl Iterator<Item = ObjectId> + '_ {
    chart.series.iter().flat_map(|series| {
        [
            Some(series.values.table),
            series.categories.map(|v| v.table),
            series.name_cell.map(|v| v.table),
        ]
        .into_iter()
        .flatten()
    })
}

pub(crate) fn sources(chart: &Chart) -> BTreeSet<ObjectId> {
    references(chart).collect()
}

pub(crate) fn rebind(chart: &Chart, mapping: &BTreeMap<ObjectId, ObjectId>) -> Result<Chart> {
    let mapped = |id: &ObjectId| mapping.get(id).copied().ok_or(Error::Unrepresentable);
    let mut bound = chart.clone();
    for series in &mut bound.series {
        series.values.table = mapped(&series.values.table)?;
        if let Some(area) = &mut series.categories {
            area.table = mapped(&area.table)?;
        }
        if let Some(name) = &mut series.name_cell {
            name.table = mapped(&name.table)?;
        }
    }
    Ok(bound)
}

fn source(model: &Model, id: ObjectId) -> Result<&eoc_model::Table> {
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if model.object_style(id)?.is_some() || table.cells().any(|(_, cell)| cell.style.is_some()) {
        return Err(Error::Unrepresentable);
    }
    Ok(table)
}

struct Embedded {
    slide_link: String,
    chart_path: String,
    book_path: String,
    book_link: String,
    workbook: Package,
    document: Document,
    chart: ObjectId,
}

fn open(book: &Opc<'_>, slide: &str, node: Node<'_, '_>, place: &mut Place) -> Result<Embedded> {
    let name = (book.class.rel(), "id");
    let link = node.attribute(name).ok_or(Error::Unsupported)?;
    if node
        .document()
        .descendants()
        .filter(|n| n.attribute(name) == Some(link))
        .count()
        != 1
    {
        return Err(Error::Unsupported);
    }
    let chart_path = book.related(slide, link, "chart")?;
    let (book_path, book_link) = chart::workbook(book.parts, &chart_path)?;
    place.part.clone_from(&chart_path);
    let source = chart::Embedding {
        chart: book.xml(&chart_path)?,
        relation: &book_link,
        notes: &place.notes,
        host: None,
    };
    let (workbook, document, chart) = chart::open_embedded(book.parts.bytes(&book_path)?, source)?;
    if document.is_read_only() {
        return Err(Error::Unsupported);
    }
    Ok(Embedded {
        slide_link: link.into(),
        chart_path,
        book_path,
        book_link,
        workbook,
        document,
        chart,
    })
}

pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    node: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
    place: &mut Place,
) -> Result<Chart> {
    let embedded = open(book, path, node, place)?;
    let snapshot = embedded.document.snapshot()?;
    let inner = snapshot.model();
    let Object::Chart(chart) = inner.object(embedded.chart)? else {
        return Err(Error::InvalidPackage);
    };
    *remaining = embedded
        .workbook
        .parts
        .entries()
        .try_fold(*remaining, |left, part| {
            left.checked_sub(part.size).ok_or(Error::Limit)
        })?;
    let mut mapping = BTreeMap::new();
    let sources = sources(chart);
    // Check every binding before committing any table to the presentation.
    for &id in &sources {
        let table = source(inner, id)?;
        if !table.pivots().is_empty() {
            return Err(Error::Unsupported);
        }
    }
    for &id in inner.order().iter().filter(|id| sources.contains(id)) {
        mapping.insert(id, model.insert(inner.object(id)?.clone())?);
    }
    rebind(chart, &mapping)
}

fn register(
    book: &Opc<'_>,
    out: &mut Parts,
    owner: &str,
    body: String,
    bytes: Vec<u8>,
) -> Result<(String, String, String)> {
    let id = opc::attach_part(
        book,
        out,
        owner,
        "chart",
        "xml",
        chart::CHART,
        body.into_bytes(),
    )?;
    let path = Opc::open(out)?.related(owner, &id, "chart")?;
    let book_id = opc::attach_part(book, out, &path, "package", "xlsx", chart::BOOK, bytes)?;
    Ok((id, path, book_id))
}

pub(super) fn create(
    book: &Opc<'_>,
    path: &str,
    model: &Model,
    chart: &Chart,
    out: &mut Parts,
) -> Result<String> {
    let mut nested = Model::default();
    let mut mapping = BTreeMap::new();
    let mut names = Vec::new();
    for id in sources(chart) {
        let table = source(model, id)?;
        let inner = nested.insert(Object::Table(table.clone()))?;
        mapping.insert(id, inner);
        names.push(Sheet {
            name: model.sheet(id).map_or_else(
                || format!("Sheet{}", names.len() + 1),
                |entry| entry.name.clone(),
            ),
            visibility: SheetVisibility::Visible,
        });
    }
    let workbook = crate::sheet::convert::build(&nested, book.class, &names)?.encode()?;
    let bindings: Vec<_> = nested
        .order()
        .iter()
        .copied()
        .zip(names.iter().map(|name| name.name.as_str()))
        .collect();
    let id = nested.insert(Object::Chart(rebind(chart, &mapping)?))?;
    let snapshot = Document::new(nested)?.snapshot()?;
    let initial = chart::write_ooxml(&snapshot, id, &bindings, book.class, None)?;
    let (slide_link, chart_path, book_link) = register(book, out, path, initial, workbook)?;
    let xml = chart::write_ooxml(&snapshot, id, &bindings, book.class, Some(&book_link))?;
    out.set(&chart_path, xml)?;
    Ok(slide_link)
}

impl Embedded {
    fn render(
        &self,
        before: (&Model, &Chart),
        after: (&Model, &Chart),
    ) -> Result<Option<(String, Vec<u8>)>> {
        let snapshot = self.document.snapshot()?;
        let Object::Chart(original) = snapshot.model().object(self.chart)? else {
            return Err(Error::Unrepresentable);
        };
        let initial: BTreeMap<_, _> = references(before.1).zip(references(original)).collect();
        if rebind(before.1, &initial)? != *original || sources(original).len() != initial.len() {
            return Err(Error::Unrepresentable);
        }
        let mut changed = Vec::new();
        let mut mapping = BTreeMap::new();
        let mut used = BTreeSet::new();
        for id in sources(after.1) {
            let mut previous = id;
            while !initial.contains_key(&previous) {
                previous = after
                    .0
                    .copy_source(previous)
                    .ok_or(Error::Unrepresentable)?;
            }
            let nested = initial[&previous];
            let source = source(after.0, id)?;
            if !used.insert(nested)
                || before.0.object(previous)? != snapshot.model().object(nested)?
            {
                return Err(Error::Unrepresentable);
            }
            if before.0.object(previous)? != after.0.object(id)? {
                changed.push((nested, source));
            }
            mapping.insert(id, nested);
        }
        let chart = rebind(after.1, &mapping)?;
        if chart == *original && changed.is_empty() {
            return Ok(None);
        }
        let next = self.document.edit(snapshot.version(), |tx| {
            for (id, table) in changed {
                tx.replace(id, Object::Table(table.clone()))?;
            }
            if chart != *original {
                tx.replace(self.chart, Object::Chart(chart))?;
            }
            Ok(())
        })?;
        let (xml, bytes) =
            chart::write_embedded(&self.workbook, &next, self.chart, &self.book_link)?;
        Ok(Some((xml, bytes)))
    }

    fn duplicate(
        &self,
        book: &Opc<'_>,
        destination: &str,
        xml: String,
        data: Vec<u8>,
        out: &mut Parts,
    ) -> Result<()> {
        let (temporary, new_path, link) = register(book, out, destination, xml, data)?;
        let new_book = Opc::open(out)?.related(&new_path, &link, "package")?;
        // The slide copy keeps its own r:id, including references from alternate branches.
        let part = relationship::path(destination);
        let relations = parse(out.text(&part)?)?;
        let mut edits = Edits::default();
        let mut seen = false;
        for entry in relations
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
        {
            let id = entry.attribute("Id").ok_or(Error::InvalidXml)?;
            if id == self.slide_link {
                if relationship::resolve(
                    destination,
                    entry.attribute("Target").ok_or(Error::InvalidXml)?,
                )? != self.chart_path
                {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(entry, "Target", &format!("/{new_path}"), &mut edits)?;
                seen = true;
            } else if id == temporary {
                edits.replace(entry.range(), String::new());
            }
        }
        if !seen {
            return Err(Error::Unrepresentable);
        }
        out.set(&part, edits.apply(relations.input_text())?)?;
        let old_part = relationship::path(&self.chart_path);
        let source = parse(book.xml(&old_part)?)?;
        let mut edits = Edits::default();
        for node in source
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
        {
            let id = node.attribute("Id").ok_or(Error::InvalidXml)?;
            if id == self.book_link {
                set_attribute(node, "Target", &format!("/{new_book}"), &mut edits)?;
            } else if self.chart_path.rsplit_once('/').map(|p| p.0)
                != new_path.rsplit_once('/').map(|p| p.0)
                && node.attribute("TargetMode") != Some("External")
            {
                let target = relationship::resolve(
                    &self.chart_path,
                    node.attribute("Target").ok_or(Error::InvalidXml)?,
                )?;
                set_attribute(node, "Target", &format!("/{target}"), &mut edits)?;
            }
        }
        out.set(
            &relationship::path(&new_path),
            edits.apply(source.input_text())?,
        )
    }
}

pub(super) fn update(
    book: &Opc<'_>,
    paths: (&str, Option<&str>),
    node: Node<'_, '_>,
    before: (&Model, &Chart),
    after: (&Model, &Chart),
    out: &mut Parts,
) -> Result<()> {
    let embedded = open(book, paths.0, node, &mut Place::default())?;
    let rendered = embedded.render(before, after)?;
    if let Some(path) = paths.1 {
        let (xml, bytes) = match rendered {
            Some(pair) => pair,
            None => (
                book.xml(&embedded.chart_path)?.to_owned(),
                book.parts.bytes(&embedded.book_path)?.to_owned(),
            ),
        };
        embedded.duplicate(book, path, xml, bytes, out)?;
    } else if let Some((xml, bytes)) = rendered {
        out.set(&embedded.chart_path, xml)?;
        out.set_bytes(&embedded.book_path, bytes)?;
    }
    Ok(())
}

/// Check both caches and the workbook delta by replaying the supported edits on the original package.
pub(crate) fn verify_chart(
    book: Option<&Opc<'_>>,
    next: &Opc<'_>,
    owner: &str,
    anchor: Node<'_, '_>,
) -> Result<()> {
    let saved = open(next, owner, anchor, &mut Place::default())?;
    let state = saved.document.snapshot()?;
    let model = state.model();
    let tables = model
        .order()
        .strip_suffix(&[saved.chart])
        .ok_or(Error::Unrepresentable)?;
    let names = tables
        .iter()
        .map(|&id| {
            Ok((
                id,
                model.sheet(id).ok_or(Error::Unrepresentable)?.name.as_str(),
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    let written = next.xml(&saved.chart_path)?;
    let Some(book) = book else {
        let body = chart::write_ooxml(
            &state,
            saved.chart,
            &names,
            next.class,
            Some(&saved.book_link),
        )?;
        return (body == written)
            .then_some(())
            .ok_or(Error::Unrepresentable);
    };
    let original = open(book, owner, anchor, &mut Place::default())?;
    if original.chart_path != saved.chart_path
        || original.book_path != saved.book_path
        || original.book_link != saved.book_link
    {
        return Err(Error::Unrepresentable);
    }
    let base = original.document.snapshot()?;
    let previous = base
        .model()
        .order()
        .strip_suffix(&[original.chart])
        .ok_or(Error::Unrepresentable)?;
    if tables.len() != previous.len() {
        return Err(Error::Unrepresentable);
    }
    let mapping: BTreeMap<_, _> = tables
        .iter()
        .copied()
        .zip(previous.iter().copied())
        .collect();
    let Object::Chart(value) = model.object(saved.chart)? else {
        return Err(Error::Unrepresentable);
    };
    let chart = Object::Chart(rebind(value, &mapping)?);
    let changed = original.document.edit(base.version(), |tx| {
        for (&source, &target) in &mapping {
            let object = model.object(source)?;
            if base.model().object(target)? != object {
                tx.replace(target, object.clone())?;
            }
        }
        if base.model().object(original.chart)? != &chart {
            tx.replace(original.chart, chart)?;
        }
        Ok(())
    })?;
    let (expected, workbook) = chart::write_embedded(
        &original.workbook,
        &changed,
        original.chart,
        &original.book_link,
    )?;
    if expected != written {
        return Err(Error::Unrepresentable);
    }
    let regenerated = Parts::read(&workbook)?;
    let actual = &saved.workbook.parts;
    if regenerated.entries().len() != actual.entries().len() {
        return Err(Error::Unrepresentable);
    }
    for path in regenerated.names() {
        if regenerated.bytes(path)? != actual.bytes(path)? {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
