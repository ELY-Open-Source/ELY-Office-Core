use eoc_model::{Chart, Model, ModelError, Object, SeriesData, Snapshot, Table};

use super::*;
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, escape};
use crate::{MAX_EXPANDED_BYTES, Parts};

fn corner(
    node: Node<'_, '_>,
    x: &str,
    side: &str,
    [old, new]: [&CellPoint; 2],
    edits: &mut Edits,
) -> Result<()> {
    let side = get(node, x, side).ok_or(Error::Unrepresentable)?;
    for (name, before, after) in [
        ("col", old.column.into(), new.column.into()),
        ("colOff", old.offset[0], new.offset[0]),
        ("row", old.row.into(), new.row.into()),
        ("rowOff", old.offset[1], new.offset[1]),
    ] {
        if before != after {
            let value: Node<'_, '_> = get(side, x, name).ok_or(Error::Unrepresentable)?;
            edits.set_inner(value, u64::to_string(&after))?;
        }
    }
    Ok(())
}

fn ranges(chart: &Chart) -> Vec<CellRange> {
    chart
        .series
        .iter()
        .flat_map(|series| [Some(series.values), series.categories, series.name_range()])
        .flatten()
        .collect()
}

fn save(book: &Opc<'_>, path: &str, xml: String, out: &mut Parts) -> Result<()> {
    // A part that two drawings share would need both changes at once.
    if out.text(path)? != book.xml(path)? {
        return Err(Error::Unrepresentable);
    }
    out.set(path, xml)
}

/// The same references at other places. Every other setting has to be the old one.
fn retarget(
    source: &str,
    class: Conformance,
    [old, new]: [&Chart; 2],
    [was, now]: [&[(ObjectId, &str)]; 2],
) -> Result<String> {
    let (before, after) = (ranges(old), ranges(new));
    if before.len() != after.len() {
        return Err(Error::Unrepresentable);
    }
    let doc = xml::parse(source)?;
    let c = chart::namespace(class);
    let mut edits = Edits::default();
    let formulas = doc.descendants().filter(|n| n.has_tag_name((c, "f")));
    for node in formulas.filter(|n| links::modelled(*n, c)) {
        let text = node.text().ok_or(Error::Unrepresentable)?;
        let range =
            chart::parse_reference(text.trim(), was, false).map_err(|_| Error::Unrepresentable)?;
        let index = before
            .iter()
            .position(|old| *old == range)
            .ok_or(Error::Unrepresentable)?;
        let next = after[index];
        if next == range && was == now {
            continue;
        }
        edits.set_inner(node, escape(&chart::reference(next, now, false)?)?)?;
        if (next.row_count, next.column_count) != (range.row_count, range.column_count) {
            let parent = node.parent().ok_or(Error::InvalidXml)?;
            for cache in elements(parent).filter(|n| n.tag_name().name().ends_with("Cache")) {
                edits.replace(cache.range(), String::new());
            }
        }
    }
    let updated = edits.apply(source)?;
    if chart::read_ooxml(&updated, now).map_err(|_| Error::Unrepresentable)? != *new {
        return Err(Error::Unrepresentable);
    }
    Ok(updated)
}

/// The points of a chart. None while a cell waits for its calculation or holds no number.
fn points(state: &Snapshot, chart: &Chart) -> Result<Option<Vec<SeriesData>>> {
    match state.chart_points(chart) {
        Ok(data) => Ok(Some(data.series)),
        Err(ModelError::UnconfirmedCell(_) | ModelError::InvalidNumber(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn names(model: &Model) -> Vec<(ObjectId, &str)> {
    let order = model.order().iter();
    order
        .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect()
}

fn drawn(model: &Model, id: ObjectId) -> Option<&Table> {
    match model.object(id) {
        Ok(Object::Table(table)) => Some(table).filter(|table| !table.drawings().is_empty()),
        _ => None,
    }
}

/// Carries ranges, points and edited settings of the charts into their own parts.
pub(crate) fn charts(
    source: &Parts,
    before: &Snapshot,
    after: &Snapshot,
    out: &mut Parts,
) -> Result<()> {
    let (old, new) = (before.model(), after.model());
    if !old.order().iter().any(|&id| drawn(old, id).is_some()) {
        return Ok(());
    }
    let book = Opc::open(source)?;
    let (_, paths) = crate::sheet::worksheets(&book)?;
    let (was, now) = (names(old), names(new));
    let defined = [book.xml(book.main)?, out.text(book.main)?].map(defined);
    let [first, second] = defined;
    let (first, second) = (first?, second?);
    let bound =
        [(&was, &first), (&now, &second)].map(|(sheets, defined)| chart::Names { sheets, defined });
    for (&id, path) in old.order().iter().zip(&paths) {
        // A removed worksheet takes its charts with it.
        let (Some(first), Some(second)) = (drawn(old, id), drawn(new, id)) else {
            continue;
        };
        let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        let sheet = root(&doc, book.class.sheet(), "worksheet")?;
        let part = part(&book, path, sheet)?.ok_or(Error::Unrepresentable)?;
        let x = namespace(book.class);
        let doc = xml::parse(book.xml(&part)?)?;
        let nodes = placed(root(&doc, x, "wsDr")?, x)?;
        let drawings = (first.drawings(), second.drawings());
        if nodes.len() != drawings.0.len() || nodes.len() > drawings.1.len() {
            return Err(Error::Unrepresentable);
        }
        for ((node, _, object), (a, b)) in nodes.iter().zip(drawings.0.iter().zip(drawings.1)) {
            if let (SheetGraphic::Extended(a), SheetGraphic::Extended(b)) = (&a.graphic, &b.graphic)
            {
                let frame = extended_frame(*node).ok_or(Error::Unrepresentable)?;
                let path = extended_part(&book, &part, frame)?.ok_or(Error::Unrepresentable)?;
                let text = book.xml(&path)?;
                let known = before.extended_chart_data(a).ok();
                let stale = known.is_none() || known != after.extended_chart_data(b).ok();
                let shown = |cell| after.linked_text(cell);
                let [was, now] = &bound;
                let styles = styles(&book, &path)?;
                let pair = ((a.as_ref(), was), (b.as_ref(), now));
                let updated =
                    chart::patch_extended(text, book.class, pair.0, pair.1, styles, &shown, stale)?;
                if updated != text {
                    save(&book, &path, updated, out)?;
                }
                continue;
            }
            let Some(path) = chart_part(&book, &part, *object)? else {
                continue;
            };
            let text = book.xml(&path)?;
            let mut updated = text.to_owned();
            let charts = match (&a.graphic, &b.graphic) {
                (SheetGraphic::Chart(a), SheetGraphic::Chart(b)) => Some((a, b)),
                _ => None,
            };
            if a.references != b.references || was != now {
                let references = [&a.references[..], &b.references[..]];
                let drawn = charts.is_some();
                updated = links::follow(text, book.class, drawn, references, [&was, &now])?;
            }
            if let Some((a, b)) = charts {
                let (known, data) = (points(before, a)?, points(after, b)?);
                if a != b || was != now || (data.is_some() && known != data) {
                    updated = match &data {
                        Some(data) => {
                            let target = chart::Target {
                                before: &was,
                                sheets: &now,
                                class: book.class,
                                relation: None,
                            };
                            chart::patch(&updated, (a, known.as_deref()), (b, data), &target)?
                        }
                        None => retarget(&updated, book.class, [a, b], [&was, &now])?,
                    };
                }
            }
            if updated != text {
                save(&book, &path, updated, out)?;
            }
        }
    }
    Ok(())
}

/// Moves anchors. Everything else in the part stays as it is, and `charts` saves the charts.
pub(in crate::sheet) fn write(
    book: &Opc<'_>,
    path: &str,
    old: &[SheetDrawing],
    new: &[SheetDrawing],
    out: &mut Parts,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
    let doc = xml::parse(&frame)?;
    let sheet = root(&doc, book.class.sheet(), "worksheet")?;
    let part = part(book, path, sheet)?.ok_or(Error::Unrepresentable)?;
    let source = book.xml(&part)?;
    let x = namespace(book.class);
    let doc = xml::parse(source)?;
    let nodes = placed(root(&doc, x, "wsDr")?, x)?;
    if nodes.len() != old.len() || old.len() != new.len() {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    for ((node, _, _), (before, after)) in nodes.iter().zip(old.iter().zip(new)) {
        let moved = SheetDrawing {
            anchor: before.anchor,
            graphic: before.graphic.clone(),
            references: before.references.clone(),
            ..after.clone()
        };
        if moved != *before {
            return Err(Error::Unrepresentable);
        }
        let charts = matches!(
            (&before.graphic, &after.graphic),
            (SheetGraphic::Chart(_), SheetGraphic::Chart(_))
                | (SheetGraphic::Extended(_), SheetGraphic::Extended(_))
        );
        if before.graphic != after.graphic && !charts {
            return Err(Error::Unrepresentable);
        }
        if before.anchor == after.anchor {
            continue;
        }
        // An anchor inside alternate content would need the same change in every branch.
        if node.parent() != Some(doc.root_element()) {
            return Err(Error::Unrepresentable);
        }
        match (&before.anchor, &after.anchor) {
            (DrawingAnchor::Cells([a, b]), DrawingAnchor::Cells([c, d])) => {
                corner(*node, x, "from", [a, c], &mut edits)?;
                corner(*node, x, "to", [b, d], &mut edits)?;
            }
            (
                DrawingAnchor::Cell { from: a, size },
                DrawingAnchor::Cell {
                    from: b,
                    size: same,
                },
            ) if size == same => corner(*node, x, "from", [a, b], &mut edits)?,
            _ => return Err(Error::Unrepresentable),
        }
    }
    let updated = edits.apply(source)?;
    if updated == source {
        return Ok(());
    }
    if updated.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let check = xml::parse(&updated)?;
    let written = placed(root(&check, x, "wsDr")?, x)?;
    if written
        .iter()
        .map(|(_, anchor, _)| anchor)
        .ne(new.iter().map(|drawing| &drawing.anchor))
    {
        return Err(Error::Unrepresentable);
    }
    save(book, &part, updated, out)
}
