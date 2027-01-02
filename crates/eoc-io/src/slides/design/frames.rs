use super::*;
use crate::Bounds;

pub(in crate::slides) fn layout_bounds(
    book: &Opc<'_>,
    path: &str,
    tree: Node<'_, '_>,
) -> Result<BTreeMap<u32, Bounds>> {
    let p = book.class.presentation();
    let mut positions = BTreeMap::new();
    let mut missing = Vec::new();
    for shape in xml::children(tree).filter(|n| n.has_tag_name((p, "sp"))) {
        let Some(key) = placeholder(shape, p, None)? else {
            continue;
        };
        let index = key.index.ok_or(Error::InvalidPackage)?;
        if let Some(rect) = super::super::bounds(shape, book.class)? {
            if positions.insert(index, rect).is_some() {
                return Err(Error::InvalidPackage);
            }
        } else {
            missing.push((index, key.kind.master_kind()));
        }
    }
    if !missing.is_empty()
        && let Some(master) = book.single_related(path, "slideMaster")?
    {
        let doc = parse(book.xml(&master)?)?;
        let root = super::tree(&doc, p, "sldMaster")?;
        let mut bounds = BTreeMap::new();
        for shape in xml::children(root).filter(|n| n.has_tag_name((p, "sp"))) {
            let Some(key) = placeholder(shape, p, None)? else {
                continue;
            };
            let rect = if child(shape, p, "spPr")?.is_some() {
                super::super::bounds(shape, book.class)?
            } else {
                None
            };
            if bounds.insert(key.kind, rect).is_some() {
                bounds.insert(key.kind, None);
            }
        }
        for (index, kind) in missing {
            if let Some(&Some(rect)) = bounds.get(&kind)
                && positions.insert(index, rect).is_some()
            {
                return Err(Error::InvalidPackage);
            }
        }
    }
    Ok(positions)
}

pub(super) fn local_fill(
    reader: &mut decode::Decoder,
    shape: Node<'_, '_>,
    props: Node<'_, '_>,
    has_placeholder: bool,
) -> Result<Option<SlidePaint>> {
    let a = reader.class.drawing();
    let inherited =
        has_placeholder || child(shape, reader.class.presentation(), "style")?.is_some();
    if (inherited && child(props, a, "noFill")?.is_some())
        || child(props, a, "solidFill")?
            .map(|fill| child(fill, a, "schemeClr"))
            .transpose()?
            .flatten()
            // A changed theme color is resolved with the shape's look.
            .is_some_and(|color| color.first_element_child().is_none())
    {
        return reader.paint(props);
    }
    Ok(None)
}

pub(super) fn frame_node(rect: SlideRect) -> Result<String> {
    let (x, y, cx, cy) = bounds(rect)?;
    Ok(format!(
        r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#
    ))
}

fn bounds(rect: SlideRect) -> Result<Bounds> {
    let result = (rect.left_emu, rect.top_emu, rect.width_emu, rect.height_emu);
    if !super::super::valid_bounds(result) {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}

fn detach_frame(node: Node<'_, '_>, a: &str, edits: &mut Edits) -> Result<()> {
    if node.attributes().len() != 0
        || !node.children().all(|n| {
            if n.is_text() {
                return n.text().is_some_and(|s| s.trim().is_empty());
            }
            let keys = if n.has_tag_name((a, "off")) {
                ["x", "y"]
            } else if n.has_tag_name((a, "ext")) {
                ["cx", "cy"]
            } else {
                return false;
            };
            n.attributes()
                .all(|v| v.namespace().is_none() && keys.contains(&v.name()))
                && n.children().next().is_none()
        })
    {
        return Err(Error::Unrepresentable);
    }
    edits.replace(node.range(), String::new());
    Ok(())
}

pub(super) fn property(
    shape: Node<'_, '_>,
    key: Placeholder,
    old: &SlideLayer,
    new: &SlideLayer,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    let a = class.drawing();
    if old.placeholder_hidden.get(&key) != new.placeholder_hidden.get(&key) {
        let props = required(required(shape, p, "nvSpPr")?, p, "cNvPr")?;
        if let Some(&hidden) = new.placeholder_hidden.get(&key) {
            set_attribute(props, "hidden", if hidden { "1" } else { "0" }, edits)?;
        } else if let Some(attr) = xml::unqualified(props, "hidden") {
            edits.replace(attr.range(), String::new());
        }
    }
    if key.kind.is_slide_field()
        && old.placeholders[&key].levels.get(&0) != new.placeholders[&key].levels.get(&0)
        && let Some(body) = child(shape, p, "txBody")?
        && xml::children(body)
            .filter(|n| n.has_tag_name((a, "p")))
            .any(|n| {
                n.descendants()
                    .any(|c| c.has_tag_name((a, "pPr")) || c.has_tag_name((a, "rPr")))
            })
    {
        return Err(Error::Unrepresentable);
    }
    let prior = old.placeholder_frames.get(&key);
    let placed = new.placeholder_frames.get(&key);
    if prior != placed {
        if let Some(&rect) = placed {
            super::super::place(shape, class, bounds(rect)?, edits)?;
        } else {
            detach_frame(required(required(shape, p, "spPr")?, a, "xfrm")?, a, edits)?;
        }
    }
    let (before, after) = (
        old.placeholder_text.get(&key),
        new.placeholder_text.get(&key),
    );
    if before != after {
        let body = required(shape, p, "txBody")?;
        let paragraphs = xml::children(body)
            .filter(|n| n.has_tag_name((a, "p")))
            .collect::<Vec<_>>();
        let [paragraph] = paragraphs.as_slice() else {
            return Err(Error::Unrepresentable);
        };
        let runs = xml::children(*paragraph)
            .filter(|n| n.has_tag_name((a, "r")) || n.has_tag_name((a, "fld")))
            .collect::<Vec<_>>();
        let Some(value) = after else {
            return Err(Error::Unrepresentable);
        };
        if value.contains(['\r', '\n']) || child(*paragraph, a, "br")?.is_some() {
            return Err(Error::Unrepresentable);
        }
        let content = escape(value)?;
        match runs.as_slice() {
            [run] => {
                if let Some(t) = child(*run, a, "t")? {
                    if t.children().any(|n| !n.is_text()) {
                        return Err(Error::Unrepresentable);
                    }
                    if let (Some(first), Some(last)) = (t.first_child(), t.last_child()) {
                        edits.replace(first.range().start..last.range().end, content);
                    } else if !content.is_empty() {
                        edits.append(t, content)?;
                    }
                } else {
                    edits.append(*run, format!(r#"<a:t xmlns:a="{a}">{content}</a:t>"#))?;
                }
            }
            [] if before.is_none() => {
                patch::insert(
                    *paragraph,
                    "r",
                    class,
                    format!(r#"<a:r xmlns:a="{a}"><a:t>{content}</a:t></a:r>"#),
                    edits,
                )?;
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    Ok(())
}

pub(super) fn local(
    decoder: &mut decode::Decoder,
    shape: Node<'_, '_>,
    model: &Model,
    id: ObjectId,
    desired: &BoxDesign,
    edits: &mut Edits,
) -> Result<()> {
    let class = decoder.class;
    let props = required(shape, class.presentation(), "spPr")?;
    let a = class.drawing();
    let xfrm = child(props, a, "xfrm")?;
    if desired.inherit_frame || desired.frameless {
        if let Some(xfrm) = xfrm {
            detach_frame(xfrm, a, edits)?;
        }
    } else if xfrm.is_none() {
        let Object::Drawing(drawing) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        super::super::place(shape, class, bounds(SlideRect::from(drawing))?, edits)?;
    }
    let has_placeholder = desired.placeholder.is_some();
    if !has_placeholder
        && matches!(desired.properties.fill, Some(SlidePaint::None))
        && child(shape, class.presentation(), "style")?.is_none()
    {
        return Err(Error::Unrepresentable);
    }
    let previous = local_fill(
        decoder,
        shape,
        props,
        has_placeholder || desired.properties.fill.is_some(),
    )?;
    // Without its own noFill the shape would take the fill of its style again.
    let removed = !has_placeholder
        && matches!(previous, Some(SlidePaint::None))
        && desired.properties.fill.is_none()
        && model.drawing_style(id)?.is_none_or(|s| s.fill.is_none());
    if desired.properties.fill != previous && !removed {
        if matches!(desired.properties.fill, Some(SlidePaint::Fill(_)))
            || desired.properties.fill.is_some()
                && model.drawing_style(id)?.is_some_and(|s| s.fill.is_some())
        {
            return Err(Error::Unrepresentable);
        }
        let tag = |fill: Option<&SlidePaint>| -> Result<String> {
            Ok(fill
                .map(|fill| encode::paint(fill, class))
                .transpose()?
                .unwrap_or_default())
        };
        patch::children(
            props,
            &tag(previous.as_ref())?,
            &tag(desired.properties.fill.as_ref())?,
            class,
            edits,
        )?;
    }
    Ok(())
}

fn overlay(parent: &mut BoxParagraph, mut direct: BoxParagraph) {
    if direct.theme_font.is_some() || direct.format.font_family.is_some() {
        parent.theme_font = direct.theme_font;
        parent.format.font_family = None;
    }
    if direct.theme_color.is_some() || direct.format.color_rgb.is_some() {
        parent.theme_color = direct.theme_color;
        parent.format.color_rgb = None;
    }
    if direct.east_asian.is_some() {
        parent.east_asian = direct.east_asian;
    }
    if direct.complex.is_some() {
        parent.complex = direct.complex;
    }
    parent.format.overlay(&direct.format);
    parent.alignment = direct.alignment.or(parent.alignment);
    parent.level = direct.level.or(parent.level);
    if direct.flow.before.is_some() {
        parent.flow.before_lines = None;
    }
    if direct.flow.before_lines.is_some() {
        parent.flow.before = None;
    }
    if direct.flow.after.is_some() {
        parent.flow.after_lines = None;
    }
    if direct.flow.after_lines.is_some() {
        parent.flow.after = None;
    }
    direct.flow.inherit(&parent.flow);
    parent.flow = direct.flow;
}

pub(super) fn field_format(
    reader: &mut decode::Decoder,
    body: Node<'_, '_>,
    props: &mut BoxProperties,
) -> Result<()> {
    let a = reader.class.drawing();
    let mut paragraphs = xml::children(body).filter(|n| n.has_tag_name((a, "p")));
    let Some(first) = paragraphs.next() else {
        return Ok(());
    };
    if paragraphs.next().is_some() || child(first, a, "br")?.is_some() {
        reader.complete = false;
        return Ok(());
    }
    let mut style = props.levels.get(&0).cloned().unwrap_or_default();
    if let Some(node) = child(first, a, "pPr")? {
        let direct = reader.paragraph(node, 0)?;
        if direct.level.is_some_and(|v| v != 0) {
            reader.complete = false;
            return Ok(());
        }
        overlay(&mut style, direct);
    }
    let mut common = None;
    for run in
        xml::children(first).filter(|n| n.has_tag_name((a, "r")) || n.has_tag_name((a, "fld")))
    {
        let format = child(run, a, "rPr")?
            .map(|n| reader.format(n))
            .transpose()?
            .unwrap_or_default();
        if common.as_ref().is_some_and(|existing| existing != &format) {
            reader.complete = false;
            return Ok(());
        }
        common = Some(format);
    }
    if let Some(run) = common {
        overlay(&mut style, run);
    }
    if style != BoxParagraph::default() {
        props.levels.insert(0, style);
    }
    Ok(())
}
