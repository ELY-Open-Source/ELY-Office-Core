use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Drawing, Model, Object, Shape};
use roxmltree::{Document, Node};

use crate::opc::{Builder, Opc};
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, Error, Parts, Result};

const MIN_OFFSET: i64 = -27_273_042_329_600;
const MAX_EMU: u64 = 27_273_042_316_900;

fn theme(a: &str) -> String {
    let colors = [
        ("dk1", "142F43"),
        ("lt1", "FFFFFF"),
        ("dk2", "1C435E"),
        ("lt2", "EDF4F7"),
        ("accent1", "00756B"),
        ("accent2", "D56442"),
        ("accent3", "204F84"),
        ("accent4", "765CBA"),
        ("accent5", "D1A629"),
        ("accent6", "638E2F"),
        ("hlink", "155CAD"),
        ("folHlink", "68478A"),
    ]
    .map(|(key, color)| format!(r#"<a:{key}><a:srgbClr val="{color}"/></a:{key}>"#))
    .concat();
    let fonts = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let lines = [6350, 12700, 19050]
        .map(|width| format!(r#"<a:ln w="{width}">{fill}</a:ln>"#))
        .concat();
    let fills = fill.repeat(3);
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    format!(
        r#"<a:theme xmlns:a="{a}" name="EOC"><a:themeElements>
<a:clrScheme name="EOC">{colors}</a:clrScheme>
<a:fontScheme name="EOC"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme>
<a:fmtScheme name="EOC"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst>
<a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme>
</a:themeElements></a:theme>"#
    )
}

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
    let tree = r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree>"#;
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
<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3"
accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>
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
    let mut children = node.children().filter(|c| c.has_tag_name((ns, name)));
    let first = children.next();
    if children.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

fn required<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    child(node, ns, name)?.ok_or(Error::InvalidXml)
}

fn paths(book: &Opc<'_>) -> Result<Vec<String>> {
    let xml = parse(book.xml(book.main)?)?;
    let p = book.class.presentation();
    let root = xml.root_element();
    let mut paths = Vec::new();
    let Some(list) = child(root, p, "sldIdLst")? else {
        return Ok(paths);
    };
    let mut ids = BTreeSet::new();
    for slide in list.children().filter(|n| n.has_tag_name((p, "sldId"))) {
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

fn layout_bounds(layout: Node<'_, '_>, class: Conformance) -> Result<BTreeMap<u32, Bounds>> {
    let p = class.presentation();
    let mut positions = BTreeMap::new();
    for shape in layout.children().filter(|n| n.has_tag_name((p, "sp"))) {
        if let Some(index) = placeholder(shape, p)?
            && let Some(position) = bounds(shape, class)?
            && positions.insert(index, position).is_some()
        {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(positions)
}

fn text(body: Node<'_, '_>, a: &str) -> Result<String> {
    let mut value = String::new();
    let mut paragraphs = body
        .children()
        .filter(|n| n.has_tag_name((a, "p")))
        .peekable();
    if paragraphs.peek().is_none() {
        return Err(Error::InvalidXml);
    }
    for (i, paragraph) in paragraphs.enumerate() {
        if i != 0 {
            value.push('\n');
        }
        for item in paragraph.children().filter(Node::is_element) {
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
            for part in content.children().filter(Node::is_text) {
                value.push_str(part.text().ok_or(Error::InvalidXml)?);
            }
        }
    }
    Ok(value)
}

pub(crate) fn read(
    book: &Opc<'_>,
    range: std::ops::Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let p = book.class.presentation();
    let paths = paths(book)?;
    let total = paths.len();
    let mut layouts = BTreeMap::new();
    let mut masters = BTreeSet::new();
    for path in paths.into_iter().take(range.end).skip(range.start) {
        let xml = parse(book.xml(&path)?)?;
        let slide = tree(&xml, p, "sld")?;
        book.load_images(&path, xml.root_element())?;
        let layout_path = book.single_related(&path, "slideLayout")?;
        if let Some(layout) = &layout_path
            && !layouts.contains_key(layout)
        {
            let xml = parse(book.xml(layout)?)?;
            let root = tree(&xml, p, "sldLayout")?;
            book.load_images(layout, xml.root_element())?;
            if let Some(master) = book.single_related(layout, "slideMaster")?
                && masters.insert(master.clone())
            {
                let xml = parse(book.xml(&master)?)?;
                tree(&xml, p, "sldMaster")?;
                book.load_images(&master, xml.root_element())?;
                book.load_theme(&master)?;
            }
            layouts.insert(layout.clone(), layout_bounds(root, book.class)?);
        }
        for shape in slide.children().filter(|n| n.has_tag_name((p, "sp"))) {
            let Some(body) = child(shape, p, "txBody")? else {
                continue;
            };
            let (left_emu, top_emu, width_emu, height_emu) = match bounds(shape, book.class)? {
                Some(position) => position,
                None => {
                    let index = placeholder(shape, p)?.ok_or(Error::Unsupported)?;
                    layout_path
                        .as_ref()
                        .and_then(|path| layouts.get(path))
                        .and_then(|map| map.get(&index))
                        .copied()
                        .ok_or(Error::Unsupported)?
                }
            };
            let value = text(body, book.class.drawing())?;
            *remaining = remaining
                .checked_sub(value.len() + size_of::<Object>())
                .ok_or(Error::Limit)?;
            model.insert(Object::Drawing(Drawing {
                left_emu,
                top_emu,
                width_emu,
                height_emu,
                shape: Shape::TextBox(value),
            }))?;
        }
    }
    Ok(total)
}

fn insert(
    slide: Node<'_, '_>,
    class: Conformance,
    position: Bounds,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    let a = class.drawing();
    if !valid_bounds(position)
        || slide.children().filter(Node::is_element).any(|n| {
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
    let (x, y, cx, cy) = position;
    let value = escape(value)?;
    let shape = format!(
        r#"<p:sp xmlns:p="{p}" xmlns:a="{a}">
<p:nvSpPr><p:cNvPr id="{id}" name="TextBox 1"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>
<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>
<p:txBody><a:bodyPr/><a:p><a:r><a:t>{value}</a:t></a:r></a:p></p:txBody></p:sp>"#
    );
    if let Some(ext) = child(slide, p, "extLst")? {
        let start = ext.range().start;
        edits.replace(start..start, shape);
    } else {
        edits.append(slide, shape)?;
    }
    Ok(())
}

fn update(body: Node<'_, '_>, a: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let mut paragraphs = body.children().filter(|n| n.has_tag_name((a, "p")));
    let paragraph = paragraphs.next().ok_or(Error::InvalidXml)?;
    if paragraphs.next().is_some()
        || body.descendants().any(|n| {
            n.has_tag_name((
                "http://schemas.openxmlformats.org/markup-compatibility/2006",
                "AlternateContent",
            ))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let mut runs = paragraph.children().filter(|n| {
        n.is_element() && !n.has_tag_name((a, "pPr")) && !n.has_tag_name((a, "endParaRPr"))
    });
    let value = escape(value)?;
    if let Some(run) = runs.next() {
        if runs.next().is_some() || !run.has_tag_name((a, "r")) {
            return Err(Error::Unrepresentable);
        }
        let target = required(run, a, "t")?;
        if target.children().any(|n| !n.is_text()) {
            return Err(Error::Unrepresentable);
        }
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
    if before.order() != after.order() {
        return Err(Error::Unrepresentable);
    }
    let mut ids = before.order().iter();
    for path in paths {
        let original = book.xml(&path)?;
        let xml = parse(original)?;
        let slide = tree(&xml, p, "sld")?;
        let mut edits = Edits::default();
        let mut changed = false;
        for shape in slide.children().filter(|n| n.has_tag_name((p, "sp"))) {
            let Some(body) = child(shape, p, "txBody")? else {
                continue;
            };
            let id = *ids.next().ok_or(Error::Unrepresentable)?;
            let (old_position, old) = textbox(before, id)?;
            let (position, value) = textbox(after, id)?;
            if position != old_position {
                return Err(Error::Unrepresentable);
            }
            if value != old {
                if text(body, a)? != old {
                    return Err(Error::Unrepresentable);
                }
                update(body, a, value, &mut edits)?;
                changed = true;
            }
        }
        if changed {
            out.set(&path, edits.apply(original)?)?;
        }
    }
    if ids.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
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
        update(doc.root_element(), a, "修订后往返校验文本<&", &mut edits)?;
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
            update(doc.root_element(), a, "初版往返校验文本", &mut edits)?;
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
                update(doc.root_element(), a, "修订后往返校验文本", &mut edits),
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
}
