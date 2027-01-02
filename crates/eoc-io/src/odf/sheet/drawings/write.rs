//! Drawings leave their worksheets before the cells are written and come back at their new places.
//! So rows, styles and worksheets change as in a workbook without any, and a drawing keeps its markup.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CellPoint, Chart, ChartDetail, ChartLoss, DrawingAnchor, Model, ModelError, Object, ObjectId,
    SheetDrawing, SheetGraphic, changed_charts,
};
use eoc_table::formula::quoted_sheet;
use roxmltree::Node;

use super::super::notes::place::Fragment;
use super::super::{
    COLUMN_REPEAT, COLUMNS, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, append, axis, cells, extend_sheet,
    extent, split,
};
use super::{Reader, held};
use crate::chart::{Moves, relocate};
use crate::odf::pages::attribute;
use crate::odf::slides::{chart_source, cm};
use crate::odf::{
    CONTENT, DRAW, INDEX, MANIFEST, OFFICE, STYLES, SVG, XLINK, body, embedded, units,
};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
/// What a length loses in a file, in EMU.
const ROUNDED: u64 = 400;

struct Piece {
    markup: Fragment,
    /// It stood before the text of its cell.
    front: bool,
}

type Row = BTreeMap<u32, Vec<Piece>>;

#[derive(Default)]
pub(in crate::odf) struct Plan {
    /// The same file without its drawings.
    pub(in crate::odf) source: Option<Parts>,
    /// Folders of charts whose cells this save names anew, or that it removes.
    pub(in crate::odf) charts: BTreeSet<String>,
    rows: BTreeMap<ObjectId, BTreeMap<u32, Row>>,
    pages: BTreeMap<ObjectId, Vec<Fragment>>,
    parts: Vec<(String, String)>,
    /// Folders to copy, by the new name.
    copies: BTreeMap<String, String>,
    /// What removed drawings pointed to.
    gone: BTreeSet<String>,
}

fn names(model: &Model) -> Vec<(ObjectId, String)> {
    let order = model.order().iter();
    order
        .filter_map(|&id| Some((id, model.sheet(id)?.name.clone())))
        .collect()
}

fn borrowed(names: &[(ObjectId, String)]) -> Vec<(ObjectId, &str)> {
    names
        .iter()
        .map(|(id, name)| (*id, name.as_str()))
        .collect()
}

fn drawings(model: &Model, id: ObjectId) -> Result<&[SheetDrawing]> {
    match model.object(id)? {
        Object::Table(table) => Ok(table.drawings()),
        _ => Err(Error::Unrepresentable),
    }
}

fn links(node: Node<'_, '_>) -> impl Iterator<Item = String> {
    let all = node.descendants();
    all.filter_map(|n| embedded::folder(n.attribute((XLINK, "href"))?).ok())
}

/// Whether a save has to move, remove or name anything.
fn needed(before: &Model, after: &Model) -> Result<bool> {
    let mut any = false;
    for &id in before.order() {
        any |= !drawings(before, id)?.is_empty();
    }
    if !any {
        return Ok(false);
    }
    if before.order() != after.order() || crate::sheet::metadata_changed(before, after) {
        return Ok(true);
    }
    for &id in before.order() {
        let changed = match (before.object(id)?, after.object(id)?) {
            (Object::Table(old), Object::Table(new)) => {
                (!old.drawings().is_empty() || !new.drawings().is_empty()) && old != new
            }
            _ => return Err(Error::Unrepresentable),
        };
        if changed {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What a drawing is, without its place and the cells it reads.
fn alike(old: &SheetDrawing, new: &SheetDrawing) -> std::result::Result<(), Option<ChartLoss>> {
    let pair = [old, new].map(std::slice::from_ref);
    if let (SheetGraphic::Chart(_), SheetGraphic::Chart(_)) = (&old.graphic, &new.graphic) {
        let changed = changed_charts(pair[0], pair[1]).into_iter();
        if let Some((_, loss)) = { changed }.find(|(_, loss)| !loss.follows_cells()) {
            return Err(Some(loss));
        }
    } else if old.graphic != new.graphic {
        return Err(None);
    }
    let same = old.name == new.name
        && old.alt_text == new.alt_text
        && old.follow == new.follow
        && (old.visible, old.printed) == (new.visible, new.printed);
    if same { Ok(()) } else { Err(None) }
}

/// For each drawing its place among those of the file. Some may be gone, but none is new.
fn origins(sheet: ObjectId, old: &[SheetDrawing], new: &[SheetDrawing]) -> Result<Vec<usize>> {
    let refused = |at: usize, loss: Option<ChartLoss>| match (loss, &new[at].graphic) {
        (None, graphic) if !matches!(graphic, SheetGraphic::Chart(_)) => Error::Unrepresentable,
        (loss, _) => {
            let loss = loss.unwrap_or(ChartDetail::Added.into());
            Error::Model(ModelError::chart_loss(sheet, Some(at as u32), loss))
        }
    };
    if old.len() == new.len() {
        for (at, (old, new)) in old.iter().zip(new).enumerate() {
            alike(old, new).map_err(|loss| refused(at, loss))?;
        }
        return Ok((0..old.len()).collect());
    }
    let mut next = 0;
    let mut found = Vec::with_capacity(new.len());
    for (at, drawing) in new.iter().enumerate() {
        let same = old[next..]
            .iter()
            .position(|old| alike(old, drawing).is_ok());
        next += same.ok_or_else(|| refused(at, None))?;
        found.push(next);
        next += 1;
    }
    Ok(found)
}

fn point(
    node: Node<'_, '_>,
    namespace: &str,
    [x, y]: [&str; 2],
    (old, new): (&[u64; 2], &[u64; 2]),
    edits: &mut Edits,
) -> Result<()> {
    for (key, (old, new)) in [x, y].into_iter().zip(old.iter().zip(new)) {
        if old != new {
            attribute(node, namespace, key, &cm(i128::from(*new)), edits)?;
        }
    }
    Ok(())
}

/// Gives a drawing its new place and answers with the cell that holds it.
fn place(
    node: Node<'_, '_>,
    (old, new): (&DrawingAnchor, &DrawingAnchor),
    (was, now): (&str, &str),
    edits: &mut Edits,
) -> Result<Option<(u32, u32)>> {
    let offset = ["x", "y"];
    let extent = ["width", "height"];
    let cell = |at: &CellPoint| Some((at.row, at.column));
    Ok(match (old, new) {
        (DrawingAnchor::Cells([from, to]), DrawingAnchor::Cells([start, end])) => {
            point(node, SVG, offset, (&from.offset, &start.offset), edits)?;
            if was != now || (to.row, to.column) != (end.row, end.column) {
                let at = crate::sheet::reference(end.row, end.column);
                let address = format!("{}.{at}", quoted_sheet(now));
                attribute(node, TABLE, "end-cell-address", &address, edits)?;
            }
            point(
                node,
                TABLE,
                ["end-x", "end-y"],
                (&to.offset, &end.offset),
                edits,
            )?;
            cell(start)
        }
        (
            DrawingAnchor::Cell { from, size },
            DrawingAnchor::Cell {
                from: start,
                size: next,
            },
        ) => {
            point(node, SVG, offset, (&from.offset, &start.offset), edits)?;
            point(node, SVG, extent, (size, next), edits)?;
            cell(start)
        }
        (DrawingAnchor::Sheet { at, size }, DrawingAnchor::Sheet { at: to, size: next }) => {
            point(node, SVG, offset, (at, to), edits)?;
            point(node, SVG, extent, (size, next), edits)?;
            None
        }
        _ => return Err(Error::Unrepresentable),
    })
}

/// The names of cells that an object wants to hear about, which may be in quotes.
fn listed(text: &str) -> Vec<&str> {
    let mut quoted = false;
    text.split(|c: char| {
        quoted ^= c == '\'';
        c.is_whitespace() && !quoted
    })
    .filter(|part| !part.is_empty())
    .collect()
}

struct Book<'a> {
    parts: &'a Parts,
    was: Vec<(ObjectId, &'a str)>,
    now: Vec<(ObjectId, &'a str)>,
    used: BTreeSet<String>,
}

impl Book<'_> {
    fn free_folder(&mut self) -> Result<String> {
        let folder = (1..=u16::MAX)
            .map(|n| format!("Object {n}"))
            .find(|folder| !self.used.contains(&folder.to_ascii_lowercase()))
            .ok_or(Error::Limit)?;
        self.used.insert(folder.to_ascii_lowercase());
        Ok(folder)
    }

    fn chart(
        &mut self,
        object: Node<'_, '_>,
        (old, new): (&Chart, &Chart),
        copied: bool,
        plan: &mut Plan,
        edits: &mut Edits,
    ) -> Result<()> {
        let path = chart_source(self.parts, object)?;
        let folder = path.strip_suffix(CONTENT).ok_or(Error::Unrepresentable)?;
        plan.charts.insert(folder.to_owned());
        if old == new && self.was == self.now && !copied {
            return Ok(());
        }
        let source = self.parts.text(&path)?;
        let xml = relocate(source, (old, &self.was), (new, &self.now))?;
        if copied {
            let fresh = self.free_folder()?;
            attribute(object, XLINK, "href", &format!("./{fresh}"), edits)?;
            plan.parts.push((format!("{fresh}/{CONTENT}"), xml));
            plan.copies.insert(format!("{fresh}/"), folder.to_owned());
        } else if xml != source {
            plan.parts.push((path, xml));
        }
        let key = (DRAW, "notify-on-update-of-ranges");
        if let Some(attr) = object.attribute_node(key) {
            let moves = Moves::between(old, new)?;
            let mut next = Vec::new();
            for part in listed(attr.value()) {
                match moves.address(part, &self.was, &self.now) {
                    Ok(None) => next.push(part.to_owned()),
                    Ok(Some(moved)) => next.push(moved),
                    Err(_) => {
                        next = vec![moves.list(&self.now)?];
                        break;
                    }
                }
            }
            edits.replace(attr.range_value(), escape(&next.join(" "))?);
        }
        Ok(())
    }
}

pub(in crate::odf) fn prepare(parts: &Parts, before: &Model, after: &Model) -> Result<Plan> {
    let mut plan = Plan::default();
    if !needed(before, after)? {
        return Ok(plan);
    }
    let original = parts.text(CONTENT)?;
    let tree = parse(original)?;
    let root = tree.root_element();
    let sheets: Vec<_> = units(body(root, DocumentApp::Table)?, DocumentApp::Table).collect();
    if sheets.len() != before.order().len() {
        return Err(Error::InvalidPackage);
    }
    let mut stored = BTreeMap::new();
    let mut edits = Edits::default();
    for (&sheet, &id) in sheets.iter().zip(before.order()) {
        let nodes = held(sheet)?;
        if nodes.len() != drawings(before, id)?.len() {
            return Err(Error::Unrepresentable);
        }
        for list in sheet
            .children()
            .filter(|n| n.has_tag_name((TABLE, "shapes")))
        {
            if !list.children().all(|n| super::drawn(n) || !n.is_element()) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(list.range(), String::new());
        }
        for (node, _) in nodes.iter().filter(|(_, at)| at.is_some()) {
            edits.replace(node.range(), String::new());
        }
        stored.insert(id, (nodes, BTreeSet::new()));
    }
    let (was, now) = (names(before), names(after));
    let used = parts
        .names()
        .map(str::to_owned)
        .chain(links(root))
        .filter_map(|name| Some(name.split('/').next()?.to_ascii_lowercase()))
        .collect();
    let mut book = Book {
        parts,
        was: borrowed(&was),
        now: borrowed(&now),
        used,
    };
    for &id in after.order() {
        let source = after.copy_source(id).unwrap_or(id);
        let new = drawings(after, id)?;
        let Some((nodes, kept)) = stored.get_mut(&source) else {
            if new.is_empty() {
                continue;
            }
            return Err(Error::Unrepresentable);
        };
        let old = drawings(before, source)?;
        let name = |names: &[(ObjectId, String)], id| {
            let found = names.iter().find(|(own, _)| *own == id);
            found.map_or_else(String::new, |(_, name)| name.clone())
        };
        let (was, now) = (name(&was, source), name(&now, id));
        for (origin, new) in origins(id, old, new)?.into_iter().zip(new) {
            let (node, old) = (nodes[origin].0, &old[origin]);
            let copied = id != source;
            if !copied {
                kept.insert(origin);
            }
            let mut local = Edits::default();
            let at = place(node, (&old.anchor, &new.anchor), (&was, &now), &mut local)?;
            if let (SheetGraphic::Chart(before), SheetGraphic::Chart(after)) =
                (&old.graphic, &new.graphic)
            {
                let mut objects = node.children().filter(|n| n.has_tag_name((DRAW, "object")));
                let object = objects.next().ok_or(Error::Unrepresentable)?;
                book.chart(object, (before, after), copied, &mut plan, &mut local)?;
            } else if copied && old.untracked {
                return Err(Error::Unrepresentable);
            }
            if copied {
                for attr in node.descendants().flat_map(|n| n.attributes()) {
                    if attr.name() == "id" && matches!(attr.namespace(), Some(XML | DRAW)) {
                        local.replace(attr.range(), String::new());
                    }
                }
            }
            let markup = Fragment::new(local.apply_node(node)?, Some(node))?;
            match at {
                None => plan.pages.entry(id).or_default().push(markup),
                Some((row, column)) => {
                    let text = |n: &Node<'_, '_>| n.is_element() && !super::drawn(*n);
                    let front = !node
                        .prev_siblings()
                        .skip(1)
                        .any(|n| text(&n) && !n.has_tag_name((OFFICE, "annotation")));
                    let rows = plan.rows.entry(id).or_default().entry(row).or_default();
                    rows.entry(column)
                        .or_default()
                        .push(Piece { markup, front });
                }
            }
        }
    }
    for (nodes, kept) in stored.values() {
        let lost = nodes
            .iter()
            .enumerate()
            .filter(|(at, _)| !kept.contains(at));
        for path in lost.flat_map(|(_, (node, _))| links(*node)) {
            plan.charts.insert(format!("{path}/"));
            plan.gone.insert(path);
        }
    }
    let mut source = parts.clone();
    source.set(
        CONTENT,
        crate::odf::preserve_extension(root, edits.apply(original)?)?,
    )?;
    plan.source = Some(source);
    Ok(plan)
}

fn tail(owner: Node<'_, '_>, first: u32, values: &Row) -> Result<String> {
    let mut xml = String::new();
    let mut next = first;
    for (&column, pieces) in values.range(first..) {
        if column > next {
            let gap = column - next;
            append(
                &mut xml,
                &format!(
                    r#"<table:table-cell xmlns:table="{TABLE}" table:number-columns-repeated="{gap}"/>"#
                ),
            )?;
        }
        append(
            &mut xml,
            &format!(r#"<table:table-cell xmlns:table="{TABLE}">"#),
        )?;
        for piece in pieces {
            append(&mut xml, &piece.markup.render(owner, true)?)?;
        }
        append(&mut xml, "</table:table-cell>")?;
        next = column + 1;
    }
    Ok(xml)
}

fn attach(row: Node<'_, '_>, values: &Row, edits: &mut Edits) -> Result<()> {
    let mut next = 0;
    for cell in cells(row) {
        let span = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
        split(cell, COLUMN_REPEAT, span, values, edits, |pieces, patch| {
            let first = cell.children().find(|n| {
                n.is_element()
                    && !n.has_tag_name((TABLE, "cell-range-source"))
                    && !n.has_tag_name((OFFICE, "annotation"))
            });
            let mut sides = [String::new(), String::new()];
            for piece in pieces {
                let side = &mut sides[usize::from(!piece.front || first.is_none())];
                append(side, &piece.markup.render(cell, false)?)?;
            }
            let [front, back] = sides;
            if let Some(first) = first.filter(|_| !front.is_empty()) {
                let at = first.range().start;
                patch.replace(at..at, front);
            }
            if !back.is_empty() {
                patch.append(cell, back)?;
            }
            Ok(())
        })?;
    }
    let more = tail(row, next, values)?;
    if !more.is_empty() {
        edits.append(row, more)?;
    }
    Ok(())
}

fn near(a: &DrawingAnchor, b: &DrawingAnchor) -> bool {
    let close = |a: &[u64; 2], b: &[u64; 2]| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < ROUNDED);
    let same = |a: &CellPoint, b: &CellPoint| {
        (a.row, a.column) == (b.row, b.column) && close(&a.offset, &b.offset)
    };
    match (a, b) {
        (DrawingAnchor::Cells(a), DrawingAnchor::Cells(b)) => {
            a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (
            DrawingAnchor::Cell { from, size },
            DrawingAnchor::Cell {
                from: at,
                size: other,
            },
        ) => same(from, at) && close(size, other),
        (
            DrawingAnchor::Sheet { at, size },
            DrawingAnchor::Sheet {
                at: to,
                size: other,
            },
        ) => close(at, to) && close(size, other),
        _ => false,
    }
}

impl Plan {
    fn manifest(&self, gone: &BTreeSet<&str>, out: &mut Parts) -> Result<()> {
        if gone.is_empty() && self.copies.is_empty() {
            return Ok(());
        }
        let source = out.text(INDEX)?;
        let tree = parse(source)?;
        let root = tree.root_element();
        let mut edits = Edits::default();
        let mut added = String::new();
        let entries = root
            .children()
            .filter(|n| n.has_tag_name((MANIFEST, "file-entry")));
        for node in entries {
            let Some(attr) = node.attribute_node((MANIFEST, "full-path")) else {
                continue;
            };
            let path = attr.value();
            if gone.iter().any(|own| within(path, own)) {
                edits.replace(node.range(), String::new());
            }
            for (fresh, origin) in &self.copies {
                if let Some(suffix) = path.strip_prefix(origin.as_str()) {
                    let mut local = Edits::default();
                    local.replace(attr.range_value(), escape(&format!("{fresh}{suffix}"))?);
                    append(&mut added, &local.apply_node(node)?)?;
                }
            }
        }
        if !added.is_empty() {
            edits.append(root, added)?;
        }
        let result = edits.apply(source)?;
        out.set(INDEX, result)
    }

    /// Puts the drawings back and checks that the file says what the document does.
    pub(in crate::odf) fn finish(&self, after: &Model, out: &mut Parts) -> Result<()> {
        if self.source.is_none() {
            return Ok(());
        }
        for (path, xml) in &self.parts {
            if out.contains(path) {
                out.set(path, xml.clone())?;
            } else {
                out.add(path, xml.clone())?;
            }
        }
        for (fresh, origin) in &self.copies {
            let all: Vec<_> = out
                .names()
                .filter(|n| n.starts_with(origin.as_str()))
                .collect();
            let all: Vec<_> = all.into_iter().map(str::to_owned).collect();
            for name in all {
                let path = format!("{fresh}{}", &name[origin.len()..]);
                if !out.contains(&path) {
                    let bytes = out.bytes(&name)?.to_vec();
                    out.add_bytes(&path, bytes)?;
                }
            }
        }
        let source = out.text(CONTENT)?;
        let tree = parse(source)?;
        let root = tree.root_element();
        let mut edits = Edits::default();
        for (sheet, id) in
            units(body(root, DocumentApp::Table)?, DocumentApp::Table).zip(after.order())
        {
            if let Some(rows) = self.rows.get(id) {
                let mut next = 0;
                for row in axis(sheet, "table-row", ROW_GROUPS) {
                    let span = extent(row, ROW_REPEAT, &mut next, ROWS)?;
                    split(row, ROW_REPEAT, span, rows, &mut edits, |values, patch| {
                        attach(row, values, patch)
                    })?;
                }
                extend_sheet(sheet, rows, next, &mut edits, |values| {
                    tail(sheet, 0, values)
                })?;
            }
            if let Some(pieces) = self.pages.get(id) {
                let mut list = format!(r#"<table:shapes xmlns:table="{TABLE}">"#);
                for piece in pieces {
                    append(&mut list, &piece.render(sheet, true)?)?;
                }
                append(&mut list, "</table:shapes>")?;
                let first = sheet.children().find(|n| {
                    n.tag_name().namespace() == Some(TABLE)
                        && (n.tag_name().name().starts_with("table-column")
                            || n.tag_name().name().starts_with("table-header")
                            || n.tag_name().name().starts_with("table-row"))
                });
                match first {
                    Some(node) => edits.replace(node.range().start..node.range().start, list),
                    None => edits.append(sheet, list)?,
                }
            }
        }
        let content = crate::odf::preserve_extension(root, edits.apply(source)?)?;
        let tree = parse(&content)?;
        let linked: BTreeSet<_> = links(tree.root_element()).collect();
        let gone = self.gone.iter().filter(|path| !linked.contains(*path));
        let gone: BTreeSet<_> = gone.map(String::as_str).collect();
        out.set(CONTENT, content.clone())?;
        self.manifest(&gone, out)?;
        let lost = out
            .names()
            .filter(|name| gone.iter().any(|own| within(name, own)));
        for name in lost.map(str::to_owned).collect::<Vec<_>>() {
            out.remove(&name)?;
        }
        verify(after, out)
    }
}

/// Whether a part is this one or lies in this folder.
fn within(path: &str, own: &str) -> bool {
    path.strip_prefix(own)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn verify(after: &Model, out: &Parts) -> Result<()> {
    let tree = parse(out.text(CONTENT)?)?;
    let root = tree.root_element();
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let styles = out.contains(STYLES);
    let styles = styles
        .then(|| crate::odf::styles(out, version))
        .transpose()?;
    let mut reader = Reader::new(out, root, styles.as_ref().map(|doc| doc.root_element()))?;
    let names = names(after);
    let sheets = borrowed(&names);
    let mut remaining = MAX_EXPANDED_BYTES;
    for (sheet, &id) in
        units(body(root, DocumentApp::Table)?, DocumentApp::Table).zip(after.order())
    {
        let found = reader.read(sheet, &sheets, &mut remaining)?;
        let wanted = drawings(after, id)?;
        // Within one cell the drawings before its text come first, which moves none of them.
        let same = |a: &SheetDrawing, b: &SheetDrawing| {
            a.name == b.name && a.graphic == b.graphic && near(&a.anchor, &b.anchor)
        };
        let mut left: Vec<_> = found.iter().collect();
        for drawing in wanted {
            let at = left.iter().position(|own| same(own, drawing));
            left.remove(at.ok_or(Error::Unrepresentable)?);
        }
        if !left.is_empty() {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
