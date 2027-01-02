//! Form controls after MS-XLSX 2.6 and ECMA-376-4 §19.4. The worksheet, the property part, the drawing
//! and the VML shape each hold a part of one control. Excel reads the property part before the VML.
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use eoc_model::{
    BarKind, CellAddress, CellPoint, CellRange, CheckState, Control, ControlKind, DiagnosticKind,
    DrawingAnchor, DrawingFollow, Format, Location, Model, ObjectId, SheetDrawing, SheetGraphic,
    Table,
};
use roxmltree::{Document, Node};

use super::constraints::flag;
use super::drawings::{edit_as, namespace, point};
use super::update::reference;
use super::{COLUMNS, ROWS, area, child, number, region, root};
use crate::opc::{Opc, picture::set_attribute};
use crate::xml::{self, Edits, escape};
use crate::{Error, Parts, Result, chart};

const V: &str = "urn:schemas-microsoft-com:vml";
const X: &str = "urn:schemas-microsoft-com:office:excel";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const BROKEN: &str = "#REF!";
const PIXEL: u64 = 9525;

mod build;

type Sheets<'a> = [(ObjectId, &'a str)];

/// Every control and embedded object of a worksheet. Both branches of an alternative name the same shape.
fn nodes<'a, 'i>(sheet: Node<'a, 'i>, ns: &str) -> Result<Vec<(u32, Node<'a, 'i>)>> {
    let mut found: Vec<(u32, Node<'a, 'i>)> = Vec::new();
    for node in sheet
        .descendants()
        .filter(|n| n.has_tag_name((ns, "control")) || n.has_tag_name((ns, "oleObject")))
    {
        let shape = number(node.attribute("shapeId").ok_or(Error::InvalidXml)?)?;
        if found.iter().all(|(known, _)| *known != shape) {
            found.push((shape, node));
        }
    }
    Ok(found)
}

fn inner<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| n.has_tag_name((ns, name)))
}

/// Place, print setting, macro and, for ActiveX, the linked cells.
fn settings<'a, 'i>(node: Node<'a, 'i>, ns: &str) -> Option<Node<'a, 'i>> {
    inner(node, ns, "controlPr").or_else(|| inner(node, ns, "objectPr"))
}

fn range(text: &str, own: ObjectId, sheets: &Sheets<'_>) -> Option<CellRange> {
    let text = text.trim();
    if text.contains('!') {
        return chart::parse_reference(text, sheets, false).ok();
    }
    let (rows, columns) = area(&text.replace('$', "")).ok()?;
    Some(region(own, rows, columns))
}

fn cell(text: &str, own: ObjectId, sheets: &Sheets<'_>) -> Option<CellAddress> {
    let range = range(text, own, sheets)?;
    (range.row_count == 1 && range.column_count == 1).then_some(CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    })
}

fn written(range: CellRange, own: ObjectId, sheets: &Sheets<'_>) -> Result<String> {
    if range.table != own {
        return chart::reference(range, sheets, false);
    }
    let absolute = |row, column| {
        let label = reference(row, column);
        let letters = label.trim_end_matches(|c: char| c.is_ascii_digit());
        format!("${letters}${}", row + 1)
    };
    let first = absolute(range.first_row, range.first_column);
    if range.row_count == 1 && range.column_count == 1 {
        return Ok(first);
    }
    let last = absolute(
        range.first_row + range.row_count - 1,
        range.first_column + range.column_count - 1,
    );
    Ok(format!("{first}:{last}"))
}

fn place(
    control: Node<'_, '_>,
    ns: &str,
    x: &str,
) -> Result<Option<(DrawingAnchor, DrawingFollow)>> {
    let Some(anchor) = settings(control, ns).and_then(|n| inner(n, ns, "anchor")) else {
        return Ok(None);
    };
    let corner =
        |name| -> Result<CellPoint> { point(inner(anchor, ns, name).ok_or(Error::InvalidXml)?, x) };
    let (from, to) = (corner("from")?, corner("to")?);
    if to.row < from.row || to.column < from.column {
        return Err(Error::InvalidXml);
    }
    let set = |key| -> Result<bool> { Ok(flag(anchor, key)? == Some(true)) };
    let follow = match (set("moveWithCells")?, set("sizeWithCells")?) {
        (_, true) => DrawingFollow::Resize,
        (true, false) => DrawingFollow::Move,
        (false, false) => DrawingFollow::Fixed,
    };
    Ok(Some((DrawingAnchor::Cells([from, to]), follow)))
}

fn integer(node: Node<'_, '_>, key: &str, default: i32) -> Result<i32> {
    node.attribute(key).map_or(Ok(default), |v| {
        v.trim().parse().map_err(|_| Error::InvalidXml)
    })
}

fn chosen(node: Node<'_, '_>, multiple: bool) -> Result<Vec<u32>> {
    if !multiple {
        let one = integer(node, "sel", 0)?;
        return Ok(u32::try_from(one)
            .ok()
            .filter(|&n| n > 0)
            .into_iter()
            .collect());
    }
    let mut all = Vec::new();
    for item in node.attribute("multiSel").unwrap_or("").split(',') {
        if !item.trim().is_empty() {
            all.push(number(item.trim())?);
        }
    }
    all.retain(|&n| n > 0);
    all.sort_unstable();
    all.dedup();
    Ok(all)
}

/// None for a kind that no current Excel can insert, such as the parts of a dialog sheet.
fn kind(node: Node<'_, '_>, own: ObjectId, sheets: &Sheets<'_>) -> Result<Option<ControlKind>> {
    let checked = match node.attribute("checked") {
        Some("Checked") => CheckState::On,
        Some("Mixed") => CheckState::Mixed,
        _ => CheckState::Off,
    };
    let kind = node.attribute("objectType").ok_or(Error::InvalidXml)?;
    Ok(Some(match kind {
        "Button" => ControlKind::Button,
        "Label" => ControlKind::Label,
        "GBox" => ControlKind::GroupBox,
        "CheckBox" => ControlKind::CheckBox(checked),
        "Radio" => ControlKind::OptionButton {
            first: flag(node, "firstButton")? == Some(true),
            on: checked == CheckState::On,
        },
        "List" | "Drop" => {
            let multiple = matches!(node.attribute("seltype"), Some("multi" | "extended"));
            ControlKind::List {
                items: node
                    .attribute("fmlaRange")
                    .and_then(|text| range(text, own, sheets)),
                chosen: chosen(node, multiple)?,
                multiple,
                top: node.attribute("val").map_or(Ok(0), number)?,
                drop: (kind == "Drop")
                    .then(|| node.attribute("dropLines").map_or(Ok(8), number))
                    .transpose()?,
            }
        }
        "Scroll" | "Spin" => {
            let (min, max) = (integer(node, "min", 0)?, integer(node, "max", 100)?);
            ControlKind::Bar {
                kind: match (kind, flag(node, "horiz")? == Some(true)) {
                    ("Spin", _) => BarKind::Spinner,
                    (_, true) => BarKind::Horizontal,
                    _ => BarKind::Vertical,
                },
                value: integer(node, "val", 0)?,
                min,
                max: max.max(min),
                step: integer(node, "inc", 1)?,
                page: integer(node, "page", 10)?,
            }
        }
        _ => return Ok(None),
    }))
}

fn shape_id(shape: u32) -> String {
    format!("_x0000_s{shape}")
}

/// The VML shape of a control, by the number that the worksheet gives it.
fn vml<'a, 'i>(doc: &'a Document<'i>, shape: u32) -> Option<Node<'a, 'i>> {
    let id = shape_id(shape);
    doc.descendants().find(|n| {
        n.has_tag_name((V, "shape"))
            && n.attributes()
                .any(|a| matches!(a.name(), "id" | "spid") && a.value() == id)
    })
}

fn caption(shape: Node<'_, '_>) -> String {
    let Some(body) = inner(shape, V, "textbox") else {
        return String::new();
    };
    let words = body
        .descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .filter(|text| !text.trim().is_empty());
    words
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

/// VML gives the size in twentieths of a point.
fn font(shape: Node<'_, '_>) -> Format {
    let Some(node) = shape.descendants().find(|n| n.has_tag_name("font")) else {
        return Format::default();
    };
    let hex = |text: &str| -> Option<[u8; 3]> {
        let digits = text.strip_prefix('#').filter(|d| d.len() == 6)?;
        let [_, red, green, blue] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some([red, green, blue])
    };
    Format {
        font_family: node.attribute("face").map(str::to_owned),
        font_size_hundredths_pt: node
            .attribute("size")
            .and_then(|size| size.trim().parse::<u32>().ok())
            .filter(|size| (20..=8_180).contains(size))
            .and_then(|size| NonZeroU32::new(size * 5)),
        color_rgb: node.attribute("color").and_then(hex),
        ..Format::default()
    }
}

fn legacy(book: &Opc<'_>, path: &str, sheet: Node<'_, '_>) -> Result<Option<String>> {
    child(sheet, "legacyDrawing")?
        .and_then(|n| n.attribute((book.class.rel(), "id")))
        .map(|id| book.related(path, id, "vmlDrawing"))
        .transpose()
}

/// The property part of a control, or none for an embedded control.
fn properties(book: &Opc<'_>, path: &str, control: Node<'_, '_>) -> Option<String> {
    let id = control.attribute((book.class.rel(), "id"))?;
    book.related(path, id, "ctrlProp").ok()
}

/// Controls stand above the other drawings, in the order of the worksheet.
pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    own: ObjectId,
    sheets: &Sheets<'_>,
    remaining: &mut usize,
) -> Result<Vec<SheetDrawing>> {
    let ns = book.class.sheet();
    let found = nodes(sheet, ns)?;
    // A damaged VML part only costs the captions.
    let shapes = legacy(book, path, sheet)?
        .and_then(|part| book.xml(&part).ok())
        .and_then(|text| xml::parse(text).ok());
    let mut controls = Vec::new();
    let mut names = Vec::new();
    for (shape, node) in found {
        crate::stream::checkpoint()?;
        let name = node.attribute("name").unwrap_or("").to_owned();
        names.push((shape, name.clone()));
        let Some((anchor, follow)) = place(node, ns, namespace(book.class))? else {
            continue;
        };
        let settings = settings(node, ns);
        let setting = |key| settings.and_then(|n| n.attribute(key));
        let stored;
        let (kind, link) = match properties(book, path, node) {
            Some(part) => {
                let doc = xml::parse(book.xml(&part)?)?;
                let props = doc.root_element();
                if !props.has_tag_name((X14, "formControlPr")) {
                    return Err(Error::InvalidXml);
                }
                let Some(kind) = kind(props, own, sheets)? else {
                    continue;
                };
                stored = props.attribute("fmlaLink").map(str::to_owned);
                let link = stored.as_deref();
                (kind, link.and_then(|text| cell(text, own, sheets)))
            }
            None => {
                stored = setting("linkedCell").map(str::to_owned);
                let link = stored.as_deref();
                let items = setting("listFillRange").and_then(|text| range(text, own, sheets));
                (
                    ControlKind::Embedded { items },
                    link.and_then(|text| cell(text, own, sheets)),
                )
            }
        };
        let drawn = shapes.as_ref().and_then(|doc| vml(doc, shape));
        let control = Control {
            shape,
            kind,
            caption: drawn.map(caption).unwrap_or_default(),
            font: drawn.map(font).unwrap_or_default(),
            link,
            broken_link: stored.is_some_and(|text| text.trim() == BROKEN),
            macro_name: setting("macro")
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        };
        *remaining = remaining
            .checked_sub(size_of::<SheetDrawing>() + size_of::<Control>() + name.len())
            .ok_or(Error::Limit)?;
        controls.push(SheetDrawing {
            name,
            alt_text: setting("altText").unwrap_or("").to_owned(),
            anchor,
            follow,
            graphic: SheetGraphic::Control(Box::new(control)),
            theme: None,
            references: Vec::new(),
            untracked: false,
            partial: false,
            visible: true,
            printed: settings.map(|n| flag(n, "print")).transpose()?.flatten() != Some(false),
        });
    }
    let known: BTreeSet<_> = controls
        .iter()
        .filter_map(control)
        .map(|control| control.shape)
        .collect();
    // Older files describe a control only in the VML part. Its cells cannot be kept up to date.
    let mut left: BTreeMap<_, _> = names
        .into_iter()
        .filter(|(n, _)| !known.contains(n))
        .collect();
    for data in shapes
        .iter()
        .flat_map(|doc| doc.descendants())
        .filter(|n| n.has_tag_name((X, "ClientData")) && n.attribute("ObjectType") != Some("Note"))
    {
        let shape = data.parent_element().and_then(shape_number).unwrap_or(0);
        if known.contains(&shape) {
            continue;
        }
        let name = left.remove(&shape).unwrap_or_default();
        let bound = data.children().any(|n| {
            n.is_element()
                && n.tag_name().name().starts_with("Fmla")
                && !n.has_tag_name((X, "FmlaMacro"))
        });
        // Without a place and without cells nothing about it can become wrong.
        if name.is_empty() && !bound && inner(data, X, "Anchor").is_none() {
            continue;
        }
        controls.push(unknown(shape, name, stored_anchor(data), bound));
    }
    controls.extend(
        left.into_iter()
            .map(|(shape, name)| unknown(shape, name, None, true)),
    );
    Ok(controls)
}

fn shape_number(shape: Node<'_, '_>) -> Option<u32> {
    shape
        .attributes()
        .filter(|a| matches!(a.name(), "id" | "spid"))
        .find_map(|a| a.value().strip_prefix("_x0000_s")?.parse().ok())
}

/// The corners that a VML shape states, with pixels of the usual size.
fn stored_anchor(data: Node<'_, '_>) -> Option<DrawingAnchor> {
    let text = inner(data, X, "Anchor")?.text()?;
    let parts = text
        .split(',')
        .map(|v| v.trim().parse::<u32>().ok())
        .collect::<Option<Vec<_>>>()?;
    let &[a, b, c, d, e, f, g, h] = &parts[..] else {
        return None;
    };
    let point = |[column, x, row, y]: [u32; 4]| CellPoint {
        row,
        column,
        offset: [x, y].map(|v| u64::from(v) * PIXEL),
    };
    let fits = a <= e && c <= g && e < COLUMNS && g < ROWS;
    fits.then(|| DrawingAnchor::Cells([point([a, b, c, d]), point([e, f, g, h])]))
}

fn unknown(shape: u32, name: String, anchor: Option<DrawingAnchor>, bound: bool) -> SheetDrawing {
    SheetDrawing {
        name,
        alt_text: String::new(),
        anchor: anchor.unwrap_or(DrawingAnchor::Sheet {
            at: [0; 2],
            size: [0; 2],
        }),
        follow: DrawingFollow::Fixed,
        graphic: SheetGraphic::Control(Box::new(Control {
            shape,
            kind: ControlKind::Unknown { bound },
            caption: String::new(),
            font: Format::default(),
            link: None,
            broken_link: false,
            macro_name: None,
        })),
        theme: None,
        references: Vec::new(),
        untracked: false,
        partial: false,
        visible: true,
        printed: true,
    }
}

/// Names the objects that EOC keeps without running or understanding them.
pub(super) fn report(model: &mut Model, id: ObjectId, drawings: &[SheetDrawing]) -> Result<()> {
    for drawing in drawings {
        if !matches!(
            control(drawing).map(|control| &control.kind),
            Some(ControlKind::Embedded { .. } | ControlKind::Unknown { .. })
        ) {
            continue;
        }
        let location = match drawing.anchor {
            DrawingAnchor::Cells([from, to]) => {
                Location::Cells(region(id, from.row..to.row + 1, from.column..to.column + 1))
            }
            _ => Location::Object(id),
        };
        model.report(DiagnosticKind::UnknownLayoutOption, location)?;
    }
    Ok(())
}

fn control(drawing: &SheetDrawing) -> Option<&Control> {
    match &drawing.graphic {
        SheetGraphic::Control(control) => Some(control),
        _ => None,
    }
}

/// Whether a control names a cell of another worksheet that has a new name.
pub(super) fn renamed(table: &Table, own: ObjectId, sheets: [&Sheets<'_>; 2]) -> bool {
    table.drawings().iter().filter_map(control).any(|control| {
        [control.link.map(single), control.items()]
            .into_iter()
            .flatten()
            .filter(|range| range.table != own)
            .any(|range| {
                let [old, new] = sheets.map(|all| {
                    all.iter()
                        .find(|(id, _)| *id == range.table)
                        .map(|(_, name)| *name)
                });
                old != new
            })
    })
}

/// How a linked cell or an entry range changes: not at all, to a new text, or to a broken reference.
struct Targets<'a> {
    own: ObjectId,
    sheets: [&'a Sheets<'a>; 2],
}

impl Targets<'_> {
    fn change(&self, old: Option<CellRange>, new: Option<CellRange>) -> Result<Option<String>> {
        let text = |range: Option<CellRange>, sheets| {
            range.map(|r| written(r, self.own, sheets)).transpose()
        };
        let (before, after) = (text(old, self.sheets[0])?, text(new, self.sheets[1])?);
        Ok((before != after).then(|| after.unwrap_or_else(|| BROKEN.into())))
    }
}

fn single(at: CellAddress) -> CellRange {
    region(at.table, at.row..at.row + 1, at.column..at.column + 1)
}

fn corners(anchor: &DrawingAnchor) -> Result<[CellPoint; 2]> {
    match anchor {
        DrawingAnchor::Cells(points) => Ok(*points),
        _ => Err(Error::Unrepresentable),
    }
}

fn move_corners(
    anchor: Node<'_, '_>,
    ns: &str,
    x: &str,
    old: &[CellPoint; 2],
    new: &[CellPoint; 2],
    edits: &mut Edits,
) -> Result<()> {
    for (side, (a, b)) in ["from", "to"].into_iter().zip(old.iter().zip(new)) {
        let side = inner(anchor, ns, side).ok_or(Error::Unrepresentable)?;
        for (name, before, after) in [
            ("col", u64::from(a.column), u64::from(b.column)),
            ("colOff", a.offset[0], b.offset[0]),
            ("row", a.row.into(), b.row.into()),
            ("rowOff", a.offset[1], b.offset[1]),
        ] {
            if before != after {
                let value = inner(side, x, name).ok_or(Error::Unrepresentable)?;
                edits.set_inner(value, after.to_string())?;
            }
        }
    }
    Ok(())
}

/// VML counts offsets in pixels of the screen that wrote the file. Unchanged ones keep their number.
fn vml_anchor(text: &str, old: &[CellPoint; 2], new: &[CellPoint; 2]) -> Result<String> {
    let mut parts = text
        .split(',')
        .map(|v| v.trim().parse::<u64>().map_err(|_| Error::Unrepresentable))
        .collect::<Result<Vec<_>>>()?;
    if parts.len() != 8 {
        return Err(Error::Unrepresentable);
    }
    for (i, (a, b)) in old.iter().zip(new).enumerate() {
        for (j, (index, before, after)) in [
            (b.column, a.offset[0], b.offset[0]),
            (b.row, a.offset[1], b.offset[1]),
        ]
        .into_iter()
        .enumerate()
        {
            let at = 4 * i + 2 * j;
            parts[at] = index.into();
            if before != after {
                let scaled = (u128::from(after) * u128::from(parts[at + 1]))
                    .checked_div(before.into())
                    .filter(|&v| v > 0)
                    .and_then(|v| u64::try_from(v).ok());
                parts[at + 1] = scaled.unwrap_or(after / PIXEL);
            }
        }
    }
    let parts: Vec<_> = parts.iter().map(u64::to_string).collect();
    Ok(parts.join(", "))
}

fn set_field(data: Node<'_, '_>, name: &str, value: Option<&str>, edits: &mut Edits) -> Result<()> {
    match (inner(data, X, name), value) {
        (Some(node), Some(value)) => edits.set_inner(node, escape(value)?),
        (Some(node), None) => {
            edits.replace(node.range(), String::new());
            Ok(())
        }
        (None, Some(value)) => edits.append(
            data,
            format!(r#"<x:{name} xmlns:x="{X}">{}</x:{name}>"#, escape(value)?),
        ),
        (None, None) => Ok(()),
    }
}

/// A setting as attribute of the property part, VML element and value of each. An empty text stands for
/// an element without content, which means true.
type Field = (&'static str, &'static str, Option<String>, Option<String>);

fn fields(kind: &ControlKind) -> Vec<Field> {
    let same = |key, field, value: i64| {
        let value = Some(value.to_string());
        (key, field, value.clone(), value)
    };
    let given = |on: bool, text: &str| on.then(|| text.to_owned());
    let checked = |state| {
        let (word, code) = match state {
            CheckState::Off => (None, None),
            CheckState::On => (Some("Checked"), Some("1")),
            CheckState::Mixed => (Some("Mixed"), Some("2")),
        };
        let own = |text: Option<&str>| text.map(str::to_owned);
        ("checked", "Checked", own(word), own(code))
    };
    match kind {
        ControlKind::CheckBox(state) => vec![checked(*state)],
        ControlKind::OptionButton { first, on } => vec![
            checked(if *on { CheckState::On } else { CheckState::Off }),
            (
                "firstButton",
                "FirstButton",
                given(*first, "1"),
                given(*first, ""),
            ),
        ],
        ControlKind::List {
            chosen,
            multiple,
            top,
            drop,
            ..
        } => {
            // Excel lists several entries from the last to the first.
            let all: Vec<_> = chosen.iter().rev().map(u32::to_string).collect();
            let one = chosen.first().filter(|_| !multiple).copied().unwrap_or(0);
            let (kind, legacy) = if *multiple {
                ("multi", "Multi")
            } else {
                ("single", "Single")
            };
            let mut fields = vec![
                same("val", "Val", (*top).into()),
                same("sel", "Sel", one.into()),
                (
                    "multiSel",
                    "MultiSel",
                    multiple.then(|| all.join(", ")),
                    None,
                ),
                (
                    "seltype",
                    "SelType",
                    given(*multiple, kind),
                    Some(legacy.to_owned()),
                ),
            ];
            fields.extend(drop.map(|lines| same("dropLines", "DropLines", lines.into())));
            fields
        }
        ControlKind::Bar {
            value,
            min,
            max,
            step,
            page,
            ..
        } => vec![
            same("val", "Val", (*value).into()),
            same("min", "Min", (*min).into()),
            same("max", "Max", (*max).into()),
            same("inc", "Inc", (*step).into()),
            same("page", "Page", (*page).into()),
        ],
        _ => Vec::new(),
    }
}

/// Whether the two are one control with other settings, all of which the parts can take.
fn comparable(old: &SheetDrawing, new: &SheetDrawing) -> bool {
    let (Some(a), Some(b)) = (control(old), control(new)) else {
        return false;
    };
    let kinds = match (&a.kind, &b.kind) {
        (ControlKind::List { drop: a, .. }, ControlKind::List { drop: b, .. }) => {
            a.is_some() == b.is_some()
        }
        (ControlKind::Bar { kind: a, .. }, ControlKind::Bar { kind: b, .. }) => a == b,
        (ControlKind::Unknown { .. }, _) | (_, ControlKind::Unknown { .. }) => a.kind == b.kind,
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    };
    let graphic = SheetGraphic::Control(Box::new(Control {
        kind: b.kind.clone(),
        link: b.link,
        broken_link: b.broken_link,
        caption: b.caption.clone(),
        ..a.clone()
    }));
    kinds
        && SheetDrawing {
            anchor: new.anchor,
            alt_text: new.alt_text.clone(),
            follow: new.follow,
            printed: new.printed,
            graphic,
            ..old.clone()
        } == *new
}

/// Brings moved and changed controls into the four parts. Returns the new worksheet text.
pub(super) fn write(
    book: &Opc<'_>,
    path: &str,
    text: String,
    [old, new]: [&[SheetDrawing]; 2],
    own: ObjectId,
    sheets: [&Sheets<'_>; 2],
    out: &mut Parts,
) -> Result<String> {
    let only = |all: &[SheetDrawing]| -> Vec<SheetDrawing> {
        all.iter()
            .filter(|d| control(d).is_some())
            .cloned()
            .collect()
    };
    let (old, new) = (only(old), only(new));
    let targets = Targets { own, sheets };
    let mut changed = Vec::new();
    let number = |d: &SheetDrawing| control(d).map(|control| control.shape);
    let known: BTreeSet<_> = old.iter().filter_map(number).collect();
    let kept: BTreeSet<_> = new.iter().filter_map(number).collect();
    let (stay, removed): (Vec<_>, Vec<_>) = old
        .iter()
        .partition(|d| number(d).is_some_and(|shape| kept.contains(&shape)));
    let (same, added): (Vec<_>, Vec<_>) = new
        .iter()
        .partition(|d| number(d).is_some_and(|shape| known.contains(&shape)));
    // New controls stand above the others, and the others keep their order.
    if !new.iter().eq(same.iter().chain(&added).copied()) || stay.len() != same.len() {
        return Err(Error::Unrepresentable);
    }
    for (before, after) in stay.into_iter().zip(same) {
        if !comparable(before, after) {
            return Err(Error::Unrepresentable);
        }
        let (a, b) = (
            control(before).ok_or(Error::Unrepresentable)?,
            control(after).ok_or(Error::Unrepresentable)?,
        );
        let link = targets.change(a.link.map(single), b.link.map(single))?;
        let unlinked = link.is_some() && b.link.is_none() && !b.broken_link;
        let items = targets.change(a.items(), b.items())?;
        if before != after || link.is_some() || items.is_some() {
            changed.push((before, after, [a, b], link, items, unlinked));
        }
    }
    if changed.is_empty() && removed.is_empty() && added.is_empty() {
        return Ok(text);
    }
    let ns = book.class.sheet();
    let x = namespace(book.class);
    let doc = xml::parse(&text)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let found = nodes(sheet, ns)?;
    let shapes = legacy(book, path, sheet)?;
    let drawing = child(sheet, "drawing")?
        .and_then(|n| n.attribute((book.class.rel(), "id")))
        .map(|id| book.related(path, id, "drawing"))
        .transpose()?;
    let mut edits = Edits::default();
    for (before, after, [a, b], link, items, unlinked) in &changed {
        let (_, node) = found
            .iter()
            .find(|(shape, _)| *shape == a.shape)
            .ok_or(Error::Unrepresentable)?;
        let (from, to) = (corners(&before.anchor)?, corners(&after.anchor)?);
        let settings = settings(*node, ns).ok_or(Error::Unrepresentable)?;
        if from != to {
            let anchor = inner(settings, ns, "anchor").ok_or(Error::Unrepresentable)?;
            move_corners(anchor, ns, x, &from, &to, &mut edits)?;
        }
        if before.alt_text != after.alt_text {
            set_attribute(settings, "altText", &after.alt_text, &mut edits)?;
        }
        if before.printed != after.printed {
            let value = if after.printed { "1" } else { "0" };
            set_attribute(settings, "print", value, &mut edits)?;
        }
        if before.follow != after.follow {
            let anchor = inner(settings, ns, "anchor").ok_or(Error::Unrepresentable)?;
            let moves = after.follow != DrawingFollow::Fixed;
            let resizes = after.follow == DrawingFollow::Resize;
            for (key, on) in [("moveWithCells", moves), ("sizeWithCells", resizes)] {
                set_attribute(anchor, key, if on { "1" } else { "0" }, &mut edits)?;
            }
        }
        if let Some(part) = properties(book, path, *node) {
            let source = out.text(&part)?.to_owned();
            let doc = xml::parse(&source)?;
            let props = doc.root_element();
            let mut edits = Edits::default();
            for (key, value) in [("fmlaLink", link), ("fmlaRange", items)] {
                let Some(value) = value else { continue };
                match xml::unqualified(props, key) {
                    Some(attr) if *unlinked && key == "fmlaLink" => {
                        edits.replace(attr.range(), String::new());
                    }
                    _ => set_attribute(props, key, value, &mut edits)?,
                }
            }
            for ((key, _, value, _), (_, _, previous, _)) in
                fields(&b.kind).into_iter().zip(fields(&a.kind))
            {
                if value == previous {
                    continue;
                }
                match (value, xml::unqualified(props, key)) {
                    (Some(value), _) => set_attribute(props, key, &value, &mut edits)?,
                    (None, Some(attr)) => edits.replace(attr.range(), String::new()),
                    (None, None) => {}
                }
            }
            out.set(&part, edits.apply(&source)?)?;
        } else {
            for (key, value) in [("linkedCell", link), ("listFillRange", items)] {
                let Some(value) = value else { continue };
                match xml::unqualified(settings, key) {
                    Some(attr) if *unlinked && key == "linkedCell" => {
                        edits.replace(attr.range(), String::new());
                    }
                    _ => set_attribute(settings, key, value, &mut edits)?,
                }
            }
        }
        if let Some(part) = &drawing
            && before != after
        {
            twin(book, part, [before, after], [a, b], out)?;
        }
        if let Some(part) = &shapes {
            let source = out.text(part)?.to_owned();
            let doc = xml::parse(&source)?;
            let Some(data) = vml(&doc, a.shape).and_then(|n| inner(n, X, "ClientData")) else {
                if a.caption != b.caption {
                    return Err(Error::Unrepresentable);
                }
                continue;
            };
            let mut edits = Edits::default();
            if from != to
                && let Some(anchor) = inner(data, X, "Anchor")
            {
                let value = vml_anchor(anchor.text().unwrap_or(""), &from, &to)?;
                edits.set_inner(anchor, value)?;
            }
            if before.alt_text != after.alt_text {
                let shape = data.parent_element().ok_or(Error::Unrepresentable)?;
                set_attribute(shape, "alt", &after.alt_text, &mut edits)?;
            }
            if before.printed != after.printed {
                let value = (!after.printed).then_some("False");
                set_field(data, "PrintObject", value, &mut edits)?;
            }
            if before.follow != after.follow {
                // These two elements switch the behavior off that their names describe.
                let moves = after.follow != DrawingFollow::Fixed;
                let resizes = after.follow == DrawingFollow::Resize;
                for (key, on) in [("MoveWithCells", moves), ("SizeWithCells", resizes)] {
                    set_field(data, key, (!on).then_some(""), &mut edits)?;
                }
            }
            for (key, value) in [("FmlaLink", link), ("FmlaRange", items)] {
                if value.is_some() {
                    let value = value
                        .as_deref()
                        .filter(|_| !(*unlinked && key == "FmlaLink"));
                    set_field(data, key, value, &mut edits)?;
                }
            }
            for ((_, field, _, value), (_, _, _, previous)) in
                fields(&b.kind).into_iter().zip(fields(&a.kind))
            {
                if value != previous {
                    set_field(data, field, value.as_deref(), &mut edits)?;
                }
            }
            if a.caption != b.caption {
                let mut runs = data
                    .parent()
                    .into_iter()
                    .flat_map(|shape| shape.descendants())
                    .filter(|n| n.has_tag_name("font"));
                let (Some(run), None) = (runs.next(), runs.next()) else {
                    return Err(Error::Unrepresentable);
                };
                edits.set_inner(run, escape(&b.caption)?)?;
            }
            out.set(part, edits.apply(&source)?)?;
        } else if a.caption != b.caption {
            return Err(Error::Unrepresentable);
        }
    }
    let removed: Vec<_> = removed.into_iter().filter_map(control).collect();
    if !removed.is_empty() {
        let legacy = shapes.as_deref();
        build::remove(
            book,
            path,
            sheet,
            &removed,
            [legacy, drawing.as_deref()],
            &mut edits,
            out,
        )?;
    }
    let text = edits.apply(&text)?;
    if added.is_empty() {
        return Ok(text);
    }
    build::insert(book, path, text, &added, &targets, out)
}

/// The anchor that holds the hidden copy of a control in the drawing part.
fn copy<'a, 'i>(doc: &'a Document<'i>, x: &str, shape: u32) -> Option<Node<'a, 'i>> {
    let id = shape.to_string();
    let mut all = doc.descendants();
    all.find(|n| n.has_tag_name((x, "cNvPr")) && n.attribute("id") == Some(&id))?
        .ancestors()
        .find(|n| n.has_tag_name((x, "twoCellAnchor")))
}

/// The hidden copy of a control in the drawing part follows it. Files without one have no copy.
fn twin(
    book: &Opc<'_>,
    part: &str,
    [before, after]: [&SheetDrawing; 2],
    [old, new]: [&Control; 2],
    out: &mut Parts,
) -> Result<()> {
    let x = namespace(book.class);
    let source = out.text(part)?.to_owned();
    let doc = xml::parse(&source)?;
    let Some(anchor) = copy(&doc, x, old.shape) else {
        return Ok(());
    };
    let mut edits = Edits::default();
    let (from, to) = (corners(&before.anchor)?, corners(&after.anchor)?);
    move_corners(anchor, x, x, &from, &to, &mut edits)?;
    if before.follow != after.follow {
        set_attribute(anchor, "editAs", edit_as(after.follow), &mut edits)?;
    }
    if before.alt_text != after.alt_text
        && let Some(named) = anchor.descendants().find(|n| n.has_tag_name((x, "cNvPr")))
    {
        set_attribute(named, "descr", &after.alt_text, &mut edits)?;
    }
    if old.caption != new.caption {
        let name = (book.class.drawing(), "t");
        let mut runs = anchor.descendants().filter(|n| n.has_tag_name(name));
        let (Some(run), None) = (runs.next(), runs.next()) else {
            return Err(Error::Unrepresentable);
        };
        edits.set_inner(run, escape(&new.caption)?)?;
    }
    let updated = edits.apply(&source)?;
    out.set(part, updated)
}
