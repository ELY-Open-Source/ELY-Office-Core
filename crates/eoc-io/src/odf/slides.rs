pub(crate) mod animation;
pub(crate) mod convert;
pub(crate) mod media;
pub(crate) mod review;
pub(crate) mod transition;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    DiagnosticKind, Drawing, EMU_PER_LOGICAL_PX, EMU_PER_PT, Location, Model, Object, ObjectId,
    Shape,
};
use roxmltree::Node;

use super::{CONTENT, DRAW, OFFICE, STYLE, SVG, TABLE, TEXT, picture, text, units};
use crate::slides::order;
use crate::xml::Edits;
use crate::{Bounds, DocumentApp, Error, MAX_EXPANDED_BYTES, Result, textbox};

mod actions;
pub(super) mod anchors;
pub(crate) mod design;
mod foreign;
pub(crate) use foreign::{decorated, unmodelled};
pub(super) mod objects;
pub(crate) use objects::numbered;
pub(super) mod pictures;
mod structured;
pub(super) use pictures::{duplicate_frames, new_frames};
#[cfg(test)]
mod roundtrip;

pub(crate) const PRESENTATION: &str = "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0";
const ANIM: &str = "urn:oasis:names:tc:opendocument:xmlns:animation:1.0";
pub(crate) const DR3D: &str = "urn:oasis:names:tc:opendocument:xmlns:dr3d:1.0";
const EMU_PER_CM: i128 = 360_000;

pub(super) fn blank() -> &'static str {
    r#"<draw:page draw:name="Slide 1" draw:master-page-name="Default"/>"#
}

fn emu(raw: &str) -> Result<i128> {
    scaled_emu(raw, 1)
}

pub(crate) fn scaled_emu(raw: &str, factor: u32) -> Result<i128> {
    let (number, unit) = raw
        .split_at_checked(raw.len().saturating_sub(2))
        .ok_or(Error::InvalidXml)?;
    let scale = match unit {
        "cm" => EMU_PER_CM,
        "mm" => EMU_PER_CM / 10,
        "in" => i128::from(EMU_PER_PT) * 72,
        "pt" => i128::from(EMU_PER_PT),
        "pc" => i128::from(EMU_PER_PT) * 12,
        "px" => i128::from(EMU_PER_LOGICAL_PX),
        _ => return Err(Error::InvalidXml),
    } * i128::from(factor);
    let magnitude = number.strip_prefix('-').unwrap_or(number);
    let (whole, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|d| d.is_ascii_digit())
    {
        return Err(Error::InvalidXml);
    }
    let units = if whole.is_empty() {
        0
    } else {
        whole.parse::<u64>().map_err(|_| Error::Limit)?
    };
    // Carry tenths from right to left so an arbitrary decimal rounds only once.
    let tenths = fraction.bytes().rev().fold(0, |carry, digit| {
        carry / 10 + i128::from(digit - b'0') * scale
    });
    let length = i128::from(units) * scale + (tenths + 5) / 10;
    Ok(if number.starts_with('-') {
        -length
    } else {
        length
    })
}

pub(super) fn cm(value: i128) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let scaled = (value.abs() * 1_000_000 + EMU_PER_CM / 2) / EMU_PER_CM;
    format!("{sign}{}.{:06}cm", scaled / 1_000_000, scaled % 1_000_000)
}

pub(super) fn geometry(frame: Node<'_, '_>) -> Result<Bounds> {
    if frame.has_attribute((DRAW, "transform"))
        && !frame
            .ancestors()
            .any(|n| n.has_tag_name((OFFICE, "presentation")))
    {
        return Err(Error::Unsupported);
    }
    let offset = |name: &str| {
        let raw = frame.attribute((SVG, name)).unwrap_or("0cm");
        i64::try_from(emu(raw)?).map_err(|_| Error::Limit)
    };
    let extent = |name: &str| {
        let raw = frame.attribute((SVG, name)).ok_or(Error::Unsupported)?;
        let value = emu(raw)?;
        if value < 0 {
            return Err(Error::InvalidXml);
        }
        u64::try_from(value).map_err(|_| Error::Limit)
    };
    let bounds = (
        offset("x")?,
        offset("y")?,
        extent("width")?,
        extent("height")?,
    );
    objects::transform::read(frame, bounds).map(|v| v.0)
}

pub(super) fn text_box<'a, 'i>(frame: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    if !frame.has_tag_name((DRAW, "frame")) {
        return None;
    }
    frame
        .children()
        .find(|n| n.has_tag_name((DRAW, "text-box")))
}

pub(super) fn linked_frame<'a, 'i>(frame: Node<'a, 'i>) -> Node<'a, 'i> {
    if frame.has_tag_name((DRAW, "a")) {
        let mut children = frame.children().filter(Node::is_element);
        if let Some(child) = children.next()
            && child.tag_name().namespace() == Some(DRAW)
            && matches!(
                child.tag_name().name(),
                "frame" | "rect" | "ellipse" | "g" | "connector" | "path" | "line"
            )
            && children.next().is_none()
        {
            return child;
        }
    }
    frame
}

fn boxes<'a, 'i>(page: Node<'a, 'i>) -> impl Iterator<Item = (Node<'a, 'i>, Node<'a, 'i>)> {
    page.children()
        .map(linked_frame)
        .filter_map(|frame| text_box(frame).map(|body| (frame, body)))
}

fn paragraph(n: Node<'_, '_>) -> bool {
    n.has_tag_name((TEXT, "p")) || n.has_tag_name((TEXT, "h"))
}

pub(super) use structured::chart_source;

pub(super) type GraphicStyles<'a, 'i> = BTreeMap<(&'a str, &'a str), Option<Node<'a, 'i>>>;

pub(super) fn graphic_styles<'a, 'i>(
    root: Node<'a, 'i>,
    styles: Option<Node<'a, 'i>>,
) -> GraphicStyles<'a, 'i> {
    let mut index = GraphicStyles::new();
    let common = styles
        .into_iter()
        .flat_map(|s| s.children())
        .filter(|n| n.has_tag_name((OFFICE, "styles")));
    let automatic = root
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")));
    for style in common.chain(automatic).flat_map(|n| n.children()) {
        let Some(family @ ("graphic" | "presentation")) = style.attribute((STYLE, "family")) else {
            continue;
        };
        let name = if style.has_tag_name((STYLE, "default-style")) {
            ""
        } else if style.has_tag_name((STYLE, "style"))
            && let Some(name) = style.attribute((STYLE, "name"))
        {
            name
        } else {
            continue;
        };
        index
            .entry((family, name))
            .and_modify(|old| *old = None)
            .or_insert(Some(style));
    }
    index
}

pub(super) fn protection(
    frame: Node<'_, '_>,
    styles: &GraphicStyles<'_, '_>,
) -> Option<DiagnosticKind> {
    use DiagnosticKind::{ProtectedRegion, UnresolvedDependency};
    match protection_flags(frame, styles).map(str::trim) {
        Some("none") => None,
        Some(value)
            if !value.is_empty()
                && value
                    .split_whitespace()
                    .all(|flag| matches!(flag, "content" | "position" | "size")) =>
        {
            let presentation = frame
                .ancestors()
                .any(|n| n.has_tag_name((OFFICE, "presentation")));
            (!presentation || value.split_whitespace().any(|flag| flag == "content"))
                .then_some(ProtectedRegion)
        }
        _ => Some(UnresolvedDependency),
    }
}

fn protection_flags<'a>(frame: Node<'_, '_>, styles: &GraphicStyles<'a, '_>) -> Option<&'a str> {
    let (family, mut name) = match frame.attribute((PRESENTATION, "style-name")) {
        Some(name) => ("presentation", name),
        None => (
            "graphic",
            frame.attribute((DRAW, "style-name")).unwrap_or(""),
        ),
    };
    let mut seen = BTreeSet::new();
    loop {
        let Some(entry) = styles.get(&(family, name)) else {
            return name.is_empty().then_some("none");
        };
        let style = (*entry)?;
        if !seen.insert(name) {
            return None;
        }
        if let Some(value) = style
            .children()
            .find(|n| n.has_tag_name((STYLE, "graphic-properties")))
            .and_then(|n| n.attribute((STYLE, "protect")))
        {
            return Some(value);
        }
        if name.is_empty() {
            return Some("none");
        }
        name = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
    }
}

pub(super) fn alternative<'a, 'i>(
    frame: Node<'a, 'i>,
    container: Node<'a, 'i>,
) -> Option<Node<'a, 'i>> {
    frame.children().find(|&n| {
        n != container
            && (n.has_tag_name((TABLE, "table"))
                || (n.tag_name().namespace() == Some(DRAW)
                    && matches!(
                        n.tag_name().name(),
                        "text-box"
                            | "image"
                            | "object"
                            | "object-ole"
                            | "applet"
                            | "floating-frame"
                            | "plugin"
                    )))
    })
}

fn diagnose(
    frame: Node<'_, '_>,
    object: Option<ObjectId>,
    pictures: &picture::Reader<'_, '_>,
    layers: Option<Node<'_, '_>>,
    targets: &BTreeSet<&str>,
    model: &mut Model,
) -> Result<()> {
    use DiagnosticKind::{ProtectedRegion, UnresolvedDependency, UnsupportedObject};
    let mut report = |kind, node: Node<'_, '_>| {
        model.report(
            kind,
            Location::Source {
                part: CONTENT.into(),
                bytes: node.range(),
                object,
            },
        )
    };
    if let Some(container) = text_box(frame) {
        if let Some(other) = alternative(frame, container) {
            report(UnsupportedObject, other)?;
        }
        if frame.has_attribute((DRAW, "copy-of")) {
            report(UnresolvedDependency, frame)?;
        }
        if container.has_attribute((DRAW, "chain-next-name")) {
            report(UnresolvedDependency, container)?;
        }
        if matches!(
            frame.attribute((PRESENTATION, "placeholder")),
            Some("1" | "true")
        ) && design::placeholder(frame).is_none()
        {
            report(UnsupportedObject, frame)?;
        }
        match editable_paragraph(container) {
            Ok(_) => {}
            Err(Error::Unrepresentable) if design::editable(container) => {}
            Err(Error::Unrepresentable) => report(UnsupportedObject, container)?,
            Err(error) => return Err(error),
        }
    } else if object.is_none() {
        report(UnsupportedObject, frame)?;
    }
    let status = pictures.protection(frame);
    if let Some(kind) = status {
        report(kind, frame)?;
    }
    if let Some(name) = frame.attribute((DRAW, "layer")) {
        let mut matching = layers.into_iter().flat_map(|s| s.children()).filter(|n| {
            n.has_tag_name((DRAW, "layer")) && n.attribute((DRAW, "name")) == Some(name)
        });
        let layer_status = match (matching.next(), matching.next()) {
            (Some(layer), None) => match layer.attribute((DRAW, "protected")) {
                Some("1" | "true") => Some(ProtectedRegion),
                Some("0" | "false") | None => None,
                _ => Some(UnresolvedDependency),
            },
            _ => Some(UnresolvedDependency),
        };
        if let Some(kind) = layer_status
            && Some(kind) != status
        {
            report(kind, frame)?;
        }
    }
    let wrapper = frame
        .parent_element()
        .filter(|n| n.has_tag_name((DRAW, "a")));
    let group = object.is_some() && frame.has_tag_name((DRAW, "g"));
    for node in wrapper
        .into_iter()
        .chain(frame.descendants().filter(Node::is_element))
    {
        if group
            && node != frame
            && Some(node) != wrapper
            && node
                .ancestors()
                .take_while(|&n| n != frame)
                .any(|n| n.tag_name().namespace() == Some(DRAW))
        {
            continue;
        }
        for kind in actions::issues(node, targets, pictures.parts)?
            .into_iter()
            .flatten()
        {
            report(kind, node)?;
        }
        if node.tag_name().namespace() == Some(TEXT)
            && matches!(node.attribute((TEXT, "protected")), Some("1" | "true"))
        {
            report(ProtectedRegion, node)?;
        }
    }
    Ok(())
}

fn read_box(
    frame: Node<'_, '_>,
    container: Node<'_, '_>,
    fonts: &text::Fonts<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<ObjectId> {
    let page = *model.slides().last().ok_or(Error::InvalidSlideIndex)?;
    let (left_emu, top_emu, width_emu, height_emu) =
        if let Some(bound) = design::inherited_frame(model, page, frame)? {
            (
                bound.left_emu,
                bound.top_emu,
                bound.width_emu,
                bound.height_emu,
            )
        } else {
            geometry(frame)?
        };
    let mut value = String::new();
    let mut ranges = Vec::new();
    *remaining = remaining
        .checked_sub(size_of::<Object>())
        .ok_or(Error::Limit)?;
    for (i, p) in design::paragraphs(container).into_iter().enumerate() {
        let separator = usize::from(i != 0);
        let limit = remaining.checked_sub(separator).ok_or(Error::Limit)?;
        let (line, spans) = text::read_with_ranges(p, limit, fonts)?;
        *remaining = limit - line.len();
        value
            .try_reserve(line.len() + separator)
            .map_err(|_| Error::Limit)?;
        if i != 0 {
            value.push('\n');
        }
        let offset = value.len();
        ranges.try_reserve(spans.len()).map_err(|_| Error::Limit)?;
        for (bytes, family) in spans {
            ranges.push((offset + bytes.start..offset + bytes.end, family));
        }
        value.push_str(&line);
    }
    let id = model.insert(Object::Drawing(Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape: Shape::TextBox(value),
    }))?;
    for (bytes, family) in ranges {
        model.record_font(id, bytes, family)?;
    }
    Ok(id)
}

pub(super) fn read(
    body: Node<'_, '_>,
    styles: Option<Node<'_, '_>>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
    parts: &crate::Parts,
) -> Result<()> {
    let root = body.document().root_element();
    let layers = design::styles::Styles::new(root, styles);
    let catalog = design::catalog::Catalog::read(body, styles, &layers)?;
    model.set_slide_design(catalog.design.clone())?;
    let mut loader = objects::Loader {
        fonts: text::Fonts::new(root, styles),
        pictures: picture::Reader::new(parts, root, styles)?,
        targets: text::internal_targets(body),
        styles: graphic_styles(root, styles),
    };
    let mut inherited = actions::Inherited::new(root, styles);
    let mut frames = Vec::new();
    let global_layers = styles
        .into_iter()
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((OFFICE, "master-styles")))
        .flat_map(|n| n.children())
        .find(|n| n.has_tag_name((DRAW, "layer-set")));
    for page in units(body, DocumentApp::Show)
        .take(range.end)
        .skip(range.start)
    {
        let slide = model.begin_slide()?;
        model.set_page_design(slide, catalog.page(page, &layers)?)?;
        let layers = page
            .children()
            .find(|n| n.has_tag_name((DRAW, "layer-set")))
            .or(global_layers);
        loader.page(page, layers, model, remaining, &mut frames)?;
        inherited.report(page, slide, &loader.targets, parts, model, remaining)?;
    }
    design::read(body, styles, model, range.start, &frames, &layers, &catalog)?;
    Ok(())
}

fn insert(body: Node<'_, '_>, bounds: Bounds, value: &str, edits: &mut Edits) -> Result<()> {
    let mut pages = units(body, DocumentApp::Show);
    let page = pages.next().ok_or(Error::Unrepresentable)?;
    if pages.next().is_some()
        || page
            .children()
            .any(|n| n.tag_name().namespace() == Some(DRAW) && !n.has_tag_name((DRAW, "layer-set")))
    {
        return Err(Error::Unrepresentable);
    }
    let frame = text_frame(bounds, value, r#" draw:name="TextBox 1""#)?;
    append(page, frame, edits)
}

fn text_frame(bounds: Bounds, value: &str, attrs: &str) -> Result<String> {
    let (x, y, width, height) = bounds;
    let mut body = String::new();
    for line in value.split('\n') {
        let paragraph = text::paragraph(line)?;
        if paragraph.len() > MAX_EXPANDED_BYTES - body.len() {
            return Err(Error::Limit);
        }
        body.push_str(&paragraph);
    }
    Ok(format!(
        r#"<draw:frame xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{attrs}
svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}"><draw:text-box>{}</draw:text-box></draw:frame>"#,
        cm(x.into()),
        cm(y.into()),
        cm(width.into()),
        cm(height.into()),
        body,
    ))
}

fn append(page: Node<'_, '_>, frame: String, edits: &mut Edits) -> Result<()> {
    let tail = page.children().find(|n| {
        n.tag_name().namespace() == Some(ANIM)
            || n.has_tag_name((PRESENTATION, "animations"))
            || n.has_tag_name((PRESENTATION, "notes"))
            || n.has_tag_name((OFFICE, "annotation"))
    });
    if let Some(tail) = tail {
        let start = tail.range().start;
        edits.replace(start..start, frame);
    } else {
        edits.append(page, frame)?;
    }
    Ok(())
}

fn editable_paragraph<'a, 'i>(container: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut children = container.children().filter(Node::is_element);
    match children.next() {
        Some(p) if paragraph(p) && children.next().is_none() && text::editable(p) => Ok(Some(p)),
        None => Ok(None),
        _ => Err(Error::Unrepresentable),
    }
}

fn update(
    frame: Node<'_, '_>,
    container: Node<'_, '_>,
    old: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    if frame.has_attribute((DRAW, "copy-of"))
        || container.has_attribute((DRAW, "chain-next-name"))
        || alternative(frame, container).is_some()
    {
        return Err(Error::Unrepresentable);
    }
    if matches!(
        frame.attribute((PRESENTATION, "placeholder")),
        Some("1" | "true")
    ) {
        if design::placeholder(frame).is_none() {
            return Err(Error::Unrepresentable);
        }
        super::word::properties::attributes(
            frame,
            PRESENTATION,
            "presentation",
            &[("placeholder", Some("false"))],
            edits,
        )?;
    }
    if let Some(paragraphs) = animation::anchored_paragraphs(container)? {
        if let [p] = paragraphs.as_slice()
            && text::editable(*p)
        {
            if text::read(*p, MAX_EXPANDED_BYTES)? != old {
                return Err(Error::Unrepresentable);
            }
            return text::set(*p, value, edits);
        }
        if old.contains('\n') && design::editable(container) {
            // The design pass rewrites the physical paragraphs with their original anchor IDs.
            let mut source = old;
            for (i, p) in paragraphs.into_iter().enumerate() {
                if i != 0 {
                    source = source.strip_prefix('\n').ok_or(Error::Unrepresentable)?;
                }
                let prior = text::read(p, MAX_EXPANDED_BYTES)?;
                source = source
                    .strip_prefix(prior.as_str())
                    .ok_or(Error::Unrepresentable)?;
            }
            return if source.is_empty() {
                Ok(())
            } else {
                Err(Error::Unrepresentable)
            };
        }
        let mut original = old.split('\n');
        let mut updated = value.split('\n');
        for p in paragraphs {
            let from = original.next().ok_or(Error::Unrepresentable)?;
            let to = updated.next().ok_or(Error::Unrepresentable)?;
            if text::read(p, MAX_EXPANDED_BYTES)? != from {
                return Err(Error::Unrepresentable);
            }
            if from != to {
                text::set(p, to, edits)?;
            }
        }
        if original.next().is_some() || updated.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        return Ok(());
    }
    match editable_paragraph(container) {
        Ok(Some(p)) if text::read(p, MAX_EXPANDED_BYTES)? == old => text::set(p, value, edits),
        Ok(None) if old.is_empty() => edits.append(container, text::paragraph(value)?),
        Err(Error::Unrepresentable) if design::editable(container) => {
            let mut source = String::new();
            for (i, p) in design::paragraphs(container).into_iter().enumerate() {
                if i != 0 {
                    source.push('\n');
                }
                source.push_str(&text::read(p, MAX_EXPANDED_BYTES)?);
            }
            if source != old {
                return Err(Error::Unrepresentable);
            }
            edits.set_inner(container, text::paragraph(value)?)
        }
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
) -> Result<()> {
    if before.slides() == after.slides()
        && before.order().is_empty()
        && let [id] = after.order()
    {
        let (geometry, value) = textbox(after, *id)?;
        return insert(body, geometry, value, edits);
    }
    let mut ids = before.order();
    let (source_order, removed) = order::by_source(before, after)?;
    let mut pending = source_order.as_ref();
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut anchors = (ids != pending)
        .then(|| anchors::References::read(body))
        .transpose()?;
    for (index, page) in units(body, DocumentApp::Show).enumerate() {
        let frames: Vec<_> = boxes(page).collect();
        let order = order::page(frames.len(), &mut ids, &mut pending, before, after)?;
        if removed.contains(&index) {
            continue;
        }
        write_boxes(page, &frames, &order, &mut anchors, &mut remaining, edits)?;
    }
    if !ids.is_empty() || !pending.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn write_boxes(
    page: Node<'_, '_>,
    frames: &[(Node<'_, '_>, Node<'_, '_>)],
    order: &order::Page<'_>,
    anchors: &mut Option<anchors::References>,
    remaining: &mut usize,
    edits: &mut Edits,
) -> Result<()> {
    let z = if order.structural {
        anchors
            .as_ref()
            .ok_or(Error::Unrepresentable)?
            .check(page, frames, order)?
    } else {
        Vec::new()
    };
    order.write(frames, edits, remaining, |slot, item, patch| {
        let (frame, container) = frames[item.source];
        if item.copy {
            anchors
                .as_mut()
                .ok_or(Error::Unrepresentable)?
                .copy(frame, patch)?;
        }
        if !z.is_empty() && z[slot] != z[item.source] {
            let attr = frame
                .attribute_node((DRAW, "z-index"))
                .ok_or(Error::Unrepresentable)?;
            patch.replace(attr.range_value(), z[slot].to_string());
        }
        if item.old != item.value {
            update(frame, container, item.old, item.value, patch)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    #[test]
    fn physical_units_and_signed_decimal_lengths_round_once() -> Result<()> {
        for unit in ["1in", "2.54cm", "25.4mm", "72.pt", "6pc", "96px"] {
            assert_eq!(emu(unit)?, 914400);
        }
        assert_eq!(emu("-.5in")?, -457200);
        assert_eq!(emu("-.000125mm")?, -5);
        assert_eq!(emu("-.00012499999999999999999999999999999999999mm")?, -4);
        for value in [i128::from(i64::MIN), -1, 0, 1, 2, 635, i128::from(u64::MAX)] {
            assert_eq!(emu(&cm(value))?, value);
        }
        for raw in ["", "cm", "-.pt", "1.4.5px", "1 cm", "1e2mm", "1%", "1em"] {
            assert_eq!(emu(raw), Err(Error::InvalidXml));
        }
        Ok(())
    }

    #[test]
    fn the_first_frame_precedes_animations_notes_and_annotations() -> Result<()> {
        for tail in ["", "<anim:par/>", "<p:notes/>", "<o:annotation/>"] {
            let page = if tail.is_empty() {
                blank().to_owned()
            } else {
                format!(r#"<draw:page draw:master-page-name="Default">{tail}</draw:page>"#)
            };
            let source = format!(
                r#"<o:presentation xmlns:o="{OFFICE}" xmlns:draw="{DRAW}" xmlns:svg="urn:1"
xmlns:p="{PRESENTATION}" xmlns:anim="{ANIM}" xmlns:text="urn:2">{page}</o:presentation>"#
            );
            let doc = parse(&source)?;
            let mut after = Model::default();
            let value = " 初版往返校验文本\t<&>\n ";
            let id = after.insert(Object::Drawing(Drawing {
                left_emu: -1,
                top_emu: 2,
                width_emu: 914401,
                height_emu: 381001,
                shape: Shape::TextBox(value.into()),
            }))?;
            let mut edits = Edits::default();
            write(doc.root_element(), &Model::default(), &after, &mut edits)?;
            let output = edits.apply(&source)?;
            let reopened = parse(&output)?;
            let body = reopened.root_element();
            let (frame, _) = units(body, DocumentApp::Show)
                .flat_map(boxes)
                .next()
                .unwrap();
            assert_eq!(frame.attribute((DRAW, "name")), Some("TextBox 1"));
            assert_eq!(
                frame.next_sibling_element().map(|n| &output[n.range()]),
                (!tail.is_empty()).then_some(tail)
            );
            let mut result = Model::default();
            crate::odf::read_all(body, DocumentApp::Show, &mut result)?;
            assert_eq!(result.order().len(), 1);
            assert_eq!(result.object(result.order()[0])?, after.object(id)?);
        }
        Ok(())
    }

    #[test]
    fn editing_the_second_page_preserves_geometry_styles_notes_and_extensions() -> Result<()> {
        let source = format!(
            r#"<o:document-content xmlns:o="{OFFICE}" o:version="1.4" xmlns:style="{STYLE}">
<o:automatic-styles><style:style style:name="s1" style:family="text"/></o:automatic-styles>
<o:body><o:presentation xmlns:d="{DRAW}" xmlns:t="{TEXT}" xmlns:s="{SVG}"
xmlns:p="{PRESENTATION}" xmlns:u="urn:1">
<d:page d:master-page-name="Default">
<d:frame s:width="1cm" s:height="1mm"><d:text-box><t:p u:k="2">1</t:p><t:p>2</t:p></d:text-box></d:frame>
<p:notes><d:frame s:width="2cm" s:height="1cm"><d:text-box><t:p>3</t:p></d:text-box></d:frame></p:notes>
</d:page>
<d:page d:master-page-name="Default">
<d:frame s:x="-.5in" s:y="12pt" s:width="6pc" s:height="96px" u:id="1">
<d:text-box><t:p><t:span t:style-name="s1">初版往返校验文本</t:span></t:p></d:text-box><u:data/>
</d:frame></d:page></o:presentation></o:body></o:document-content>"#
        );
        let xml = parse(&source)?;
        let body = crate::odf::body(xml.root_element(), DocumentApp::Show)?;
        let mut model = Model::default();
        let mut parts = crate::odf::blank(DocumentApp::Show, crate::OdfVersion::V1_4)?;
        parts.set(CONTENT, source.clone())?;
        let mut remaining = MAX_EXPANDED_BYTES;
        crate::odf::read_range(
            &parts,
            DocumentApp::Show,
            0..usize::MAX,
            &mut model,
            &mut remaining,
        )?;
        assert_eq!(model.order().len(), 2);
        assert_eq!(
            model.capability(model.order()[0])?,
            eoc_model::Capability::Preserve
        );
        let id = model.order()[1];
        assert_eq!(model.capability(id)?, eoc_model::Capability::Editable);
        assert_eq!(
            textbox(&model, model.order()[0])?,
            ((0, 0, 360000, 36000), "1\n2")
        );
        assert_eq!(
            textbox(&model, id)?,
            ((-457200, 152400, 914400, 914400), "初版往返校验文本")
        );
        let doc = eoc_model::Document::new(model)?;
        let base = doc.snapshot()?;
        let next = doc.edit(base.version(), |draft| {
            let Object::Drawing(mut shape) = draft.model().object(id)?.clone() else {
                unreachable!()
            };
            shape.shape = Shape::TextBox("修订后往返校验文本".into());
            draft.replace(id, Object::Drawing(shape))
        })?;
        let mut edits = Edits::default();
        write(body, base.model(), next.model(), &mut edits)?;
        let output = edits.apply(&source)?;
        assert_eq!(
            output,
            source.replace("初版往返校验文本", "修订后往返校验文本")
        );
        let mut reopened = Model::default();
        parts.set(CONTENT, output)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        crate::odf::read_range(
            &parts,
            DocumentApp::Show,
            0..usize::MAX,
            &mut reopened,
            &mut remaining,
        )?;
        assert_eq!(
            reopened.object(reopened.order()[1])?,
            next.model().object(id)?
        );
        Ok(())
    }

    #[test]
    fn a_missing_span_style_stays_bound_to_the_unedited_frame() -> Result<()> {
        let mut parts = crate::odf::blank(DocumentApp::Show, crate::OdfVersion::V1_4)?;
        let missing = r#"<draw:frame svg:width="1cm" svg:height="1cm"><draw:text-box><text:p><text:span text:style-name="s1">1</text:span></text:p></draw:text-box></draw:frame>"#;
        let page = format!(
            r#"<draw:page draw:master-page-name="Default">{missing}<draw:frame svg:x="2cm" svg:width="1cm" svg:height="1cm"><draw:text-box><text:p>2</text:p></draw:text-box></draw:frame></draw:page>"#
        );
        parts.set(CONTENT, parts.text(CONTENT)?.replace(blank(), &page))?;
        let (package, doc) = crate::Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let [a, b] = state.model().order()[..] else {
            unreachable!()
        };
        assert_eq!(
            state.model().capability(a)?,
            eoc_model::Capability::Preserve
        );
        let change = |id| {
            doc.edit(state.version(), |tx| {
                let Object::Drawing(mut shape) = tx.model().object(id)?.clone() else {
                    unreachable!()
                };
                shape.shape = Shape::TextBox("3".into());
                tx.replace(id, Object::Drawing(shape))
            })
        };
        assert!(change(a).is_err());
        let bytes = package.encode(&change(b)?)?;
        assert!(crate::Parts::read(&bytes)?.text(CONTENT)?.contains(missing));
        let (_, doc) = crate::Package::open(&bytes)?;
        let saved = doc.snapshot()?;
        let [a, b] = saved.model().order()[..] else {
            unreachable!()
        };
        assert_eq!(
            saved.model().capability(a)?,
            eoc_model::Capability::Preserve
        );
        assert_eq!(textbox(saved.model(), a)?.1, "1");
        assert_eq!(textbox(saved.model(), b)?.1, "3");
        Ok(())
    }

    #[test]
    fn uncertain_geometry_or_competing_representations_are_rejected() -> Result<()> {
        for (attrs, error) in [
            (r#"s:height="1pt""#, Error::Unsupported),
            (
                r#"s:width="2pt" s:height="1pt" d:transform="rotate(1)""#,
                Error::Unsupported,
            ),
            (r#"s:width="-2pt" s:height="1pt""#, Error::InvalidXml),
        ] {
            let input = format!(r#"<d:frame xmlns:d="{DRAW}" xmlns:s="{SVG}" {attrs}/>"#);
            assert_eq!(geometry(parse(&input)?.root_element()), Err(error));
        }
        for (body, extra) in [
            ("<t:p>1</t:p><t:p>2</t:p>", ""),
            ("<t:p>1</t:p>", "<d:image/>"),
            ("<t:p>1</t:p>", "<d:text-box/>"),
        ] {
            let input = format!(
                r#"<d:frame xmlns:d="{DRAW}" xmlns:t="{TEXT}"><d:text-box>{body}</d:text-box>{extra}</d:frame>"#
            );
            let xml = parse(&input)?;
            let frame = xml.root_element();
            let container = frame.first_element_child().unwrap();
            let mut edits = Edits::default();
            assert_eq!(
                update(frame, container, "1", "2", &mut edits),
                Err(Error::Unrepresentable)
            );
            assert_eq!(edits.apply(&input)?, input);
        }
        Ok(())
    }

    #[test]
    fn selected_pages_resolve_layers_inherited_locks_links_and_font_offsets() -> Result<()> {
        use super::super::{STYLES, XLINK};
        use DiagnosticKind::{
            BrokenLink, MissingFont, ProtectedRegion, UnresolvedDependency, UnsupportedObject,
        };
        let mut parts = crate::odf::blank(DocumentApp::Show, crate::OdfVersion::V1_4)?;
        let common = r#"<office:styles>
<style:style style:family="graphic" style:name="g1"><style:graphic-properties style:protect="content size"/></style:style>
<style:style style:family="graphic" style:name="cycle" style:parent-style-name="cycle"/>
<style:style style:family="text" style:name="t1"><style:text-properties
xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" f:font-family="Arial"/></style:style>
</office:styles><office:automatic-styles>"#;
        let global = format!(
            r#"<office:master-styles><d:layer-set xmlns:d="{DRAW}"><d:layer d:name="1" d:protected="true"/></d:layer-set>"#
        );
        let styles = parts
            .text(STYLES)?
            .replace("<office:automatic-styles>", common)
            .replace("<office:master-styles>", &global);
        parts.set(STYLES, styles)?;
        let auto = format!(
            r#"<office:automatic-styles xmlns:s="{STYLE}">
<s:style s:family="graphic" s:name="g2" s:parent-style-name="g1"/>
<s:style s:family="graphic" s:name="g3" s:parent-style-name="g1"><s:graphic-properties s:protect="none"/></s:style>
</office:automatic-styles><office:body>"#
        );
        let frame = |attrs: &str, body: &str| {
            format!(
                r#"<draw:frame {attrs} svg:width="1cm" svg:height="2cm"><draw:text-box>{body}</draw:text-box></draw:frame>"#
            )
        };
        let first = frame(
            r#"draw:style-name="g3" draw:layer="1""#,
            "<text:p>初版往返校验文本</text:p>",
        );
        let missing = r##"<text:a x:href="#0">1</text:a>"##;
        let links = format!(
            r##"<text:p>{missing}<text:a x:href="#3">2</text:a><text:a x:href="https://example.invalid/">3</text:a></text:p>"##
        );
        let locked = frame(r#"draw:style-name="g2""#, &links);
        let layered = frame(
            r#"draw:layer="1""#,
            r#"<text:p>初版往返校验文本</text:p><text:p><text:span text:style-name="t1">1</text:span></text:p>"#,
        );
        let cycle = frame(r#"draw:style-name="cycle""#, "<text:p>4</text:p>");
        let rect = r#"<draw:custom-shape svg:width="1cm" svg:height="1cm"/>"#;
        let pages = format!(
            r#"<draw:page draw:name="3" draw:master-page-name="Default">
<draw:layer-set><draw:layer draw:name="1" draw:protected="false"/></draw:layer-set>{first}</draw:page>
<draw:page xmlns:x="{XLINK}" draw:name="2" draw:master-page-name="Default">{locked}{layered}{cycle}{rect}</draw:page>"#
        );
        let source = parts
            .text(CONTENT)?
            .replace("<office:body>", &auto)
            .replace(blank(), &pages);
        parts.set(CONTENT, source.clone())?;
        let (mut package, document) = crate::Package::open_first_bytes(&parts.encode()?, 1)?;
        let initial = document.snapshot()?;
        assert_eq!(initial.model().order().len(), 1);
        assert!(
            initial
                .model()
                .diagnostics()
                .all(|d| d.kind == DiagnosticKind::Loading)
        );
        let batch = package.prepare_load(1)?.unwrap();
        package.publish_load(&document, batch)?;
        let loaded = document.snapshot()?;
        let model = loaded.model();
        let ids = model.order();
        assert_eq!(ids.len(), 4);
        assert_eq!(textbox(model, ids[1])?.1, "123");
        assert_eq!(textbox(model, ids[2])?.1, "初版往返校验文本\n1");
        assert_eq!(model.diagnostics().count(), 8);
        for id in [ids[1], ids[2]] {
            assert!(
                model
                    .diagnostics()
                    .any(|d| d.kind == UnsupportedObject && d.location.object() == Some(id))
            );
        }
        for (kind, fragment, object) in [
            (ProtectedRegion, locked.as_str(), Some(ids[1])),
            (BrokenLink, missing, Some(ids[1])),
            (
                DiagnosticKind::ExternalReference,
                r#"<text:a x:href="https://example.invalid/">3</text:a>"#,
                Some(ids[1]),
            ),
            (ProtectedRegion, layered.as_str(), Some(ids[2])),
            (UnresolvedDependency, cycle.as_str(), Some(ids[3])),
            (UnsupportedObject, rect, None),
        ] {
            let start = source.find(fragment).unwrap();
            let location = Location::Source {
                part: CONTENT.into(),
                bytes: start..start + fragment.len(),
                object,
            };
            assert!(
                model
                    .diagnostics()
                    .any(|d| d.kind == kind && d.location == location)
            );
        }
        let offset = "初版往返校验文本\n".len();
        let font = Location::Text {
            object: ids[2],
            bytes: offset..offset + 1,
            family: "Arial".into(),
        };
        assert!(
            loaded
                .diagnostics(&BTreeMap::new())?
                .iter()
                .any(|d| { d.kind == MissingFont && d.location == font })
        );
        Ok(())
    }
}
