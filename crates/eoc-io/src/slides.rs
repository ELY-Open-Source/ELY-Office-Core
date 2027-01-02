mod actions;
pub(crate) mod animation;
pub(crate) mod convert;
pub(crate) mod media;
pub(crate) mod review;
pub(crate) mod transition;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Drawing, Impact, Location, Model, Object, ObjectId, Shape};
use roxmltree::{Document, Node};

use crate::opc::{Builder, Opc};
use crate::xml::{self, Edits, escape, parse};
use crate::{Conformance, Error, Parts, Result};

mod art;
pub(crate) mod design;
pub(crate) use design::writes;
mod foreign;
pub(crate) use foreign::{Unmodelled, decorated, ranges, unmodelled};
pub(crate) mod order;
mod pictures;
#[cfg(test)]
mod roundtrip;
mod shapes;
pub(crate) mod structured;
pub(crate) use art::complete as ordered_objects;

const MIN_OFFSET: i64 = -27_273_042_329_600;
const MAX_EMU: u64 = 27_273_042_316_900;
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

pub(crate) fn theme(a: &str) -> String {
    let colors = [
        "142F43", "FFFFFF", "1C435E", "EDF4F7", "00756B", "D56442", "204F84", "765CBA", "D1A629",
        "638E2F", "155CAD", "68478A",
    ];
    theme_with(a, "EOC", &colors, ["Arial"; 2])
}

pub(crate) fn theme_with(a: &str, name: &str, colors: &[&str; 12], faces: [&str; 2]) -> String {
    const SLOTS: [&str; 12] = [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ];
    let colors: String = SLOTS
        .iter()
        .zip(colors)
        .map(|(key, color)| format!(r#"<a:{key}><a:srgbClr val="{color}"/></a:{key}>"#))
        .collect();
    let [major, minor] = faces.map(|face| {
        format!(r#"<a:latin typeface="{face}"/><a:ea typeface=""/><a:cs typeface=""/>"#)
    });
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let lines = [6350, 12700, 19050]
        .map(|width| format!(r#"<a:ln w="{width}">{fill}</a:ln>"#))
        .concat();
    let fills = fill.repeat(3);
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    format!(
        r#"<a:theme xmlns:a="{a}" name="{name}"><a:themeElements>
<a:clrScheme name="{name}">{colors}</a:clrScheme>
<a:fontScheme name="{name}"><a:majorFont>{major}</a:majorFont><a:minorFont>{minor}</a:minorFont></a:fontScheme>
<a:fmtScheme name="{name}"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst>
<a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme>
</a:themeElements></a:theme>"#
    )
}

pub(crate) const COLOR_MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3"
accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
pub(crate) const EMPTY_TREE: &str = r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree>"#;

pub(crate) fn blank(b: &mut Builder) -> Result<()> {
    let main = "ppt/presentation.xml";
    let slide = "ppt/slides/slide1.xml";
    let master = "ppt/slideMasters/slideMaster1.xml";
    let layout = "ppt/slideLayouts/slideLayout1.xml";
    let design = "ppt/theme/theme1.xml";
    let class = b.class;
    let p = class.presentation();
    let r = class.rel();
    let mode = class.as_str();
    let tree = EMPTY_TREE;
    let map = COLOR_MAP;
    b.main(
        main,
        format!(
            r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}" conformance="{mode}">
<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
<p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst>
<p:sldSz cx="9144000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/>
</p:presentation>"#
        ),
    )?;
    b.part(
        slide,
        "application/vnd.openxmlformats-officedocument.presentationml.slide+xml",
        format!(r#"<p:sld xmlns:p="{p}"><p:cSld name="Slide 1">{tree}</p:cSld></p:sld>"#),
    )?;
    b.part(
        master,
        "application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml",
        format!(
            r#"<p:sldMaster xmlns:p="{p}" xmlns:r="{r}"><p:cSld>{tree}</p:cSld>
{map}
<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>
</p:sldMaster>"#
        ),
    )?;
    b.part(
        layout,
        "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml",
        format!(r#"<p:sldLayout xmlns:p="{p}" type="blank"><p:cSld>{tree}</p:cSld></p:sldLayout>"#),
    )?;
    b.part(
        design,
        "application/vnd.openxmlformats-officedocument.theme+xml",
        theme(class.drawing()),
    )?;
    b.rel(main, "rId1", "slideMaster", master)?;
    b.rel(main, "rId2", "slide", slide)?;
    b.rel(main, "rId3", "theme", design)?;
    b.rel(master, "rId1", "slideLayout", layout)?;
    b.rel(master, "rId2", "theme", design)?;
    b.rel(layout, "rId1", "slideMaster", master)?;
    b.rel(slide, "rId1", "slideLayout", layout)
}

fn child<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut children = xml::children(node).filter(|c| c.has_tag_name((ns, name)));
    let first = children.next();
    if children.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

fn required<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    child(node, ns, name)?.ok_or(Error::InvalidXml)
}

pub(crate) fn paths(book: &Opc<'_>) -> Result<Vec<String>> {
    let xml = parse(book.xml(book.main)?)?;
    let p = book.class.presentation();
    let root = xml.root_element();
    let mut paths = Vec::new();
    let Some(list) = child(root, p, "sldIdLst")? else {
        return Ok(paths);
    };
    let mut ids = BTreeSet::new();
    for slide in xml::children(list).filter(|n| n.has_tag_name((p, "sldId"))) {
        let id = slide
            .attribute("id")
            .ok_or(Error::InvalidXml)?
            .parse::<u32>()
            .map_err(|_| Error::InvalidXml)?;
        if !(256..=2_147_483_647).contains(&id) || !ids.insert(id) {
            return Err(Error::InvalidPackage);
        }
        let rel = slide
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidPackage)?;
        paths.push(book.related(book.main, rel, "slide")?);
    }
    if paths.iter().collect::<BTreeSet<_>>().len() != paths.len() {
        return Err(Error::InvalidPackage);
    }
    Ok(paths)
}

fn tree<'a, 'i>(doc: &'a Document<'i>, p: &str, root: &str) -> Result<Node<'a, 'i>> {
    let node = doc.root_element();
    if !node.has_tag_name((p, root)) {
        return Err(Error::InvalidPackage);
    }
    required(required(node, p, "cSld")?, p, "spTree")
}

use crate::{Bounds, textbox};

fn valid_bounds((x, y, cx, cy): Bounds) -> bool {
    let offset = MIN_OFFSET..=MAX_EMU as i64;
    offset.contains(&x) && offset.contains(&y) && cx <= MAX_EMU && cy <= MAX_EMU
}

fn bounds(shape: Node<'_, '_>, class: Conformance) -> Result<Option<Bounds>> {
    let a = class.drawing();
    let properties = required(shape, class.presentation(), "spPr")?;
    let Some(transform) = child(properties, a, "xfrm")? else {
        return Ok(None);
    };
    let (Some(off), Some(ext)) = (child(transform, a, "off")?, child(transform, a, "ext")?) else {
        return Err(Error::Unsupported);
    };
    let offset = |name: &str| {
        off.attribute(name)
            .ok_or(Error::InvalidXml)?
            .trim()
            .parse::<i64>()
            .map_err(|_| Error::Unsupported)
    };
    let extent = |name: &str| {
        ext.attribute(name)
            .ok_or(Error::InvalidXml)?
            .trim()
            .parse::<u64>()
            .map_err(|_| Error::InvalidXml)
    };
    let values = (offset("x")?, offset("y")?, extent("cx")?, extent("cy")?);
    if !valid_bounds(values) {
        return Err(Error::InvalidXml);
    }
    Ok(Some(values))
}

fn placeholder(shape: Node<'_, '_>, p: &str) -> Result<Option<u32>> {
    let properties = required(required(shape, p, "nvSpPr")?, p, "nvPr")?;
    child(properties, p, "ph")?
        .map(|ph| {
            ph.attribute("idx")
                .unwrap_or("0")
                .trim()
                .parse()
                .map_err(|_| Error::InvalidXml)
        })
        .transpose()
}

fn typeface<'a>(properties: Node<'a, '_>, a: &str) -> Option<&'a str> {
    let mut faces = xml::children(properties)
        .filter(|n| {
            n.tag_name().namespace() == Some(a)
                && matches!(n.tag_name().name(), "latin" | "ea" | "cs" | "sym")
        })
        .filter_map(|n| n.attribute("typeface"))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let face = faces.next()?;
    (!face.starts_with("+mj-") && !face.starts_with("+mn-") && faces.all(|s| s == face))
        .then_some(face)
}

fn text_with_fonts<'a>(
    body: Node<'a, '_>,
    a: &str,
    fonts: &mut Vec<(Range<usize>, &'a str)>,
) -> Result<String> {
    let mut value = String::new();
    let mut paragraphs = xml::children(body)
        .filter(|n| n.has_tag_name((a, "p")))
        .peekable();
    if paragraphs.peek().is_none() {
        return Err(Error::InvalidXml);
    }
    for (i, paragraph) in paragraphs.enumerate() {
        if i != 0 {
            value.push('\n');
        }
        let defaults = child(paragraph, a, "pPr")?
            .map(|p| child(p, a, "defRPr"))
            .transpose()?
            .flatten();
        for item in xml::children(paragraph).filter(Node::is_element) {
            let content = if item.has_tag_name((a, "r")) {
                required(item, a, "t")?
            } else if item.has_tag_name((a, "fld")) {
                let Some(field) = child(item, a, "t")? else {
                    continue;
                };
                field
            } else {
                if item.has_tag_name((a, "br")) {
                    value.push('\n');
                }
                continue;
            };
            let start = value.len();
            for part in xml::children(content).filter(Node::is_text) {
                value.push_str(part.text().ok_or(Error::InvalidXml)?);
            }
            if start < value.len()
                && let Some(props) = child(item, a, "rPr")?.or(defaults)
                && let Some(face) = typeface(props, a)
            {
                fonts.try_reserve(1).map_err(|_| Error::Limit)?;
                fonts.push((start..value.len(), face));
            }
        }
    }
    Ok(value)
}

fn text(body: Node<'_, '_>, a: &str) -> Result<String> {
    text_with_fonts(body, a, &mut Vec::new())
}

pub(crate) fn broken_link(book: &Opc<'_>, path: &str, link: Node<'_, '_>) -> Result<bool> {
    if xml::unqualified(link, "invalidUrl").is_some_and(|s| !s.value().is_empty()) {
        return Ok(true);
    }
    let id = link.attribute((book.class.rel(), "id")).unwrap_or("");
    let action = xml::unqualified(link, "action").map_or("", |a| a.value());
    match action.split('?').next() {
        Some("ppaction://hlinksldjump") => match book.related(path, id, "slide") {
            Ok(_) => Ok(false),
            Err(Error::InvalidPackage) => Ok(true),
            Err(error) => Err(error),
        },
        Some("ppaction://media") => Ok(false),
        _ if !id.is_empty() => Ok(book.broken_link(path, id)),
        Some("" | "ppaction://hlinkfile" | "ppaction://hlinkpres" | "ppaction://program") => {
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn diagnose(
    book: &Opc<'_>,
    path: &Arc<str>,
    shape: Node<'_, '_>,
    object: Option<ObjectId>,
    model: &mut Model,
) -> Result<()> {
    if object.is_none() && design::empty_placeholder(shape, book.class)? {
        let page = *model.slides().last().ok_or(Error::InvalidPackage)?;
        let location = Location::Source {
            part: Arc::clone(path),
            bytes: shape.range(),
            object,
        };
        return Ok(model.report_off_slide(page, location, Impact::NotOnSlide)?);
    }
    let a = book.class.drawing();
    let line = object.is_some() && art::line::read(shape, book.class)?.is_some();
    // The outline of a text box is read with its design, which reports what it does not know.
    let text = object.map(|id| art::is_text(model, id)).transpose()? == Some(true);
    let mut report = |kind, node: Node<'_, '_>| {
        model.report(
            kind,
            Location::Source {
                part: Arc::clone(path),
                bytes: node.range(),
                object,
            },
        )
    };
    if object.is_none() {
        report(DiagnosticKind::UnsupportedObject, shape)?;
    }
    for node in shape
        .descendants()
        .filter(|n| n.is_element() && xml::selected(*n))
    {
        if object.is_some()
            && !line
            && !text
            && node.has_tag_name((a, "custGeom"))
            && !shape.has_tag_name((book.class.presentation(), "grpSp"))
        {
            report(DiagnosticKind::UnsupportedObject, node)?;
        }
        if node.tag_name().namespace() != Some(a) {
            continue;
        }
        match node.tag_name().name() {
            "spLocks" | "grpSpLocks" | "picLocks" | "graphicFrameLocks" | "cxnSpLocks"
                if ["noTextEdit", "noSelect"]
                    .iter()
                    .any(|&name| matches!(node.attribute(name), Some("1" | "true")))
                    || (node.has_tag_name((a, "picLocks"))
                        && matches!(node.attribute("noCrop"), Some("1" | "true"))) =>
            {
                report(DiagnosticKind::ProtectedRegion, node)?;
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn read(
    book: &Opc<'_>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let p = book.class.presentation();
    let paths = paths(book)?;
    let total = paths.len();
    let mut actions = actions::Targets::new(book, &paths)?;
    let mut layouts = BTreeMap::new();
    let mut masters = BTreeSet::new();
    let mut images = BTreeMap::new();
    let mut members = Vec::new();
    for path in paths.iter().take(range.end).skip(range.start) {
        let xml = parse(book.xml(path)?)?;
        let slide = tree(&xml, p, "sld")?;
        book.load_images(path, xml.root_element())?;
        let layout_path = book.single_related(path, "slideLayout")?;
        if let Some(layout) = &layout_path
            && !layouts.contains_key(layout)
        {
            let xml = parse(book.xml(layout)?)?;
            let root = tree(&xml, p, "sldLayout")?;
            book.load_images(layout, xml.root_element())?;
            actions.layer(layout, xml.root_element())?;
            if let Some(master) = book.single_related(layout, "slideMaster")?
                && masters.insert(master.clone())
            {
                let xml = parse(book.xml(&master)?)?;
                tree(&xml, p, "sldMaster")?;
                book.load_images(&master, xml.root_element())?;
                book.load_theme(&master)?;
                actions.layer(&master, xml.root_element())?;
            }
            layouts.insert(layout.clone(), design::layout_bounds(book, layout, root)?);
        }
        let page = model.begin_slide()?;
        let part: Arc<str> = Arc::from(path.as_str());
        let mut graphics = art::Read::default();
        let mut checks = Vec::new();
        let mut protected = Vec::new();
        for shape in art::order(slide, p)? {
            if shape.has_tag_name((p, "graphicFrame")) {
                let id = structured::read(book, &part, shape, model, remaining)?;
                graphics.record(shape, book.class, model, id)?;
                checks.push((shape, id));
                continue;
            }
            if shape.has_tag_name((p, "pic")) {
                let id = pictures::read(book, &part, shape, model, remaining, &mut images)?;
                graphics.record(shape, book.class, model, id)?;
                checks.push((shape, id));
                continue;
            }
            let body = if shape.has_tag_name((p, "sp")) {
                child(shape, p, "txBody")?
            } else {
                None
            };
            let Some(body) = body else {
                let id = graphics.insert(shape, book.class, model, remaining)?;
                graphics.record(shape, book.class, model, id)?;
                checks.push((shape, id));
                continue;
            };
            let (left_emu, top_emu, width_emu, height_emu) = match bounds(shape, book.class)? {
                Some(position) => position,
                None => {
                    let index = placeholder(shape, p)?;
                    let inherited = layout_path
                        .as_ref()
                        .and_then(|path| layouts.get(path))
                        .and_then(|map| map.get(&index?))
                        .copied();
                    // PowerPoint keeps a shape without any frame and does not draw it, see
                    // tests/powerpoint/placeholder_frames.tsv of the eoc crate.
                    if inherited.is_none() {
                        let location = Location::Source {
                            part: Arc::clone(&part),
                            bytes: shape.range(),
                            object: None,
                        };
                        model.report_off_slide(page, location, Impact::NotOnSlide)?;
                    }
                    inherited.unwrap_or_default()
                }
            };
            let mut fonts = Vec::new();
            let value = text_with_fonts(body, book.class.drawing(), &mut fonts)?;
            *remaining = remaining
                .checked_sub(value.len() + size_of::<Object>())
                .ok_or(Error::Limit)?;
            let id = model.insert(Object::Drawing(Drawing {
                left_emu,
                top_emu,
                width_emu,
                height_emu,
                shape: Shape::TextBox(value),
            }))?;
            for (range, family) in fonts {
                model.record_font(id, range, family)?;
            }
            match text_target(body, book.class.drawing()) {
                Ok(_) => {}
                Err(Error::Unrepresentable) if design::editable(body, book.class)? => {}
                Err(Error::Unrepresentable) => protected.push((id, body.range())),
                Err(error) => return Err(error),
            }
            graphics.record(shape, book.class, model, Some(id))?;
            checks.push((shape, Some(id)));
        }
        members.push(graphics.members().clone());
        graphics.finish(model)?;
        for (id, bytes) in protected {
            model.report_kept_text(Location::Source {
                part: Arc::clone(&part),
                bytes,
                object: Some(id),
            })?;
        }
        actions.scan(&part, xml.root_element(), &checks, page, model, remaining)?;
        let opaque: HashSet<_> = checks
            .iter()
            .filter(|(shape, id)| id.is_none() && shape.has_tag_name((p, "grpSp")))
            .map(|(shape, _)| shape.id())
            .collect();
        for (shape, id) in checks {
            diagnose(book, &part, shape, id, model)?;
            // A member keeps the coordinates of a group that was not read.
            if id.is_some()
                && let Some(group) = shape.ancestors().skip(1).find(|n| opaque.contains(&n.id()))
            {
                model.report(
                    DiagnosticKind::UnknownLayoutOption,
                    Location::Source {
                        part: Arc::clone(&part),
                        bytes: group.range(),
                        object: id,
                    },
                )?;
            }
        }
    }
    design::read(book, model, range.start, &members)?;
    Ok(total)
}

/// Top, right, bottom and left inset of a text body that sets none, ECMA-376 Part 1 §21.1.2.1.1.
/// Binary decks have the same defaults in MS-ODRAW.
pub(crate) const TEXT_INSETS: [u64; 4] = [45_720, 91_440, 45_720, 91_440];

pub(crate) fn write_design(
    book: &Opc<'_>,
    out: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    art::attributes::write(out, before, after)?;
    design::write(book, out, before, after)
}

fn shape_xml(
    class: Conformance,
    position: Bounds,
    value: &str,
    id: u32,
    number: usize,
) -> Result<String> {
    if !valid_bounds(position) {
        return Err(Error::Unrepresentable);
    }
    let p = class.presentation();
    let a = class.drawing();
    let (x, y, cx, cy) = position;
    let value = escape(value)?;
    let shape = format!(
        r#"<p:sp xmlns:p="{p}" xmlns:a="{a}">
<p:nvSpPr><p:cNvPr id="{id}" name="TextBox {number}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>
<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>
<p:txBody><a:bodyPr/><a:p><a:r><a:t>{value}</a:t></a:r></a:p></p:txBody></p:sp>"#
    );
    Ok(shape)
}

fn insert(
    slide: Node<'_, '_>,
    class: Conformance,
    position: Bounds,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    if shapes::crosses_choice(slide)
        || xml::children(slide).filter(Node::is_element).any(|n| {
            !n.has_tag_name((p, "nvGrpSpPr"))
                && !n.has_tag_name((p, "grpSpPr"))
                && !n.has_tag_name((p, "extLst"))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let group = required(required(slide, p, "nvGrpSpPr")?, p, "cNvPr")?;
    let group_id = group
        .attribute("id")
        .ok_or(Error::InvalidXml)?
        .parse::<u32>()
        .map_err(|_| Error::InvalidXml)?;
    let id = if group_id == 2 { 1 } else { 2 };
    let shape = shape_xml(class, position, value, id, 1)?;
    if let Some(ext) = child(slide, p, "extLst")? {
        let start = ext.range().start;
        edits.replace(start..start, shape);
    } else {
        edits.append(slide, shape)?;
    }
    Ok(())
}

fn text_target<'a, 'i>(
    body: Node<'a, 'i>,
    a: &str,
) -> Result<(Node<'a, 'i>, Option<Node<'a, 'i>>)> {
    let mut paragraphs = xml::children(body).filter(|n| n.has_tag_name((a, "p")));
    let paragraph = paragraphs.next().ok_or(Error::InvalidXml)?;
    if paragraphs.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut runs = xml::children(paragraph).filter(|n| {
        n.is_element() && !n.has_tag_name((a, "pPr")) && !n.has_tag_name((a, "endParaRPr"))
    });
    let Some(run) = runs.next() else {
        return Ok((paragraph, None));
    };
    if runs.next().is_some() || !run.has_tag_name((a, "r")) {
        return Err(Error::Unrepresentable);
    }
    let target = required(run, a, "t")?;
    if target.children().any(|n| !n.is_text()) {
        return Err(Error::Unrepresentable);
    }
    Ok((paragraph, Some(target)))
}

fn update(
    body: Node<'_, '_>,
    class: Conformance,
    after: &Model,
    id: ObjectId,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    let a = class.drawing();
    if value.contains('\n') {
        return design::replace_body(body, class, after, id, edits);
    }
    match update_run(body, a, value, edits) {
        Err(Error::Unrepresentable) => design::replace_body(body, class, after, id, edits),
        result => result,
    }
}

fn update_run(body: Node<'_, '_>, a: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let (paragraph, target) = text_target(body, a)?;
    let value = escape(value)?;
    if let Some(target) = target {
        edits.set_inner(target, value)?;
    } else {
        let run = format!(r#"<a:r xmlns:a="{a}"><a:t>{value}</a:t></a:r>"#);
        if let Some(end) = child(paragraph, a, "endParaRPr")? {
            let start = end.range().start;
            edits.replace(start..start, run);
        } else {
            edits.append(paragraph, run)?;
        }
    }
    Ok(())
}

pub(crate) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let paths = paths(book)?;
    let p = book.class.presentation();
    let a = book.class.drawing();
    if before.order().is_empty()
        && let [id] = after.order()
        && let [path] = paths.as_slice()
        && before.slides() == after.slides()
        && matches!(after.object(*id)?, Object::Drawing(Drawing{shape:Shape::TextBox(value),..}) if !value.contains('\n'))
        && after.box_design(*id)?.is_none()
        && after.text_formats(*id)?.is_empty()
    {
        let original = book.xml(path)?;
        let xml = parse(original)?;
        let mut edits = Edits::default();
        let (position, value) = textbox(after, *id)?;
        insert(
            tree(&xml, p, "sld")?,
            book.class,
            position,
            value,
            &mut edits,
        )?;
        out.set(path, edits.apply(original)?)?;
        return Ok(());
    }
    let (_, removed) = order::by_source(before, after)?;
    let layers = order::Layers::new(before, after)?;
    if paths.len() != before.slides().len() {
        return Err(Error::InvalidSlideIndex);
    }
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    for (index, path) in paths.into_iter().enumerate() {
        if removed.contains(&index) {
            continue;
        }
        let original = book.xml(&path)?;
        let xml = parse(original)?;
        let slide = tree(&xml, p, "sld")?;
        let mut ids = layers.entries(index)?;
        let target = layers.layers(index)?;
        if ids.iter().any(|&id| !simple_box(before, id))
            || target.iter().any(|layer| {
                !simple_box(after, layer.id)
                    || layer.source.is_none()
                    || layer.source.is_some_and(|i| {
                        crate::textbox(before, ids[i]).map(|v| v.0)
                            != crate::textbox(after, layer.id).map(|v| v.0)
                    })
            })
        {
            pictures::Page {
                book,
                path: &path,
                source: None,
                slide,
                before,
                after,
                ids,
                target,
            }
            .write(out, &mut remaining)?;
            continue;
        }
        let page_ids: Vec<_> = target.iter().map(|layer| layer.id).collect();
        let mut pending = page_ids.as_slice();
        let mut slots = Vec::new();
        for shape in xml::children(slide).filter(|n| n.has_tag_name((p, "sp"))) {
            if let Some(body) = child(shape, p, "txBody")? {
                slots.push((shape, body));
            }
        }
        let order = order::page(slots.len(), &mut ids, &mut pending, before, after)?;
        if !ids.is_empty() || !pending.is_empty() {
            return Err(Error::Unrepresentable);
        }
        if order.structural || order.entries.iter().any(|item| item.old != item.value) {
            let mut edits = Edits::default();
            let used = shapes::check(slide, &slots, &order, book.class)?;
            let mut free = (1..=u32::MAX).filter(|id| !used.contains(id));
            order.write(&slots, &mut edits, &mut remaining, |_, item, patch| {
                let (shape, body) = slots[item.source];
                if item.copy {
                    shapes::copy(shape, book.class, free.next().ok_or(Error::Limit)?, patch)?;
                }
                if item.value != item.old {
                    if text(body, a)? != item.old {
                        return Err(Error::Unrepresentable);
                    }
                    update(body, book.class, after, item.id, item.value, patch)?;
                }
                Ok(())
            })?;
            let written = edits.apply(original)?;
            if order.structural {
                let output = parse(&written)?;
                let mut targets = xml::children(tree(&output, p, "sld")?)
                    .filter(|n| n.has_tag_name((p, "sp")))
                    .filter(|n| xml::children(*n).any(|c| c.has_tag_name((p, "txBody"))));
                for item in &order.entries {
                    let source = slots[item.source].0;
                    let target = targets.next().ok_or(Error::Unrepresentable)?;
                    if !shapes::links(source, book.class).eq(shapes::links(target, book.class)) {
                        return Err(Error::Unrepresentable);
                    }
                    if item.copy {
                        for (_, _, id) in shapes::links(source, book.class) {
                            book.check_copy_link(&path, id)?;
                        }
                    }
                }
                if targets.next().is_some() {
                    return Err(Error::Unrepresentable);
                }
            }
            out.set(&path, written)?;
        }
    }
    Ok(())
}

fn simple_box(model: &Model, id: ObjectId) -> bool {
    matches!(
        model.object(id),
        Ok(Object::Drawing(Drawing {
            shape: Shape::TextBox(_),
            ..
        }))
    )
}

fn new_box(class: Conformance, model: &Model, id: ObjectId, number: u32) -> Result<String> {
    let (position, value) = textbox(model, id)?;
    let xml = shape_xml(class, position, value, number, number as usize)?;
    if !value.contains('\n')
        && model.box_design(id)?.is_none()
        && model.text_formats(id)?.is_empty()
    {
        return Ok(xml);
    }
    let doc = parse(&xml)?;
    let mut edits = Edits::default();
    let body = required(doc.root_element(), class.presentation(), "txBody")?;
    edits.replace(body.range(), design::body(class, model, id)?);
    edits.apply(&xml)
}

fn place(
    shape: Node<'_, '_>,
    class: Conformance,
    position: Bounds,
    edits: &mut Edits,
) -> Result<()> {
    if !valid_bounds(position) {
        return Err(Error::Unrepresentable);
    }
    let a = class.drawing();
    let props = required(shape, class.presentation(), "spPr")?;
    let (x, y, cx, cy) = position;
    if let Some(transform) = child(props, a, "xfrm")? {
        let off = required(transform, a, "off")?;
        let ext = required(transform, a, "ext")?;
        for (node, key, value) in [
            (off, "x", x),
            (off, "y", y),
            (ext, "cx", cx as i64),
            (ext, "cy", cy as i64),
        ] {
            if node
                .attribute(key)
                .is_none_or(|v| v.parse::<i64>() != Ok(value))
            {
                crate::opc::picture::set_attribute(node, key, &value.to_string(), edits)?;
            }
        }
    } else {
        let content = format!(
            r#"<a:xfrm xmlns:a="{a}"><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#
        );
        if let Some(first) = props.children().find(Node::is_element) {
            let start = first.range().start;
            edits.replace(start..start, content);
        } else {
            edits.append(props, content)?;
        }
    }
    Ok(())
}

pub(crate) fn write_added(
    book: &Opc<'_>,
    out: &mut Parts,
    before: &Model,
    after: &Model,
    origin: Option<(eoc_model::SlideId, &str)>,
    page: eoc_model::SlideId,
    path: &str,
) -> Result<()> {
    let mut old = Vec::new();
    let from = if let Some((source, path)) = origin {
        let pages = before.page_objects()?;
        old = order::roots(before, pages.get(&source).ok_or(Error::InvalidSlideIndex)?)?;
        Some(path)
    } else {
        None
    };
    let positions: BTreeMap<_, _> = old.iter().copied().zip(0..).collect();
    let pages = after.page_objects()?;
    let current = order::roots(after, pages.get(&page).ok_or(Error::InvalidSlideIndex)?)?;
    let mut known = BTreeSet::new();
    let mut target = Vec::new();
    for id in current {
        let root = after.copy_source(id).unwrap_or(id);
        let source = positions.get(&root).copied();
        let copy = source.is_some() && !known.insert(root);
        target.push(order::Layer { id, source, copy });
    }
    let source = out.text(path)?.to_owned();
    let xml = parse(&source)?;
    let slide = tree(&xml, book.class.presentation(), "sld")?;
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    pictures::Page {
        book,
        path,
        slide,
        source: from,
        before,
        after,
        ids: &old,
        target: &target,
    }
    .write(out, &mut remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_scopes_namespaces_and_precedes_the_group_extension_list() -> Result<()> {
        for class in [Conformance::Strict, Conformance::Transitional] {
            let p = class.presentation();
            let a = class.drawing();
            let source = format!(
                r#"<s:sld xmlns:s="{p}" xmlns:p="urn:1" xmlns:a="urn:2"><s:cSld><s:spTree>
<s:nvGrpSpPr><s:cNvPr id="2" name=""/><s:cNvGrpSpPr/><s:nvPr/></s:nvGrpSpPr>
<s:grpSpPr/><s:extLst><s:ext uri="1"><p:sp a:id="3"/></s:ext></s:extLst>
</s:spTree></s:cSld></s:sld>"#
            );
            let doc = parse(&source)?;
            let slide = tree(&doc, p, "sld")?;
            let position = (-12700, 635, 1524000, 381000);
            let initial = " 初版往返校验文本<&>\r\n ";
            let mut edits = Edits::default();
            insert(slide, class, position, initial, &mut edits)?;
            let output = edits.apply(&source)?;
            let reopened = parse(&output)?;
            let result = tree(&reopened, p, "sld")?;
            let shape = required(result, p, "sp")?;
            assert_eq!(shape.next_sibling_element(), child(result, p, "extLst")?);
            assert_eq!(bounds(shape, class)?, Some(position));
            assert_eq!(text(required(shape, p, "txBody")?, a)?, initial);
            let props = required(required(shape, p, "nvSpPr")?, p, "cNvPr")?;
            assert_eq!(props.attribute("id"), Some("1"));
            assert_eq!(props.attribute("name"), Some("TextBox 1"));
            let mut without_shape = output.clone();
            without_shape.replace_range(shape.range(), "");
            assert_eq!(without_shape, source);
        }
        Ok(())
    }

    #[test]
    fn editing_one_run_preserves_styling_and_unknown_markup() -> Result<()> {
        let class = Conformance::Strict;
        let a = class.drawing();
        let p = class.presentation();
        let input = format!(
            r#"<txBody xmlns="{p}" xmlns:d="{a}" xmlns:u="urn:1" u:k=">">
<d:bodyPr/><d:p><d:r><d:rPr sz="2600"><d:extLst><d:ext uri="1"><u:t/></d:ext></d:extLst></d:rPr>
<d:t u:id='2'>初版往返校验文本</d:t></d:r><d:endParaRPr/></d:p></txBody>"#
        );
        let doc = parse(&input)?;
        let mut edits = Edits::default();
        update_run(doc.root_element(), a, "修订后往返校验文本<&", &mut edits)?;
        let output = edits.apply(&input)?;
        assert_eq!(
            output,
            input.replace("初版往返校验文本", "修订后往返校验文本&lt;&amp;")
        );
        assert_eq!(
            text(parse(&output)?.root_element(), a)?,
            "修订后往返校验文本<&"
        );
        Ok(())
    }

    #[test]
    fn inserting_into_an_empty_paragraph_retains_its_end_properties() -> Result<()> {
        let a = Conformance::Transitional.drawing();
        for paragraph in ["<p/>", r#"<p><pPr/><endParaRPr sz="1300"/></p>"#] {
            let input = format!(r#"<txBody xmlns="{a}"><bodyPr/>{paragraph}</txBody>"#);
            let doc = parse(&input)?;
            let mut edits = Edits::default();
            update_run(doc.root_element(), a, "初版往返校验文本", &mut edits)?;
            let output = edits.apply(&input)?;
            let reopened = parse(&output)?;
            let body = reopened.root_element();
            assert_eq!(text(body, a)?, "初版往返校验文本");
            let para = required(body, a, "p")?;
            let run = required(para, a, "r")?;
            assert_eq!(run.next_sibling_element(), child(para, a, "endParaRPr")?);
        }
        Ok(())
    }

    #[test]
    fn multiple_runs_with_a_field_are_preserved_before_the_caller_edits_the_text_box() -> Result<()>
    {
        for class in [Conformance::Strict, Conformance::Transitional] {
            let mut parts = crate::opc::blank(crate::DocumentApp::Show, class)?;
            let path = paths(&Opc::open(&parts)?)?.remove(0);
            let slide = parts.text(&path)?;
            let doc = parse(slide)?;
            let mut edits = Edits::default();
            insert(
                tree(&doc, class.presentation(), "sld")?,
                class,
                (1, 1, 2, 2),
                "1",
                &mut edits,
            )?;
            let source = edits
                .apply(slide)?
                .replace("</a:p>", r#"<a:r><a:t>2</a:t></a:r><a:fld id="{0B5A183F-BEEA-4F16-B15B-D86FFF4BD345}" type="slidenum"/></a:p>"#);
            parts.set(&path, source.clone())?;
            let (package, document) = crate::Package::open(&parts.encode()?)?;
            let snapshot = document.snapshot()?;
            let id = snapshot.model().order()[0];
            assert_eq!(textbox(snapshot.model(), id)?.1, "12");
            assert_eq!(
                snapshot.model().capability(id)?,
                eoc_model::Capability::Preserve
            );
            let result = document.edit(snapshot.version(), |tx| {
                let Object::Drawing(mut drawing) = tx.model().object(id)?.clone() else {
                    unreachable!()
                };
                drawing.shape = Shape::TextBox("3".into());
                tx.replace(id, Object::Drawing(drawing))
            });
            assert!(matches!(
                result,
                Err(eoc_model::ModelError::Restricted {
                    reason: DiagnosticKind::UnsupportedObject,
                    ..
                })
            ));
            let output = package.encode(&document.snapshot()?)?;
            assert_eq!(
                crate::Package::open(&output)?.0.part(&path)?,
                source.as_bytes()
            );
        }
        Ok(())
    }

    #[test]
    fn complex_text_is_read_without_flattening_it_on_write() -> Result<()> {
        let a = Conformance::Transitional.drawing();
        let run = "<r><t>1</t></r>";
        for (content, expected) in [
            (format!("<p>{run}{run}</p>"), "11"),
            (format!("<p>{run}</p><p>{run}</p>"), "1\n1"),
            (format!("<p>{run}<br/>{run}</p>"), "1\n1"),
            ("<p><fld><t>1</t></fld></p>".into(), "1"),
            ("<p><r><t>1<!--2-->3</t></r></p>".into(), "13"),
        ] {
            let input = format!(r#"<txBody xmlns="{a}"><bodyPr/>{content}</txBody>"#);
            let doc = parse(&input)?;
            let mut edits = Edits::default();
            assert_eq!(text(doc.root_element(), a)?, expected);
            assert_eq!(
                update_run(doc.root_element(), a, "修订后往返校验文本", &mut edits),
                Err(Error::Unrepresentable)
            );
            assert_eq!(edits.apply(&input)?, input);
        }
        Ok(())
    }

    #[test]
    fn editing_an_inherited_placeholder_never_moves_geometry_into_the_slide() -> Result<()> {
        let class = Conformance::Transitional;
        let a = class.drawing();
        let mut parts = crate::opc::blank(crate::DocumentApp::Show, class)?;
        let book = Opc::open(&parts)?;
        let slide = paths(&book)?.remove(0);
        let layout = book.single_related(&slide, "slideLayout")?.unwrap();
        let props = r#"<p:nvSpPr><p:cNvPr id="2" name=""/><p:cNvSpPr/><p:nvPr><p:ph idx="14"/></p:nvPr></p:nvSpPr>"#;
        let position = format!(
            r#"<p:sp xmlns:d="{a}">{props}<p:spPr><d:xfrm><d:off x="-635" y="635"/>
<d:ext cx="1000000" cy="480000"/></d:xfrm></p:spPr></p:sp></p:spTree>"#
        );
        let shape = format!(
            r#"<p:sp xmlns:d="{a}">{props}<p:spPr/><p:txBody><d:bodyPr/><d:p>
<d:r><d:t>初版往返校验文本</d:t></d:r></d:p></p:txBody></p:sp></p:spTree>"#
        );
        parts.set(
            &layout,
            parts.text(&layout)?.replace("</p:spTree>", &position),
        )?;
        parts.set(&slide, parts.text(&slide)?.replace("</p:spTree>", &shape))?;
        let book = Opc::open(&parts)?;
        let mut model = Model::default();
        let mut budget = crate::MAX_EXPANDED_BYTES;
        read(&book, 0..usize::MAX, &mut model, &mut budget)?;
        let id = model.order()[0];
        let (geometry, value) = textbox(&model, id)?;
        assert_eq!(geometry, (-635, 635, 1000000, 480000));
        assert_eq!(value, "初版往返校验文本");
        let doc = eoc_model::Document::new(model)?;
        let before = doc.snapshot()?;
        let after = doc.edit(before.version(), |edit| {
            let Object::Drawing(mut drawing) = edit.model().object(id)?.clone() else {
                unreachable!()
            };
            drawing.shape = Shape::TextBox("修订后往返校验文本".into());
            edit.replace(id, Object::Drawing(drawing))
        })?;
        let mut out = parts.clone();
        write(&book, before.model(), after.model(), &mut out)?;
        assert_eq!(out.text(&layout)?, parts.text(&layout)?);
        assert_eq!(
            out.text(&slide)?,
            parts
                .text(&slide)?
                .replace("初版往返校验文本", "修订后往返校验文本")
        );
        let reopened = Parts::read(&out.encode()?)?;
        let mut result = Model::default();
        let mut budget = crate::MAX_EXPANDED_BYTES;
        read(
            &Opc::open(&reopened)?,
            0..usize::MAX,
            &mut result,
            &mut budget,
        )?;
        assert_eq!(
            textbox(&result, result.order()[0])?,
            (geometry, "修订后往返校验文本")
        );
        Ok(())
    }

    #[test]
    fn transform_limits_are_checked_without_rounding() {
        assert!(valid_bounds((MIN_OFFSET, MAX_EMU as i64, MAX_EMU, 0)));
        assert!(!valid_bounds((MIN_OFFSET - 1, 0, 0, 0)));
        assert!(!valid_bounds((0, MAX_EMU as i64 + 1, 0, 0)));
        assert!(!valid_bounds((0, 0, MAX_EMU + 1, 0)));
        assert!(!valid_bounds((0, 0, 0, u64::MAX)));
    }

    #[test]
    fn explicit_font_ranges_use_decoded_utf8_offsets_and_exclude_breaks() -> Result<()> {
        let a = Conformance::Strict.drawing();
        let source = format!(
            r#"<t xmlns="{a}"><p><pPr><defRPr><latin typeface="Arial"/></defRPr></pPr>
<r><t>1&amp;</t></r><br/><r><rPr><ea typeface="EOC"/></rPr><t>初版往返校验文本</t></r>
</p><p><r><rPr><latin typeface="+mn-lt"/></rPr><t>2</t></r>
<r><rPr><latin typeface="Arial"/><ea typeface="EOC"/></rPr><t>3</t></r>
<r><rPr><latin typeface="Arial"/></rPr><t/></r></p></t>"#
        );
        let xml = parse(&source)?;
        let mut fonts = Vec::new();
        let value = text_with_fonts(xml.root_element(), a, &mut fonts)?;
        assert_eq!(value, "1&\n初版往返校验文本\n23");
        assert_eq!(fonts, [(0..2, "Arial"), (3..value.len() - 3, "EOC")]);
        Ok(())
    }

    #[test]
    fn later_slide_reports_only_its_own_damage_and_preserves_an_early_edit() -> Result<()> {
        use DiagnosticKind::{
            BrokenLink, ExternalReference, Loading, ProtectedRegion, UnsupportedObject,
        };
        const FIRST: &str = "ppt/slides/slide1.xml";
        const SECOND: &str = "ppt/slides/slide2.xml";
        const RELS: &str = "ppt/slides/_rels/slide1.xml.rels";
        const MAIN_RELS: &str = "ppt/_rels/presentation.xml.rels";
        for class in [Conformance::Strict, Conformance::Transitional] {
            let mut parts = crate::opc::blank(crate::DocumentApp::Show, class)?;
            let r = class.rel();
            let a = class.drawing();
            let main = "ppt/presentation.xml";
            parts.set(
                main,
                parts.text(main)?.replace(
                    "</p:sldIdLst>",
                    r#"<p:sldId id="257" r:id="s2"/></p:sldIdLst>"#,
                ),
            )?;
            parts.set(MAIN_RELS, parts.text(MAIN_RELS)?.replace(
                "</Relationships>",
                &format!(r#"<Relationship Id="s2" Type="{r}/slide" Target="slides/slide2.xml"/></Relationships>"#),
            ))?;
            parts.set(crate::opc::TYPES, parts.text(crate::opc::TYPES)?.replace(
                "</Types>",
                r#"<Override PartName="/ppt/slides/slide2.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>"#,
            ))?;
            parts.add("ppt/slides/_rels/slide2.xml.rels", parts.text(RELS)?.into())?;
            parts.set(RELS, parts.text(RELS)?.replace("</Relationships>", &format!(
                r#"<Relationship Id="ext" Type="{r}/hyperlink" TargetMode="External" Target="https://example.invalid/"/>
<Relationship Id="jump" Type="{r}/slide" Target="slide2.xml"/></Relationships>"#
            )))?;
            let slide = parts.text(FIRST)?;
            let make = |lock: &str, links: &str, tail: &str| {
                slide.replace(
                    "</p:spTree>",
                    &format!(
                        r#"<p:sp xmlns:d="{a}" xmlns:k="{r}"><p:nvSpPr><p:cNvPr id="2" name=""/>
<p:cNvSpPr txBox="1">{lock}</p:cNvSpPr><p:nvPr/></p:nvSpPr>
<p:spPr><d:xfrm><d:off x="0" y="0"/><d:ext cx="1" cy="2"/></d:xfrm></p:spPr>
<p:txBody><d:bodyPr/><d:p><d:r><d:rPr>{links}</d:rPr><d:t>初版往返校验文本</d:t></d:r></d:p>
</p:txBody></p:sp>{tail}</p:spTree>"#
                    ),
                )
            };
            let first = make(
                r#"<d:spLocks noTextEdit="false"/>"#,
                r#"<d:hlinkClick k:id="ext"/><d:hlinkMouseOver k:id="jump" action="ppaction://hlinksldjump"/>"#,
                "",
            );
            let lock = r#"<d:spLocks noTextEdit="1"/>"#;
            let missing = r#"<d:hlinkClick k:id="missing"/>"#;
            let picture = format!(
                r#"<p:pic xmlns:d="{a}" xmlns:k="{r}"><p:nvPicPr><p:cNvPr id="3" name="">
<d:hlinkClick k:id="" action="ppaction://media"/></p:cNvPr><p:cNvPicPr><d:picLocks noChangeAspect="1"/></p:cNvPicPr>
<p:nvPr/></p:nvPicPr><p:blipFill/><p:spPr/></p:pic>"#
            );
            let second = make(
                lock,
                &format!(r#"<d:ea typeface="EOC"/>{missing}"#),
                &picture,
            );
            parts.set(FIRST, first)?;
            parts.add(SECOND, second.clone())?;
            let (mut package, document) = crate::Package::open_first_bytes(&parts.encode()?, 1)?;
            let initial = document.snapshot()?;
            let id = initial.model().order()[0];
            let expected = r#"<d:hlinkClick k:id="ext"/>"#;
            let begin = parts.text(FIRST)?.find(expected).ok_or(Error::InvalidXml)?;
            let source = Location::Source {
                part: FIRST.into(),
                bytes: begin..begin + expected.len(),
                object: Some(id),
            };
            let first_page = initial.model().slides()[0];
            let check_first = |model: &Model| {
                let mut issues = model.diagnostics().filter(|d| d.kind != Loading);
                let issue = issues.next().unwrap();
                assert_eq!(issue.kind, ExternalReference);
                assert_eq!(issue.location, source);
                assert_eq!(issue.source_slide, Some(first_page));
                assert!(issues.next().is_none());
                assert!(model.diagnostics().any(|d| d.kind == Loading));
            };
            check_first(initial.model());
            let batch = package.prepare_load(1)?.unwrap();
            let edited = document.edit(initial.version(), |tx| {
                let Object::Drawing(mut drawing) = tx.model().object(id)?.clone() else {
                    unreachable!()
                };
                drawing.shape = Shape::TextBox("修订后往返校验文本".into());
                tx.replace(id, Object::Drawing(drawing))
            })?;
            package.publish_load(&document, batch)?;
            let loaded = document.snapshot()?;
            let model = loaded.model();
            assert_eq!(model.object(id)?, edited.model().object(id)?);
            check_first(edited.model());
            let locked = Some(model.order()[1]);
            assert_eq!(model.diagnostics().count(), 4);
            assert!(model.diagnostics().any(|d| d.kind == ExternalReference
                && d.location == source
                && d.source_slide == Some(first_page)));
            for (kind, fragment, object) in [
                (ProtectedRegion, lock, locked),
                (BrokenLink, missing, locked),
                (UnsupportedObject, picture.as_str(), None),
            ] {
                let start = second.find(fragment).unwrap();
                let location = Location::Source {
                    part: SECOND.into(),
                    bytes: start..start + fragment.len(),
                    object,
                };
                assert!(
                    model
                        .diagnostics()
                        .any(|d| d.kind == kind && d.location == location)
                );
            }
            let font = Location::Text {
                object: model.order()[1],
                bytes: 0.."初版往返校验文本".len(),
                family: "EOC".into(),
            };
            assert!(
                loaded
                    .diagnostics(&BTreeMap::new())?
                    .iter()
                    .any(|d| { d.kind == DiagnosticKind::MissingFont && d.location == font })
            );
        }
        Ok(())
    }
}
