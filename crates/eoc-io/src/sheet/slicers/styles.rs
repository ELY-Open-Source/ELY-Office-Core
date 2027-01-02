//! Slicer and timeline styles of the workbook itself. The header and the whole object are elements of a
//! table style, the other parts have a list and differential formats of their own in an extension.
use eoc_model::{SlicerFace, SlicerLook, TimelineLook};

use super::*;
use crate::sheet::styles::Colors;

/// What Excel calls the items, in the order of `SlicerLook::items`.
const ITEMS: [&str; 4] = [
    "selectedItemWithData",
    "selectedItemWithNoData",
    "unselectedItemWithData",
    "unselectedItemWithNoData",
];
/// The same under the pointer.
const HOVERED: [&str; 4] = [
    "hoveredSelectedItemWithData",
    "hoveredSelectedItemWithNoData",
    "hoveredUnselectedItemWithData",
    "hoveredUnselectedItemWithNoData",
];

/// The width of a line in EMUs, as Excel draws it beside the one of a built-in style.
fn width(style: &str) -> Option<u32> {
    Some(match style {
        "none" => return None,
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => 19_050,
        "thick" | "double" => 28_575,
        _ => 12_700,
    })
}

fn face(format: Node<'_, '_>, colors: &Colors, edge: &str) -> Result<SlicerFace> {
    let ns = format.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let get = |node: Node<'_, '_>, name: &str| {
        let mut all = node.children();
        all.find(|n| n.has_tag_name((ns, name))).map(|n| n.id())
    };
    let doc = format.document();
    let inner = |node, name: &str| get(node, name).and_then(|id| doc.get_node(id));
    let mut face = SlicerFace::default();
    if let Some(font) = inner(format, "font") {
        let on = |name| -> Result<Option<bool>> {
            let node = inner(font, name);
            let value = node.map(|node| flag(node, "val")).transpose()?;
            Ok(value.map(|value| value != Some(false)))
        };
        (face.bold, face.italic) = (on("b")?, on("i")?);
        if let Some(color) = inner(font, "color") {
            face.text = Some(colors.resolve(Some(color), [0; 3])?);
        }
    }
    if let Some(fill) = inner(format, "fill") {
        if let Some(pattern) = inner(fill, "patternFill") {
            // A solid pattern of a differential format takes the background, or the only color it has.
            let color = inner(pattern, "bgColor").or_else(|| inner(pattern, "fgColor"));
            if pattern.attribute("patternType") != Some("none") && color.is_some() {
                face.fill = Some([colors.resolve(color, [255; 3])?; 2]);
            }
        } else if let Some(gradient) = inner(fill, "gradientFill") {
            let stops = gradient.children().filter(|n| n.has_tag_name((ns, "stop")));
            let stops = stops.map(|stop| colors.resolve(inner(stop, "color"), [255; 3]));
            let stops = stops.collect::<Result<Vec<_>>>()?;
            if let (Some(first), Some(last)) = (stops.first(), stops.last()) {
                face.fill = Some([*first, *last]);
            }
        }
    }
    if let Some(border) = inner(format, "border")
        && let Some(line) = inner(border, edge)
        && let Some(width) = width(line.attribute("style").unwrap_or("none"))
    {
        face.line = Some((colors.resolve(inner(line, "color"), [0; 3])?, width));
    }
    Ok(face)
}

/// The styles of slicers and of timelines, by name.
#[derive(Default)]
pub(in crate::sheet) struct Looks {
    pub slicers: BTreeMap<String, SlicerLook>,
    pub timelines: BTreeMap<String, TimelineLook>,
}

pub(in crate::sheet) fn looks(styles: Option<Node<'_, '_>>, colors: &Colors) -> Result<Looks> {
    let mut all = Looks::default();
    let Some(root) = styles else {
        return Ok(all);
    };
    let ns = root.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let found = |ns: &str, name: &str| root.descendants().find(|n| n.has_tag_name((ns, name)));
    let lists = [
        (SLICER, found(SLICER, "slicerStyles")),
        (TABLE, found(TABLE, "timelineStyles")),
    ];
    if lists.iter().all(|(_, list)| list.is_none()) {
        return Ok(all);
    }
    let formats = |list: Option<Node<'_, '_>>| -> Vec<_> {
        let nodes = list.into_iter().flat_map(|list| list.children());
        nodes
            .filter(|n| n.has_tag_name((ns, "dxf")))
            .map(|n| n.id())
            .collect()
    };
    let plain = formats(child(root, "dxfs")?);
    let format = |formats: &[roxmltree::NodeId], node: Node<'_, '_>, edge| -> Result<SlicerFace> {
        let index = number(node.attribute("dxfId").ok_or(Error::InvalidXml)?)?;
        let id = formats.get(index as usize).ok_or(Error::InvalidXml)?;
        face(
            root.document().get_node(*id).ok_or(Error::InvalidXml)?,
            colors,
            edge,
        )
    };
    // Both keep the whole object and its header in a table style of the same name.
    let common = |name: &str| -> Result<[SlicerFace; 2]> {
        let mut faces = [SlicerFace::default(); 2];
        for table in root
            .descendants()
            .filter(|n| n.has_tag_name((ns, "tableStyle")))
        {
            if decode_name(table.attribute("name").unwrap_or_default())? != name {
                continue;
            }
            for node in table
                .children()
                .filter(|n| n.has_tag_name((ns, "tableStyleElement")))
            {
                match node.attribute("type") {
                    Some("wholeTable") => faces[0] = format(&plain, node, "left")?,
                    Some("headerRow") => faces[1] = format(&plain, node, "bottom")?,
                    _ => {}
                }
            }
        }
        Ok(faces)
    };
    for (own, list) in lists {
        let Some(list) = list else {
            continue;
        };
        let timed = own == TABLE;
        let (style, element) = if timed {
            ("timelineStyle", "timelineStyleElement")
        } else {
            ("slicerStyle", "slicerStyleElement")
        };
        let later = formats(found(own, "dxfs"));
        for style in list.children().filter(|n| n.has_tag_name((own, style))) {
            let name = decode_name(style.attribute("name").ok_or(Error::InvalidXml)?)?;
            let [whole, header] = common(&name)?;
            let mut slicer = SlicerLook {
                whole,
                header,
                ..SlicerLook::default()
            };
            let mut timeline = TimelineLook {
                whole,
                header,
                ..TimelineLook::default()
            };
            for node in style
                .descendants()
                .filter(|n| n.has_tag_name((own, element)))
            {
                let kind = node.attribute("type").unwrap_or_default();
                let place = if timed {
                    match kind {
                        "selectionLabel" => &mut timeline.selection,
                        "timeLevel" => &mut timeline.level,
                        "periodLabel1" => &mut timeline.headings,
                        "periodLabel2" => &mut timeline.periods,
                        "selectedTimeBlock" => &mut timeline.chosen,
                        "unselectedTimeBlock" => &mut timeline.other,
                        "selectedTimeBlockSpace" => &mut timeline.between,
                        _ => continue,
                    }
                } else {
                    let place = |names: [&str; 4]| names.iter().position(|name| *name == kind);
                    match (place(ITEMS), place(HOVERED)) {
                        (Some(index), _) => &mut slicer.items[index],
                        (_, Some(index)) => &mut slicer.hovered[index],
                        _ => continue,
                    }
                };
                *place = format(&later, node, "left")?;
            }
            if timed {
                all.timelines.insert(name, timeline);
            } else {
                all.slicers.insert(name, slicer);
            }
        }
    }
    Ok(all)
}
