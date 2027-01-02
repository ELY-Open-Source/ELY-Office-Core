use std::mem::discriminant;

use eoc_model::{
    CalculatedValue, CalculationState, CellAddress, CellRange, CellValue, Chart, LOST_REFERENCE,
    Model, ModelError, Object, Series, SeriesData, Snapshot, Table,
};

use super::*;
use crate::opc::picture::set_attribute;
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

/// The name of a behavior in an anchor between two cells.
pub(in crate::sheet) fn edit_as(follow: DrawingFollow) -> &'static str {
    match follow {
        DrawingFollow::Resize => "twoCell",
        DrawingFollow::Move => "oneCell",
        DrawingFollow::Fixed => "absolute",
    }
}

fn lengths(
    node: Node<'_, '_>,
    x: &str,
    (name, keys): (&str, [&str; 2]),
    [old, new]: [&[u64; 2]; 2],
    edits: &mut Edits,
) -> Result<()> {
    let node = get(node, x, name).ok_or(Error::Unrepresentable)?;
    for (key, (before, after)) in keys.into_iter().zip(old.iter().zip(new)) {
        if before != after {
            set_attribute(node, key, &after.to_string(), edits)?;
        }
    }
    Ok(())
}

/// The ranges of both charts side by side.
fn ranges(old: &Chart, new: &Chart) -> Vec<(CellRange, Option<CellRange>)> {
    let own = |series: &Series| [series.values, series.categories, series.name_range()];
    let pairs = old.series.iter().zip(&new.series);
    pairs
        .flat_map(|(old, new)| own(old).into_iter().zip(own(new)))
        .filter_map(|(old, new)| Some((old?, new)))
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
    if old.series.len() != new.series.len() {
        return Err(Error::Unrepresentable);
    }
    let pairs = ranges(old, new);
    let named = new
        .series
        .iter()
        .any(|series| !series.name.is_empty() || series.name_cell.is_some());
    let doc = xml::parse(source)?;
    let c = chart::namespace(class);
    let mut edits = Edits::default();
    let formulas = doc.descendants().filter(|n| n.has_tag_name((c, "f")));
    for node in formulas.filter(|n| links::modelled(*n, c)) {
        let text = node.text().ok_or(Error::Unrepresentable)?;
        if text.ends_with(LOST_REFERENCE) {
            continue;
        }
        let range =
            chart::parse_reference(text.trim(), was, false).map_err(|_| Error::Unrepresentable)?;
        let found = pairs.iter().find(|(old, _)| *old == range);
        let Some(next) = found.ok_or(Error::Unrepresentable)?.1 else {
            links::lose(node, c, named, &mut edits)?;
            continue;
        };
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

/// The values of the cells as a chart stores them. None for an empty cell or a result that is not known.
fn texts(state: &Snapshot, range: CellRange) -> Vec<Option<String>> {
    let model = state.model();
    let Ok(Object::Table(table)) = model.object(range.table) else {
        return Vec::new();
    };
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    rows.flat_map(|row| columns.clone().map(move |column| (row, column)))
        .map(|(row, column)| match table.value(row, column) {
            CellValue::Blank | CellValue::Error(_) => None,
            CellValue::Text(text) => Some(text),
            CellValue::Number(number) => Some(number.to_string()),
            CellValue::Boolean(value) => Some(u8::from(value).to_string()),
            CellValue::Formula(_) => {
                let at = CellAddress {
                    table: range.table,
                    row,
                    column,
                };
                let known = state.calculation_state(at) == CalculationState::FileCache;
                let value = state
                    .confirmed_result(at)
                    .or_else(|| model.formula_cache(at).filter(|_| known));
                match value? {
                    CalculatedValue::Number(number) => Some(number.to_string()),
                    CalculatedValue::Text(text) => Some(text.clone()),
                    _ => None,
                }
            }
        })
        .collect()
}

fn names(model: &Model) -> Vec<(ObjectId, &str)> {
    let order = model.order().iter();
    order
        .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect()
}

/// The entries of the drawing part. Controls have their own parts.
fn own(all: &[SheetDrawing]) -> Vec<SheetDrawing> {
    let shown = |d: &&SheetDrawing| !matches!(d.graphic, SheetGraphic::Control(_));
    all.iter().filter(shown).cloned().collect()
}

/// The place of every old drawing among the new ones. Only slicers and timelines can be removed, and
/// all others keep their order.
fn places(old: &[SheetDrawing], new: &[SheetDrawing]) -> Result<Vec<Option<usize>>> {
    let mut next = 0;
    let mut places = Vec::with_capacity(old.len());
    for drawing in old {
        let kept = new.get(next).is_some_and(|new| continues(drawing, new));
        if !kept && drawing.graphic.cached().is_none() {
            return Err(Error::Unrepresentable);
        }
        places.push(kept.then_some(next));
        next += usize::from(kept);
    }
    // New slicers and timelines stand above the others. They bring their own anchors.
    if new[next..].iter().any(|new| new.graphic.cached().is_none()) {
        return Err(Error::Unrepresentable);
    }
    Ok(places)
}

/// Whether a drawing is still the one of the source. A new slicer may have the name of a removed one.
fn continues(old: &SheetDrawing, new: &SheetDrawing) -> bool {
    let anchored = discriminant(&old.anchor) == discriminant(&new.anchor);
    match (&old.graphic, &new.graphic) {
        (SheetGraphic::Slicer(a), SheetGraphic::Slicer(b)) => {
            let same = slicers::same_field(&a.source, &b.source);
            anchored && same && (&a.name, &a.cache) == (&b.name, &b.cache)
        }
        (SheetGraphic::Timeline(a), SheetGraphic::Timeline(b)) => {
            let same = a.source.field == b.source.field;
            anchored && same && (&a.name, &a.cache) == (&b.name, &b.cache)
        }
        (_, new) => old.graphic.cached().is_none() && new.cached().is_none(),
    }
}

/// The slicers and timelines that are gone, and those that are new.
pub(in crate::sheet) fn exchanged<'d>(
    old: &'d [SheetDrawing],
    new: &'d [SheetDrawing],
) -> Result<[Vec<&'d SheetDrawing>; 2]> {
    let places = places(&own(old), &own(new))?;
    let shown = |all: &'d [SheetDrawing]| {
        all.iter()
            .filter(|d| !matches!(d.graphic, SheetGraphic::Control(_)))
    };
    let kept = places.iter().flatten().count();
    let gone = shown(old).zip(&places).filter(|(_, place)| place.is_none());
    Ok([
        gone.map(|(drawing, _)| drawing).collect(),
        shown(new).skip(kept).collect(),
    ])
}

fn drawn(model: &Model, id: ObjectId) -> Option<&Table> {
    match model.object(id) {
        Ok(Object::Table(table)) => Some(table).filter(|table| !own(table.drawings()).is_empty()),
        _ => None,
    }
}

/// The markup of one chart after the edit.
fn chart_text(
    text: &str,
    class: Conformance,
    [before, after]: [&Snapshot; 2],
    (a, b): (&SheetDrawing, &SheetDrawing),
    [was, now]: [&[(ObjectId, &str)]; 2],
) -> Result<String> {
    let mut updated = text.to_owned();
    let charts = match (&a.graphic, &b.graphic) {
        (SheetGraphic::Chart(a), SheetGraphic::Chart(b)) => Some((a, b)),
        _ => None,
    };
    if a.references != b.references || was != now {
        let references = [&a.references[..], &b.references[..]];
        let cells = |range| texts(after, range);
        updated = links::follow(
            text,
            class,
            charts.is_some(),
            references,
            [was, now],
            &cells,
        )?;
    }
    let Some((a, b)) = charts else {
        return Ok(updated);
    };
    let (known, data) = (points(before, a)?, points(after, b)?);
    if a == b && was == now && (data.is_none() || known == data) {
        return Ok(updated);
    }
    match &data {
        Some(data) => {
            let target = chart::Target {
                before: was,
                sheets: now,
                class,
                relation: None,
            };
            chart::patch(&updated, (a, known.as_deref()), (b, data), &target)
        }
        None => retarget(&updated, class, [a, b], [was, now]),
    }
}

struct Change<'a, 'b> {
    book: &'a Opc<'b>,
    states: [&'a Snapshot; 2],
    names: [&'a [(ObjectId, &'a str)]; 2],
    bound: [chart::Names<'a>; 2],
}

impl Change<'_, '_> {
    /// The charts above one worksheet, or the one of a chart sheet.
    fn sheet(
        &self,
        path: &str,
        sheet: Node<'_, '_>,
        [old, new]: [&[SheetDrawing]; 2],
        out: &mut Parts,
    ) -> Result<()> {
        let book = self.book;
        let part = part(book, path, sheet)?.ok_or(Error::Unrepresentable)?;
        let x = namespace(book.class);
        let doc = xml::parse(book.xml(&part)?)?;
        let nodes = placed(root(&doc, x, "wsDr")?, x)?;
        let (kept, _) = split(old, new)?;
        let (old, new) = (own(old), own(&kept));
        if nodes.len() != old.len() {
            return Err(Error::Unrepresentable);
        }
        let places = places(&old, &new)?;
        for ((node, _, object), (a, place)) in nodes.iter().zip(old.iter().zip(places)) {
            let Some(b) = place.map(|place| &new[place]) else {
                continue;
            };
            if let (SheetGraphic::Extended(a), SheetGraphic::Extended(b)) = (&a.graphic, &b.graphic)
            {
                let frame = extended_frame(*node).ok_or(Error::Unrepresentable)?;
                let path = extended_part(book, &part, frame)?.ok_or(Error::Unrepresentable)?;
                let text = book.xml(&path)?;
                let known = self.states[0].extended_chart_data(a).ok();
                let stale = known.is_none() || known != self.states[1].extended_chart_data(b).ok();
                let shown = |cells| self.states[1].linked_texts(cells);
                let [was, now] = &self.bound;
                let styles = styles(book, &path)?;
                let pair = ((a.as_ref(), was), (b.as_ref(), now));
                let updated =
                    chart::patch_extended(text, book.class, pair.0, pair.1, styles, &shown, stale)?;
                if updated != text {
                    save(book, &path, updated, out)?;
                }
                continue;
            }
            let Some(path) = chart_part(book, &part, *object)? else {
                continue;
            };
            // Its worksheet is gone. The names in the part are changed with those of the workbook.
            if b.graphic == SheetGraphic::Unsupported && a.graphic != b.graphic {
                continue;
            }
            let text = book.xml(&path)?;
            let updated = chart_text(text, book.class, self.states, (a, b), self.names)?;
            if updated != text {
                save(book, &path, updated, out)?;
            }
        }
        Ok(())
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
    let tabs = old.other_tabs().iter().any(|tab| !tab.drawings.is_empty());
    if !tabs && !old.order().iter().any(|&id| drawn(old, id).is_some()) {
        return Ok(());
    }
    let (was, now) = (names(old), names(new));
    let main = Opc::open(source)?;
    let defined = [main.xml(main.main)?, out.text(main.main)?].map(defined);
    let [first, second] = defined;
    let (first, second) = (first?, second?);
    let bound =
        [(&was, &first), (&now, &second)].map(|(sheets, defined)| chart::Names { sheets, defined });
    // A copy has parts of its own already, so its charts are changed where they are now.
    let stage = out.clone();
    for copies in [false, true] {
        if copies && new.order().iter().all(|&id| old.object(id).is_ok()) {
            continue;
        }
        let (model, parts) = if copies { (new, &stage) } else { (old, source) };
        let book = Opc::open(parts)?;
        let (_, paths) = crate::sheet::worksheets(&book)?;
        for (&id, path) in model.order().iter().zip(&paths) {
            let origin = match new.copy_source(id) {
                Some(from) if copies && old.object(id).is_err() => from,
                _ if copies => continue,
                _ => id,
            };
            // A removed worksheet takes its charts with it.
            let (Some(first), Some(second)) = (drawn(old, origin), drawn(new, id)) else {
                continue;
            };
            let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
            let doc = xml::parse(&frame)?;
            let sheet = root(&doc, book.class.sheet(), "worksheet")?;
            let change = Change {
                book: &book,
                states: [before, after],
                names: [&was, &now],
                bound,
            };
            change.sheet(path, sheet, [first.drawings(), second.drawings()], out)?;
        }
    }
    for first in old.other_tabs() {
        let Some(second) = new.other_tabs().iter().find(|tab| tab.part == first.part) else {
            continue;
        };
        if first.drawings.is_empty() {
            continue;
        }
        let doc = xml::parse(main.xml(&first.part)?)?;
        let sheet = root(&doc, main.class.sheet(), "chartsheet")?;
        let change = Change {
            book: &main,
            states: [before, after],
            names: [&was, &now],
            bound,
        };
        change.sheet(&first.part, sheet, [&first.drawings, &second.drawings], out)?;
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
    let (old, new) = (&own(old), &own(new));
    let places = places(old, new)?;
    if old.is_empty() || old == new {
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
    if nodes.len() != old.len() {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    let mut objects = BTreeMap::new();
    let system = crate::sheet::settings::read(book)?.date_system;
    for ((node, _, object), (before, place)) in nodes.iter().zip(old.iter().zip(&places)) {
        let Some(after) = place.map(|place| &new[place]) else {
            edits.replace(node.range(), String::new());
            continue;
        };
        let moved = SheetDrawing {
            anchor: before.anchor,
            graphic: before.graphic.clone(),
            references: before.references.clone(),
            partial: before.partial,
            // It belongs to the workbook. A new drawing finds none if no other one is left.
            theme: before.theme.clone(),
            alt_text: before.alt_text.clone(),
            follow: before.follow,
            printed: before.printed,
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
            let changed = slicers::changed(&before.graphic, &after.graphic, system)?;
            let (name, fields) = changed.ok_or(Error::Unrepresentable)?;
            // The order of the items alone changes only the cache.
            if !fields.is_empty() {
                objects.insert(name, fields);
            }
        }
        let plain = |d: &SheetDrawing| (d.anchor, d.alt_text.clone(), d.follow, d.printed);
        if plain(before) == plain(after) {
            continue;
        }
        // An anchor inside alternate content would need the same change in every branch.
        if node.parent() != Some(doc.root_element()) {
            return Err(Error::Unrepresentable);
        }
        if before.alt_text != after.alt_text {
            let named = object.descendants().find(|n| n.has_tag_name((x, "cNvPr")));
            let named = named.ok_or(Error::Unrepresentable)?;
            set_attribute(named, "descr", &after.alt_text, &mut edits)?;
        }
        if before.follow != after.follow {
            if !node.has_tag_name((x, "twoCellAnchor")) {
                return Err(Error::Unrepresentable);
            }
            set_attribute(*node, "editAs", edit_as(after.follow), &mut edits)?;
        }
        if before.printed != after.printed {
            let data = get(*node, x, "clientData").ok_or(Error::Unrepresentable)?;
            let value = if after.printed { "1" } else { "0" };
            set_attribute(data, "fPrintsWithSheet", value, &mut edits)?;
        }
        match (&before.anchor, &after.anchor) {
            (a, b) if a == b => {}
            (DrawingAnchor::Cells([a, b]), DrawingAnchor::Cells([c, d])) => {
                corner(*node, x, "from", [a, c], &mut edits)?;
                corner(*node, x, "to", [b, d], &mut edits)?;
            }
            (
                DrawingAnchor::Cell { from: a, size: c },
                DrawingAnchor::Cell { from: b, size: d },
            ) => {
                corner(*node, x, "from", [a, b], &mut edits)?;
                lengths(*node, x, ("ext", ["cx", "cy"]), [c, d], &mut edits)?;
            }
            (DrawingAnchor::Sheet { at: a, size: c }, DrawingAnchor::Sheet { at: b, size: d }) => {
                lengths(*node, x, ("pos", ["x", "y"]), [a, b], &mut edits)?;
                lengths(*node, x, ("ext", ["cx", "cy"]), [c, d], &mut edits)?;
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    slicers::update(book, path, &objects, out)?;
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
        .ne(places.iter().flatten().map(|place| &new[*place].anchor))
    {
        return Err(Error::Unrepresentable);
    }
    save(book, &part, updated, out)
}
