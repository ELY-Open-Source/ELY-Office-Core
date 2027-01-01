use eoc_model::{CellRange, Chart};

use super::*;
use crate::sheet::region;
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
        .flat_map(|series| {
            let name = series
                .name_cell
                .map(|at| region(at.table, at.row..at.row + 1, at.column..at.column + 1));
            [Some(series.values), series.categories, name]
        })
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

fn retarget(
    book: &Opc<'_>,
    path: &str,
    old: &Chart,
    new: &Chart,
    sheets: &[(ObjectId, &str)],
    out: &mut Parts,
) -> Result<()> {
    let (before, after) = (ranges(old), ranges(new));
    if before.len() != after.len() {
        return Err(Error::Unrepresentable);
    }
    let source = book.xml(path)?;
    let doc = xml::parse(source)?;
    let c = chart::namespace(book.class);
    let mut edits = Edits::default();
    for node in doc.descendants().filter(|n| n.has_tag_name((c, "f"))) {
        let text = node.text().ok_or(Error::Unrepresentable)?;
        let range = chart::parse_reference(text.trim(), sheets, false)
            .map_err(|_| Error::Unrepresentable)?;
        let index = before
            .iter()
            .position(|old| *old == range)
            .ok_or(Error::Unrepresentable)?;
        let next = after[index];
        if next == range {
            continue;
        }
        edits.set_inner(node, escape(&chart::reference(next, sheets, false)?)?)?;
        if (next.row_count, next.column_count) != (range.row_count, range.column_count) {
            let parent = node.parent().ok_or(Error::InvalidXml)?;
            for cache in elements(parent).filter(|n| n.tag_name().name().ends_with("Cache")) {
                edits.replace(cache.range(), String::new());
            }
        }
    }
    let updated = edits.apply(source)?;
    if chart::read_ooxml(&updated, sheets).map_err(|_| Error::Unrepresentable)? != *new {
        return Err(Error::Unrepresentable);
    }
    save(book, path, updated, out)
}

/// Moves anchors and chart references. Everything else in the parts stays as it is.
pub(in crate::sheet) fn write(
    book: &Opc<'_>,
    path: &str,
    old: &[SheetDrawing],
    new: &[SheetDrawing],
    sheets: &[(ObjectId, &str)],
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
    for ((node, _, object), (before, after)) in nodes.iter().zip(old.iter().zip(new)) {
        let moved = SheetDrawing {
            anchor: before.anchor,
            graphic: before.graphic.clone(),
            ..after.clone()
        };
        if moved != *before {
            return Err(Error::Unrepresentable);
        }
        if before.graphic != after.graphic {
            let (SheetGraphic::Chart(a), SheetGraphic::Chart(b)) =
                (&before.graphic, &after.graphic)
            else {
                return Err(Error::Unrepresentable);
            };
            let target = chart_part(book, &part, *object)?.ok_or(Error::Unrepresentable)?;
            retarget(book, &target, a, b, sheets, out)?;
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
