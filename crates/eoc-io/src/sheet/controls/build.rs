//! New and removed controls. A new one gets the markup that Excel 16.0.20625 writes for its kind. Its
//! hidden copy in the drawing part is left out, which files of Excel 2007 do not have either.
use super::*;
use crate::opc::attach_part;
use crate::sheet::notes::{discard, link};
use crate::xml::blocks::in_frame;

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const O: &str = "urn:schemas-microsoft-com:office:office";
const PROPERTIES: &str = "application/vnd.ms-excel.controlproperties+xml";
const VML: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const SHAPES: u32 = 1_024;
/// All controls share this empty shape type.
const TYPE: &str = "_x0000_t201";

/// The name of a kind in the property part and in the VML part.
fn kind_names(kind: &ControlKind) -> Result<[&'static str; 2]> {
    Ok(match kind {
        ControlKind::Button => ["Button"; 2],
        ControlKind::Label => ["Label"; 2],
        ControlKind::GroupBox => ["GBox"; 2],
        ControlKind::CheckBox(_) => ["CheckBox", "Checkbox"],
        ControlKind::OptionButton { .. } => ["Radio"; 2],
        ControlKind::List { drop: None, .. } => ["List"; 2],
        ControlKind::List { .. } => ["Drop"; 2],
        ControlKind::Bar {
            kind: BarKind::Spinner,
            ..
        } => ["Spin"; 2],
        ControlKind::Bar { .. } => ["Scroll"; 2],
        ControlKind::Embedded { .. } | ControlKind::Unknown { .. } => {
            return Err(Error::Unrepresentable);
        }
    })
}

/// Filled by the theme of the system, and never by Excel itself.
fn transparent(kind: &ControlKind) -> bool {
    !matches!(
        kind,
        ControlKind::GroupBox | ControlKind::Bar { .. } | ControlKind::List { drop: None, .. }
    )
}

fn outlined(kind: &ControlKind) -> bool {
    !matches!(
        kind,
        ControlKind::CheckBox(_) | ControlKind::OptionButton { .. }
    )
}

/// The settings that no edit changes later.
fn fixed(kind: &ControlKind) -> Vec<Field> {
    let given = |key, field, text: &str, legacy: &str| {
        (key, field, Some(text.to_owned()), Some(legacy.to_owned()))
    };
    let flat = given("noThreeD", "NoThreeD", "1", "");
    match kind {
        ControlKind::CheckBox(_) | ControlKind::OptionButton { .. } => {
            vec![flat, given("lockText", "TextVAlign", "1", "Center")]
        }
        ControlKind::GroupBox => vec![flat],
        ControlKind::Button => vec![
            given("lockText", "TextHAlign", "1", "Center"),
            ("", "TextVAlign", None, Some("Center".to_owned())),
        ],
        ControlKind::Label => vec![("lockText", "", Some("1".to_owned()), None)],
        ControlKind::List { drop, .. } => {
            let mut all = vec![
                given("dx", "Dx", "31", "31"),
                given("noThreeD", "NoThreeD2", "1", ""),
            ];
            if drop.is_some() {
                all.push(given("dropStyle", "DropStyle", "combo", "Combo"));
            }
            all
        }
        ControlKind::Bar { kind, .. } => {
            let mut all = vec![given("dx", "Dx", "31", "31")];
            if *kind == BarKind::Horizontal {
                all.push(given("horiz", "Horiz", "1", ""));
            }
            all
        }
        ControlKind::Embedded { .. } | ControlKind::Unknown { .. } => Vec::new(),
    }
}

struct Texts {
    link: Option<String>,
    items: Option<String>,
}

fn property_part(control: &Control, texts: &Texts) -> Result<String> {
    let [name, _] = kind_names(&control.kind)?;
    let mut xml = format!(r#"<formControlPr xmlns="{X14}" objectType="{name}""#);
    let references = [("fmlaLink", &texts.link), ("fmlaRange", &texts.items)];
    for (key, value) in references {
        if let Some(value) = value {
            xml.push_str(&format!(r#" {key}="{}""#, escape(value)?));
        }
    }
    for (key, _, value, _) in fields(&control.kind)
        .into_iter()
        .chain(fixed(&control.kind))
    {
        if let Some(value) = value.filter(|_| !key.is_empty()) {
            xml.push_str(&format!(r#" {key}="{value}""#));
        }
    }
    xml.push_str("/>");
    Ok(xml)
}

fn worksheet_entry(
    class: crate::Conformance,
    drawing: &SheetDrawing,
    control: &Control,
    id: &str,
) -> Result<String> {
    let (ns, rel, x) = (class.sheet(), class.rel(), namespace(class));
    let mut settings = String::from(r#"defaultSize="0""#);
    for (key, off) in [
        ("print", !drawing.printed),
        ("autoFill", transparent(&control.kind)),
        ("autoLine", !outlined(&control.kind)),
        ("autoPict", true),
    ] {
        if off {
            settings.push_str(&format!(r#" {key}="0""#));
        }
    }
    if !drawing.alt_text.is_empty() {
        settings.push_str(&format!(r#" altText="{}""#, escape(&drawing.alt_text)?));
    }
    let follow = match drawing.follow {
        DrawingFollow::Resize => r#" moveWithCells="1" sizeWithCells="1""#,
        DrawingFollow::Move => r#" moveWithCells="1""#,
        DrawingFollow::Fixed => "",
    };
    let mut corner = String::new();
    for (side, at) in ["from", "to"].into_iter().zip(corners(&drawing.anchor)?) {
        corner.push_str(&format!(
            "<{side}><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></{side}>",
            at.column, at.offset[0], at.row, at.offset[1]
        ));
    }
    Ok(format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:x14="{X14}" Requires="x14"><control xmlns="{ns}" xmlns:r="{rel}" xmlns:xdr="{x}" shapeId="{}" r:id="{}" name="{}"><controlPr {settings}><anchor{follow}>{corner}</anchor></controlPr></control></mc:Choice></mc:AlternateContent>"#,
        control.shape,
        escape(id)?,
        escape(&drawing.name)?,
    ))
}

fn shape_type() -> String {
    format!(
        r#"<v:shapetype xmlns:v="{V}" xmlns:o="{O}" id="{TYPE}" coordsize="21600,21600" o:spt="201" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path shadowok="f" o:extrusionok="f" strokeok="f" fillok="f" o:connecttype="rect"/><o:lock v:ext="edit" shapetype="t"/></v:shapetype>"#
    )
}

fn legacy_shape(drawing: &SheetDrawing, control: &Control, texts: &Texts) -> Result<String> {
    let [_, name] = kind_names(&control.kind)?;
    let (fill, line) = (transparent(&control.kind), outlined(&control.kind));
    let button = control.kind == ControlKind::Button;
    let mut xml = format!(
        r##"<v:shape xmlns:v="{V}" xmlns:o="{O}" xmlns:x="{X}" id="{}" type="#{TYPE}" style="position:absolute;z-index:{}"{}{}{}{} o:insetmode="auto">"##,
        shape_id(control.shape),
        control.shape % SHAPES,
        if button {
            r#" o:button="t" fillcolor="buttonFace [67]""#
        } else {
            ""
        },
        if fill && !button {
            r#" filled="f""#
        } else {
            ""
        },
        if line { "" } else { r#" stroked="f""# },
        match drawing.alt_text.as_str() {
            "" => String::new(),
            text => format!(r#" alt="{}""#, escape(text)?),
        },
    );
    xml.push_str(r#"<o:lock v:ext="edit" rotation="t"/>"#);
    let written = matches!(
        control.kind,
        ControlKind::Button
            | ControlKind::Label
            | ControlKind::GroupBox
            | ControlKind::CheckBox(_)
            | ControlKind::OptionButton { .. }
    );
    if written {
        let family = control.font.font_family.as_deref().unwrap_or("Segoe UI");
        let size = control
            .font
            .font_size_hundredths_pt
            .map_or(160, |v| v.get() / 5);
        let color = match control.font.color_rgb {
            Some([r, g, b]) => format!("#{r:02x}{g:02x}{b:02x}"),
            None => "auto".to_owned(),
        };
        xml.push_str(&format!(
            r#"<v:textbox style="mso-direction-alt:auto" o:singleclick="f"><div style="text-align:{}"><font face="{}" size="{size}" color="{color}">{}</font></div></v:textbox>"#,
            if button { "center" } else { "left" },
            escape(family)?,
            escape(&control.caption)?,
        ));
    }
    xml.push_str(&format!(r#"<x:ClientData ObjectType="{name}">"#));
    // These two elements switch the behavior off that their names describe.
    let follow: &[&str] = match drawing.follow {
        DrawingFollow::Resize => &[],
        DrawingFollow::Move => &["SizeWithCells"],
        DrawingFollow::Fixed => &["MoveWithCells", "SizeWithCells"],
    };
    for name in follow {
        xml.push_str(&format!("<x:{name}/>"));
    }
    let place: Vec<_> = corners(&drawing.anchor)?
        .iter()
        .flat_map(|at| {
            [
                u64::from(at.column),
                at.offset[0] / PIXEL,
                at.row.into(),
                at.offset[1] / PIXEL,
            ]
        })
        .map(|v| v.to_string())
        .collect();
    xml.push_str(&format!("<x:Anchor>{}</x:Anchor>", place.join(", ")));
    let mut add = |name: &str, value: &str| -> Result<()> {
        if value.is_empty() {
            xml.push_str(&format!("<x:{name}/>"));
        } else {
            xml.push_str(&format!("<x:{name}>{}</x:{name}>", escape(value)?));
        }
        Ok(())
    };
    for (name, off) in [
        ("PrintObject", !drawing.printed),
        ("AutoFill", fill),
        ("AutoLine", !line),
    ] {
        if off {
            add(name, "False")?;
        }
    }
    for (name, value) in [("FmlaLink", &texts.link), ("FmlaRange", &texts.items)] {
        if let Some(value) = value {
            add(name, value)?;
        }
    }
    for (_, name, _, value) in fields(&control.kind)
        .into_iter()
        .chain(fixed(&control.kind))
    {
        if let Some(value) = value.filter(|_| !name.is_empty()) {
            add(name, &value)?;
        }
    }
    xml.push_str("</x:ClientData></v:shape>");
    Ok(xml)
}

/// Adds shapes to the VML part of a worksheet, which its comments share.
fn extend_shapes(source: &str, shapes: String, blocks: &BTreeSet<u32>) -> Result<String> {
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let mut edits = Edits::default();
    let map = doc.descendants().find(|n| n.has_tag_name((O, "idmap")));
    let Some(map) = map else {
        return Err(Error::Unrepresentable);
    };
    let data = map.attribute("data").unwrap_or("");
    let mut known: Vec<String> = data.split(',').map(|v| v.trim().to_owned()).collect();
    known.retain(|v| !v.is_empty());
    for block in blocks {
        let block = block.to_string();
        if !known.contains(&block) {
            known.push(block);
        }
    }
    set_attribute(map, "data", &known.join(","), &mut edits)?;
    let typed = doc
        .descendants()
        .any(|n| n.has_tag_name((V, "shapetype")) && n.attribute("id") == Some(TYPE));
    let kind = if typed { String::new() } else { shape_type() };
    edits.append(root, kind + &shapes)?;
    edits.apply(source)
}

pub(super) fn insert(
    book: &Opc<'_>,
    path: &str,
    mut text: String,
    added: &[&SheetDrawing],
    targets: &Targets<'_>,
    out: &mut Parts,
) -> Result<String> {
    let class = book.class;
    let (mut entries, mut shapes, mut blocks) = (String::new(), String::new(), BTreeSet::new());
    for &drawing in added {
        let control = control(drawing).ok_or(Error::Unrepresentable)?;
        if control.macro_name.is_some() || !drawing.visible {
            return Err(Error::Unrepresentable);
        }
        let reference = |range: Option<CellRange>| {
            range
                .map(|range| written(range, targets.own, targets.sheets[1]))
                .transpose()
        };
        let texts = Texts {
            link: reference(control.link.map(single))?,
            items: reference(control.items())?,
        };
        let part = property_part(control, &texts)?.into_bytes();
        let id = attach_part(book, out, path, "ctrlProp", "xml", PROPERTIES, part)?;
        entries.push_str(&worksheet_entry(class, drawing, control, &id)?);
        shapes.push_str(&legacy_shape(drawing, control, &texts)?);
        blocks.insert(control.shape / SHAPES);
    }
    let shared = {
        let doc = xml::parse(&text)?;
        legacy(book, path, root(&doc, class.sheet(), "worksheet")?)?
    };
    if let Some(part) = shared {
        let updated = extend_shapes(out.text(&part)?, shapes, &blocks)?;
        out.set(&part, updated)?;
    } else {
        let empty = format!(
            r#"<xml xmlns:v="{V}" xmlns:o="{O}" xmlns:x="{X}"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data=""/></o:shapelayout></xml>"#
        );
        let part = extend_shapes(&empty, shapes, &blocks)?.into_bytes();
        let id = attach_part(book, out, path, "vmlDrawing", "vml", VML, part)?;
        text = in_frame(text, |text| link(&text, class, &id))?;
    }
    let doc = xml::parse(&text)?;
    let sheet = root(&doc, class.sheet(), "worksheet")?;
    let ns = class.sheet();
    let mut edits = Edits::default();
    if let Some(list) = sheet
        .descendants()
        .find(|n| n.has_tag_name((ns, "controls")))
    {
        edits.append(list, entries)?;
    } else {
        let list = format!(
            r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:x14="{X14}" Requires="x14"><controls xmlns="{ns}">{entries}</controls></mc:Choice></mc:AlternateContent>"#
        );
        let later = ["webPublishItems", "tableParts", "extLst"];
        let next = sheet
            .children()
            .find(|n| later.iter().any(|name| n.has_tag_name((ns, *name))));
        match next {
            Some(node) => {
                let at = node.range().start;
                edits.replace(at..at, list);
            }
            None => edits.append(sheet, list)?,
        }
    }
    edits.apply(&text)
}

/// The alternative that holds nothing but this node, or the node itself.
fn wrapper<'a, 'i>(node: Node<'a, 'i>) -> Node<'a, 'i> {
    let branch = node
        .parent()
        .filter(|n| n.has_tag_name((MC, "Choice")) || n.has_tag_name((MC, "Fallback")));
    let sole = branch.filter(|n| n.children().filter(Node::is_element).count() == 1);
    sole.and_then(|n| n.parent()).unwrap_or(node)
}

pub(super) fn remove(
    book: &Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    removed: &[&Control],
    [legacy, drawing]: [Option<&str>; 2],
    edits: &mut Edits,
    out: &mut Parts,
) -> Result<()> {
    let ns = book.class.sheet();
    let gone = |node: &Node<'_, '_>| {
        let shape = node.attribute("shapeId").and_then(|v| v.parse().ok());
        shape.is_some_and(|shape: u32| removed.iter().any(|control| control.shape == shape))
    };
    let all = || {
        sheet
            .descendants()
            .filter(|n| n.has_tag_name((ns, "control")))
    };
    let parts: BTreeSet<_> = all()
        .filter(&gone)
        .filter_map(|node| {
            let id = node.attribute((book.class.rel(), "id"))?;
            Some((id.to_owned(), properties(book, path, node)?))
        })
        .collect();
    if parts.len() != removed.len() {
        return Err(Error::Unrepresentable);
    }
    if all().all(|node| gone(&node)) {
        let lists = sheet
            .descendants()
            .filter(|n| n.has_tag_name((ns, "controls")));
        let whole: BTreeSet<_> = lists
            .map(|list| wrapper(list).range())
            .map(|range| (range.start, range.end))
            .collect();
        for (start, end) in whole {
            edits.replace(start..end, String::new());
        }
    } else {
        let whole: BTreeSet<_> = all()
            .filter(&gone)
            .map(|node| wrapper(node).range())
            .map(|range| (range.start, range.end))
            .collect();
        for (start, end) in whole {
            edits.replace(start..end, String::new());
        }
    }
    for (id, part) in parts {
        discard(out, path, &id, &part, PROPERTIES)?;
    }
    if let Some(part) = legacy {
        let source = out.text(part)?.to_owned();
        let doc = xml::parse(&source)?;
        let mut edits = Edits::default();
        for shape in removed
            .iter()
            .filter_map(|control| vml(&doc, control.shape))
        {
            edits.replace(shape.range(), String::new());
        }
        out.set(part, edits.apply(&source)?)?;
    }
    if let Some(part) = drawing {
        let source = out.text(part)?.to_owned();
        let doc = xml::parse(&source)?;
        let x = namespace(book.class);
        let mut edits = Edits::default();
        for anchor in removed
            .iter()
            .filter_map(|control| copy(&doc, x, control.shape))
        {
            edits.replace(wrapper(anchor).range(), String::new());
        }
        let updated = edits.apply(&source)?;
        if updated != source {
            out.set(part, updated)?;
        }
    }
    Ok(())
}
