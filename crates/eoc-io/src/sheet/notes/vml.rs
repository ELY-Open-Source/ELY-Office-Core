use super::*;
use crate::opc::picture::set_attribute;

pub(super) const V: &str = "urn:schemas-microsoft-com:vml";
const X: &str = "urn:schemas-microsoft-com:office:excel";
const O: &str = "urn:schemas-microsoft-com:office:office";
const NOTE_TYPE: &str = "_x0000_t202";

fn text(node: Node<'_, '_>) -> Result<String> {
    if node.children().any(|n| !n.is_text()) {
        return Err(Error::Unrepresentable);
    }
    Ok(node.children().filter_map(|n| n.text()).collect())
}

fn style_visibility(style: &str) -> Option<&str> {
    style
        .split(';')
        .filter_map(|s| s.split_once(':'))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case("visibility"))
        .map(|(_, value)| value.trim())
        .next_back()
}

fn visible(shape: Node<'_, '_>, data: Node<'_, '_>) -> Result<bool> {
    if let Some(flag) = child(data, "Visible")? {
        return match text(flag)?.trim() {
            "" | "True" | "true" | "t" | "1" => Ok(true),
            "False" | "false" | "f" | "0" => Ok(false),
            _ => Err(Error::InvalidXml),
        };
    }
    Ok(shape
        .attribute("style")
        .and_then(style_visibility)
        .is_some_and(|s| s.eq_ignore_ascii_case("visible")))
}

#[derive(Clone, Copy)]
struct Note<'a, 'i> {
    shape: Node<'a, 'i>,
    data: Node<'a, 'i>,
}

fn notes<'a, 'i>(doc: &'a Document<'i>) -> Result<BTreeMap<Cell, Note<'a, 'i>>> {
    let mut notes = BTreeMap::new();
    let mut shapes = BTreeSet::new();
    for data in doc.descendants().filter(|n| {
        n.has_tag_name((X, "ClientData"))
            && n.attribute("ObjectType") == Some("Note")
            && xml::selected(*n)
    }) {
        let shape = data
            .parent_element()
            .filter(|n| n.has_tag_name((V, "shape")))
            .ok_or(Error::Unsupported)?;
        let row = number(text(one(data, "Row")?)?.trim())?;
        let column = number(text(one(data, "Column")?)?.trim())?;
        if row >= ROWS
            || column >= COLUMNS
            || !shapes.insert(shape.range().start)
            || notes.insert((row, column), Note { shape, data }).is_some()
        {
            return Err(Error::InvalidXml);
        }
    }
    Ok(notes)
}

pub(super) struct Shown {
    pub visible: bool,
    pub corners: Option<[CellPoint; 2]>,
}

const PIXEL_EMU: u64 = 9525;

/// The corners of an anchor in cells and pixels. One that cannot be read leaves the place open.
fn places(data: Node<'_, '_>) -> Result<Option<[CellPoint; 2]>> {
    let Some(anchor) = child(data, "Anchor")? else {
        return Ok(None);
    };
    let fields = text(anchor)?;
    let fields: Option<Vec<u32>> = fields.split(',').map(|n| n.trim().parse().ok()).collect();
    let Some(&[left, x, top, y, right, last_x, bottom, last_y]) = fields.as_deref() else {
        return Ok(None);
    };
    let corner = |row, column, offset: [u32; 2]| CellPoint {
        row,
        column,
        offset: offset.map(|pixels| u64::from(pixels) * PIXEL_EMU),
    };
    Ok(Some([
        corner(top, left, [x, y]),
        corner(bottom, right, [last_x, last_y]),
    ]))
}

pub(super) fn shown(doc: &Document<'_>) -> Result<BTreeMap<Cell, Shown>> {
    notes(doc)?
        .into_iter()
        .map(|(at, n)| {
            let shown = Shown {
                visible: visible(n.shape, n.data)?,
                corners: places(n.data)?,
            };
            Ok((at, shown))
        })
        .collect()
}

/// The shapes of the notes for use in another part.
pub(super) fn shapes(doc: &Document<'_>) -> Result<BTreeMap<Cell, Result<String>>> {
    Ok(notes(doc)?
        .into_iter()
        .map(|(at, note)| {
            let related = note
                .shape
                .descendants()
                .flat_map(|n| n.attributes())
                .any(|a| {
                    a.name() == "relid"
                        || a.namespace()
                            .is_some_and(|ns| ns.ends_with("/relationships"))
                });
            let shape = if related {
                Err(Error::Unrepresentable)
            } else {
                standalone(note.shape)
            };
            (at, shape)
        })
        .collect())
}

fn carried(raw: &str, from: Item<'_>, to: Item<'_>, id: &str) -> Result<String> {
    let doc = xml::parse(raw)?;
    let (_, note) = notes(&doc)?.pop_first().ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    set_attribute(note.shape, "id", id, &mut edits)?;
    if let Some(attr) = note.shape.attribute_node((O, "spid")) {
        edits.replace(attr.range_value(), id.to_owned());
    }
    relocate(note, from.cell, to.cell, &mut edits)?;
    if from.visible != to.visible {
        show(note, to.visible.ok_or(Error::Unrepresentable)?, &mut edits)?;
    }
    edits.apply(raw)
}

pub(super) fn empty(doc: &Document<'_>) -> bool {
    let root = doc.root_element();
    let declaration = note_type();
    root.attributes().len() == 0
        && root.children().all(|n| {
            n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
                || n.has_tag_name((V, "shapetype")) && doc.input_text()[n.range()] == declaration
        })
}

fn show(note: Note<'_, '_>, shown: bool, edits: &mut Edits) -> Result<()> {
    let mut style = String::new();
    let current = note.shape.attribute("style").unwrap_or_default();
    for segment in current.split(';') {
        if !segment.trim().is_empty()
            && !segment
                .split_once(':')
                .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("visibility"))
        {
            style.push_str(segment);
            style.push(';');
        }
    }
    style.push_str(if shown {
        "visibility:visible"
    } else {
        "visibility:hidden"
    });
    set_attribute(note.shape, "style", &style, edits)?;
    if let Some(flag) = child(note.data, "Visible")? {
        if flag.parent() != Some(note.data) || flag.attributes().len() != 0 {
            return Err(Error::Unrepresentable);
        }
        if shown {
            edits.set_inner(flag, "True".into())?;
        } else {
            edits.replace(flag.range(), String::new());
        }
    } else if shown {
        edits.append(note.data, format!(r#"<x:Visible xmlns:x="{X}"/>"#))?;
    }
    Ok(())
}

fn shifted(value: &str, source: Cell, target: Cell) -> Result<String> {
    let mut anchor: [u32; 8] = value
        .split(',')
        .take(9)
        .map(|s| number(s.trim()))
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| Error::Unrepresentable)?;
    for (i, limit, from, to) in [
        (0, COLUMNS, source.1, target.1),
        (2, ROWS, source.0, target.0),
    ] {
        let start = anchor[i];
        let end = anchor[i + 4];
        if end < start || end >= limit {
            return Err(Error::Unrepresentable);
        }
        let width = end - start;
        let moved = i64::from(start) + i64::from(to) - i64::from(from);
        anchor[i] = moved.clamp(0, i64::from(limit - 1 - width)) as u32;
        anchor[i + 4] = anchor[i] + width;
    }
    Ok(anchor.map(|v| v.to_string()).join(", "))
}

fn relocate(note: Note<'_, '_>, from: Cell, to: Cell, edits: &mut Edits) -> Result<()> {
    for (name, n) in [("Row", to.0), ("Column", to.1)] {
        let node = one(note.data, name)?;
        if node.parent() != Some(note.data) {
            return Err(Error::Unrepresentable);
        }
        edits.set_inner(node, n.to_string())?;
    }
    if let Some(anchor) = child(note.data, "Anchor")? {
        if anchor.parent() != Some(note.data) {
            return Err(Error::Unrepresentable);
        }
        edits.set_inner(anchor, shifted(&text(anchor)?, from, to)?)?;
    }
    Ok(())
}

fn shape(id: &str, (row, column): Cell, place: Option<NoteBox>, shown: bool) -> String {
    let corners = corners((row, column), place).map(|corner| {
        let [x, y] = corner.offset.map(|n| (n + PIXEL_EMU / 2) / PIXEL_EMU);
        format!("{}, {x}, {}, {y}", corner.column, corner.row)
    });
    let anchor = corners.join(", ");
    let flag = if shown { "<x:Visible/>" } else { "" };
    let style = if shown { "visible" } else { "hidden" };
    format!(
        r##"<v:shape xmlns:v="{V}" xmlns:x="{X}" id="{id}" type="#{NOTE_TYPE}" style="position:absolute;width:96pt;height:55.5pt;visibility:{style}" fillcolor="#ffffe1"><v:textbox/><x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{anchor}</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{row}</x:Row><x:Column>{column}</x:Column>{flag}</x:ClientData></v:shape>"##
    )
}

fn note_type() -> String {
    format!(
        r#"<v:shapetype xmlns:v="{V}" xmlns:o="{O}" id="{NOTE_TYPE}" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>"#
    )
}

fn append(
    root: Node<'_, '_>,
    new: BTreeMap<Cell, (bool, Option<NoteBox>)>,
    plan: &Plan<'_>,
    edits: &mut Edits,
) -> Result<()> {
    if new.is_empty() {
        return Ok(());
    }
    let mut ids = BTreeSet::new();
    for node in root.descendants().filter(Node::is_element) {
        if let Some(id) = node.attribute("id")
            && (!ids.insert(id)
                || id == NOTE_TYPE
                    && (!node.has_tag_name((V, "shapetype"))
                        || node.attribute((O, "spt")).is_some_and(|v| v != "202")))
        {
            return Err(Error::Unrepresentable);
        }
        if let Some(id) = node.attribute((O, "spid")) {
            ids.insert(id);
        }
    }
    let mut extra = String::new();
    if !ids.contains(NOTE_TYPE) {
        extra = note_type();
    }
    let mut available = (1025..=u32::MAX)
        .map(|n| format!("_x0000_s{n}"))
        .filter(|n| !ids.contains(n.as_str()));
    for (at, (shown, place)) in new {
        let id = available.next().ok_or(Error::Limit)?;
        let source = plan
            .carried
            .get(&at)
            .and_then(|note| Some((note.shape.as_deref()?, note.previous)));
        let markup = match source {
            Some((raw, previous)) => {
                let note = plan.added.get(&at).ok_or(Error::Unrepresentable)?;
                carried(raw, previous, *note, &id)?
            }
            None => shape(&id, at, place, shown),
        };
        push(&mut extra, &markup)?;
    }
    edits.append(root, extra)
}

pub(super) fn apply(
    existing: Option<&Document<'_>>,
    plan: &Plan<'_>,
    class: Conformance,
) -> Result<Option<String>> {
    let blank;
    let doc = if let Some(doc) = existing {
        doc
    } else if class == Conformance::Strict {
        return Ok(None);
    } else {
        blank = xml::parse("<xml/>")?;
        &blank
    };
    let root = doc.root_element();
    if !root.has_tag_name("xml") {
        return Err(Error::Unrepresentable);
    }
    let notes = notes(doc)?;
    let mut edits = Edits::default();
    let mut new = BTreeMap::new();
    for (&at, change) in &plan.changes {
        if let Some(&note) = notes.get(&at) {
            if note.shape.parent() != Some(root)
                || note
                    .shape
                    .children()
                    .filter(|n| n.has_tag_name((X, "ClientData")))
                    .count()
                    != 1
            {
                return Err(Error::Unrepresentable);
            }
            let Some(next) = change.next else {
                edits.replace(note.shape.range(), String::new());
                continue;
            };
            if next.cell != at {
                relocate(note, at, next.cell, &mut edits)?;
            }
            if next.visible != change.previous.visible {
                show(
                    note,
                    next.visible.ok_or(Error::Unrepresentable)?,
                    &mut edits,
                )?;
            }
        } else if class == Conformance::Transitional
            && let Some(next) = change.next
            && let Some(shown) = next.visible
        {
            new.insert(next.cell, (shown, next.place));
        }
    }
    if class == Conformance::Transitional {
        for (&at, note) in &plan.added {
            // The note of a thread has a box as well, always hidden.
            new.insert(at, (note.visible.unwrap_or(false), note.place));
        }
    }
    let occupied = |at: &Cell| notes.contains_key(at) && !plan.changes.contains_key(at);
    if new.keys().any(occupied)
        || plan.added.keys().any(occupied)
        || plan
            .changes
            .values()
            .filter_map(|c| c.next)
            .any(|n| occupied(&n.cell))
    {
        return Err(Error::Unrepresentable);
    }
    append(root, new, plan, &mut edits)?;
    let changed = edits.apply(doc.input_text())?;
    if changed == doc.input_text() {
        Ok(None)
    } else {
        Ok(Some(changed))
    }
}
