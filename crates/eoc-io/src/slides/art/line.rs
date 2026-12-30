//! ECMA-376 Part 1 §§20.1.9, 20.1.10.42 and DrawingML presetShapeDefinitions.xml.
use eoc_model::{Drawing, Segment, Shape, VectorPath};
use roxmltree::Node;

use super::{bounds, child, required, valid_bounds};
use crate::opc::picture::set_attribute;
use crate::slides::{MAX_EMU, MIN_OFFSET, place};
use crate::xml::Edits;
use crate::{Bounds, Conformance, Error, Result};

type Endpoints = [[i64; 2]; 2];

fn points(drawing: &Drawing) -> Result<Endpoints> {
    if let Shape::Path(path) = &drawing.shape
        && !path.even_odd
        && let [Segment::Move(start), Segment::Line(end)] = path.segments.as_slice()
        && start != end
        && start
            .iter()
            .chain(end)
            .all(|&n| (MIN_OFFSET..=MAX_EMU as i64).contains(&n))
    {
        return Ok([*start, *end]);
    }
    Err(Error::Unrepresentable)
}

fn drawing(
    (left_emu, top_emu, width_emu, height_emu): Bounds,
    [start, end]: Endpoints,
) -> Option<Drawing> {
    if start == end || !valid_bounds((left_emu, top_emu, width_emu, height_emu)) {
        return None;
    }
    Some(Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape: Shape::Path(VectorPath {
            segments: vec![Segment::Move(start), Segment::Line(end)],
            even_odd: false,
        }),
    })
}

fn preset((mut x, mut y, w, h): Bounds, inverse: bool, thickness: u64) -> Option<Drawing> {
    if w == 0 && h == 0 {
        return None;
    }
    let dx = if w == 0 { (thickness / 2) as i64 } else { 0 };
    let dy = if h == 0 { (thickness / 2) as i64 } else { 0 };
    x = x.checked_sub(dx)?;
    y = y.checked_sub(dy)?;
    let start = [dx, dy + if inverse { h as i64 } else { 0 }];
    let end = [dx + w as i64, dy + if inverse { 0 } else { h as i64 }];
    drawing(
        (
            x,
            y,
            if w == 0 { thickness } else { w },
            if h == 0 { thickness } else { h },
        ),
        [start, end],
    )
}

fn coordinate(value: &str, base: u64, extent: u64) -> Option<i64> {
    let n = value.trim().parse::<i64>().ok()?;
    if !(MIN_OFFSET..=MAX_EMU as i64).contains(&n) || base == 0 || base > MAX_EMU {
        return None;
    }
    let value = i128::from(n) * i128::from(extent);
    let base = i128::from(base);
    let result = (value + value.signum() * (base / 2)) / base;
    i64::try_from(result)
        .ok()
        .filter(|v| (MIN_OFFSET..=MAX_EMU as i64).contains(v))
}

fn single<'a, 'i>(parent: Node<'a, 'i>, ns: &str, tag: &str) -> Option<Node<'a, 'i>> {
    let mut children = parent.children().filter(Node::is_element);
    let node = children.next()?;
    (node.has_tag_name((ns, tag)) && children.next().is_none()).then_some(node)
}

struct Path<'a, 'i> {
    geometry: Node<'a, 'i>,
    nodes: [Node<'a, 'i>; 2],
}

fn custom<'a, 'i>(definition: Node<'a, 'i>, a: &str) -> Option<Path<'a, 'i>> {
    let mut path = None;
    for node in definition.children().filter(Node::is_element) {
        if node.tag_name().namespace() != Some(a) {
            return None;
        }
        match node.tag_name().name() {
            "avLst" | "gdLst" | "ahLst" | "cxnLst" if node.first_element_child().is_none() => {}
            "rect"
                if ["l", "t", "r", "b"]
                    .into_iter()
                    .all(|name| node.attribute(name) == Some(name)) => {}
            "pathLst" if path.is_none() => path = Some(single(node, a, "path")?),
            _ => return None,
        }
    }
    let path = path?;
    if !matches!(path.attribute("stroke"), None | Some("true" | "1"))
        || !matches!(path.attribute("fill"), None | Some("none" | "norm"))
    {
        return None;
    }
    let mut commands = path.children().filter(Node::is_element);
    let m = commands.next()?;
    let l = commands.next()?;
    if !m.has_tag_name((a, "moveTo")) || !l.has_tag_name((a, "lnTo")) || commands.next().is_some() {
        return None;
    }
    let nodes = [single(m, a, "pt")?, single(l, a, "pt")?];
    if nodes.iter().any(|p| p.first_element_child().is_some()) {
        return None;
    }
    Some(Path {
        geometry: path,
        nodes,
    })
}

impl Path<'_, '_> {
    fn read(&self, bounds: Bounds) -> Option<Drawing> {
        let base = |key: &str, default| {
            self.geometry
                .attribute(key)
                .map_or(Some(default), |raw| raw.trim().parse::<u64>().ok())
        };
        let (w, h) = (base("w", bounds.2)?, base("h", bounds.3)?);
        let point = |node: Node<'_, '_>| {
            Some([
                coordinate(node.attribute("x")?, w, bounds.2)?,
                coordinate(node.attribute("y")?, h, bounds.3)?,
            ])
        };
        drawing(bounds, [point(self.nodes[0])?, point(self.nodes[1])?])
    }

    fn patch(&self, (.., w, h): Bounds, endpoints: Endpoints, edits: &mut Edits) -> Result<()> {
        for (key, value) in [("w", w), ("h", h)] {
            set_attribute(self.geometry, key, &value.to_string(), edits)?;
        }
        for (node, [x, y]) in self.nodes.into_iter().zip(endpoints) {
            set_attribute(node, "x", &x.to_string(), edits)?;
            set_attribute(node, "y", &y.to_string(), edits)?;
        }
        Ok(())
    }
}

pub(in crate::slides) fn read(node: Node<'_, '_>, class: Conformance) -> Result<Option<Drawing>> {
    let (p, a) = (class.presentation(), class.drawing());
    if node.has_tag_name((p, "cxnSp")) {
        let Some(nv) = child(node, p, "nvCxnSpPr")? else {
            return Ok(None);
        };
        let Some(links) = child(nv, p, "cNvCxnSpPr")? else {
            return Ok(None);
        };
        if child(links, a, "stCxn")?.is_some() || child(links, a, "endCxn")?.is_some() {
            return Ok(None);
        }
    } else if !node.has_tag_name((p, "sp")) || child(node, p, "txBody")?.is_some() {
        return Ok(None);
    }
    let Some(props) = child(node, p, "spPr")? else {
        return Ok(None);
    };
    let preset_node = child(props, a, "prstGeom")?;
    let definition = child(props, a, "custGeom")?;
    let inverse = match (preset_node, definition) {
        (Some(n), None)
            if n.children().filter(Node::is_element).all(|item| {
                item.has_tag_name((a, "avLst")) && item.first_element_child().is_none()
            }) =>
        {
            match n.attribute("prst") {
                Some("line") => false,
                Some("lineInv") => true,
                _ => return Ok(None),
            }
        }
        (None, Some(n)) => {
            let Some(path) = custom(n, a) else {
                return Ok(None);
            };
            return Ok(bounds(node, class)?
                .filter(|v| v.2 > 0 && v.3 > 0)
                .and_then(|b| path.read(b)));
        }
        _ => return Ok(None),
    };
    let Some(b) = bounds(node, class)? else {
        return Ok(None);
    };
    let width = child(props, a, "ln")?
        .and_then(|n| n.attribute("w"))
        .map(|v| v.trim().parse::<u64>().map_err(|_| Error::InvalidXml))
        .transpose()?
        .unwrap_or(1)
        .max(1);
    Ok(preset(b, inverse, width))
}

fn position(draw: &Drawing) -> Result<Bounds> {
    let pos = (draw.left_emu, draw.top_emu, draw.width_emu, draw.height_emu);
    if !valid_bounds(pos) || pos.2 == 0 || pos.3 == 0 {
        return Err(Error::Unrepresentable);
    }
    Ok(pos)
}

fn geometry(a: &str, (.., w, h): Bounds, [[x1, y1], [x2, y2]]: Endpoints) -> String {
    format!(
        r#"<a:custGeom xmlns:a="{a}"><a:pathLst><a:path w="{w}" h="{h}" fill="none"><a:moveTo><a:pt x="{x1}" y="{y1}"/></a:moveTo><a:lnTo><a:pt x="{x2}" y="{y2}"/></a:lnTo></a:path></a:pathLst></a:custGeom>"#
    )
}

pub(in crate::slides) fn write(draw: &Drawing, class: Conformance, number: u32) -> Result<String> {
    let (p, a) = (class.presentation(), class.drawing());
    let pos = position(draw)?;
    let (x, y, w, h) = pos;
    let path = geometry(a, pos, points(draw)?);
    Ok(format!(
        r#"<p:sp xmlns:p="{p}" xmlns:a="{a}"><p:nvSpPr><p:cNvPr id="{number}" name=""/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm>{path}</p:spPr></p:sp>"#
    ))
}

pub(in crate::slides) fn patch(
    node: Node<'_, '_>,
    draw: &Drawing,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let old = read(node, class)?.ok_or(Error::Unrepresentable)?;
    if &old == draw {
        return Ok(());
    }
    let pos = position(draw)?;
    let ends = points(draw)?;
    let props = required(node, class.presentation(), "spPr")?;
    let a = class.drawing();
    place(node, class, pos, edits)?;
    if let Some(definition) = child(props, a, "custGeom")? {
        let path = custom(definition, a).ok_or(Error::Unrepresentable)?;
        if path
            .read(pos)
            .is_none_or(|expected| expected.shape != draw.shape)
        {
            path.patch(pos, ends, edits)?;
        }
    } else {
        let node = required(props, a, "prstGeom")?;
        let inverse = node.attribute("prst") == Some("lineInv");
        if preset(pos, inverse, 1).is_none_or(|expected| expected.shape != draw.shape) {
            if node
                .attributes()
                .any(|a| a.namespace().is_some() || a.name() != "prst")
                || node.children().any(|n| {
                    if n.is_element() {
                        n.attributes().next().is_some() || n.has_children()
                    } else {
                        !n.is_text() || n.text().is_none_or(|s| !s.trim().is_empty())
                    }
                })
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), geometry(a, pos, ends));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentApp, Package, Parts, xml::parse};
    use eoc_model::{DiagnosticKind, DrawingStyle, Object, Stroke};

    const SLIDE: &str = "ppt/slides/slide1.xml";

    fn sample(class: Conformance, shapes: &str) -> Result<Parts> {
        let mut parts = crate::opc::blank(DocumentApp::Show, class)?;
        let source = parts
            .text(SLIDE)?
            .replace("</p:spTree>", &format!("{shapes}</p:spTree>"));
        parts.set(SLIDE, source)?;
        Ok(parts)
    }

    fn pen() -> Stroke {
        Stroke {
            width_emu: 9_525,
            rgba: [1, 2, 3, 255],
        }
    }

    #[test]
    fn native_custom_lines_keep_endpoints_stroke_and_rotation_across_edits() -> Result<()> {
        for class in [Conformance::Strict, Conformance::Transitional] {
            let cases = [
                drawing((123, 456, 731_000, 9525), [[0, 4762], [731_000, 4762]]).unwrap(),
                drawing((654, 321, 9525, 432_000), [[4762, 432_000], [4762, 0]]).unwrap(),
                drawing((0, 0, 432_000, 733_000), [[410_000, 100], [400, 332_000]]).unwrap(),
            ];
            let style = DrawingStyle {
                angle: 30 * 60_000,
                flip_y: true,
                stroke: Some(pen()),
                ..Default::default()
            };
            let (package, doc) =
                Package::open(&crate::opc::blank(DocumentApp::Show, class)?.encode()?)?;
            let start = doc.snapshot()?;
            let page = start.model().slides()[0];
            let inserted = doc.edit(start.version(), |tx| {
                for line in &cases {
                    let id = tx.insert_on_slide(page, line.clone())?;
                    tx.set_drawing_style(id, style.clone())?;
                }
                Ok(())
            })?;
            let bytes = package.encode(&inserted)?;
            let out = Parts::read(&bytes)?;
            assert_eq!(out.text(SLIDE)?.matches("<a:custGeom").count(), 3);
            let (saved, doc) = Package::open(&bytes)?;
            let opened = doc.snapshot()?;
            let ids = opened.model().order();
            assert_eq!(ids.len(), cases.len());
            for (&id, line) in ids.iter().zip(&cases) {
                assert_eq!(opened.model().object(id)?, &Object::Drawing(line.clone()));
                assert_eq!(opened.model().drawing_style(id)?, Some(&style));
            }
            let replacement =
                drawing((180, 330, 300_000, 110_000), [[20, 110_000], [300_000, 0]]).unwrap();
            let next = doc.edit(opened.version(), |tx| {
                tx.replace(ids[1], Object::Drawing(replacement.clone()))
            })?;
            let (_, reopened) = Package::open(&saved.encode(&next)?)?;
            let actual = reopened.snapshot()?;
            let id = actual.model().order()[1];
            assert_eq!(actual.model().object(id)?, &Object::Drawing(replacement));
            assert_eq!(actual.model().drawing_style(id)?, Some(&style));
            let undo = doc.undo(next.version())?;
            assert_eq!(
                Parts::read(&saved.encode(&undo)?)?.text(SLIDE)?,
                out.text(SLIDE)?
            );
        }
        Ok(())
    }

    #[test]
    fn preset_zero_axis_and_inverse_line_use_local_coordinates_and_keep_unrelated_xml() -> Result<()>
    {
        for class in [Conformance::Strict, Conformance::Transitional] {
            let pen =
                r#"<a:ln w="9525"><a:solidFill><a:srgbClr val="010203"/></a:solidFill></a:ln>"#;
            let shape = |id: u32, preset: &str, w: u32, h: u32| {
                format!(
                    r#"<p:sp xmlns:a="{}" xmlns:u="urn:1" u:n="8">
<p:nvSpPr><p:cNvPr id="{id}" name=""/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="10000" y="20000"/><a:ext cx="{w}" cy="{h}"/></a:xfrm>
<a:prstGeom prst="{preset}"><a:avLst/></a:prstGeom>{pen}</p:spPr></p:sp>"#,
                    class.drawing()
                )
            };
            let second = shape(3, "lineInv", 700_000, 260_000);
            let parts = sample(class, &(shape(2, "line", 0, 750_000) + &second))?;
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            let before = doc.snapshot()?;
            let ids = before.model().order();
            assert_eq!(ids.len(), 2);
            assert_eq!(
                before.model().object(ids[0])?,
                &Object::Drawing(
                    drawing((5238, 20000, 9525, 750_000), [[4762, 0], [4762, 750_000]]).unwrap()
                )
            );
            assert_eq!(
                before.model().object(ids[1])?,
                &Object::Drawing(
                    drawing(
                        (10000, 20000, 700_000, 260_000),
                        [[0, 260_000], [700_000, 0]]
                    )
                    .unwrap()
                )
            );
            let reversed =
                drawing((12_345, 6789, 9525, 410_000), [[4762, 410_000], [4762, 0]]).unwrap();
            let edit = doc.edit(before.version(), |tx| {
                tx.replace(ids[0], Object::Drawing(reversed.clone()))
            })?;
            let data = pkg.encode(&edit)?;
            let out = Parts::read(&data)?;
            let slide = out.text(SLIDE)?;
            assert_eq!(slide.matches(pen).count(), 2);
            assert_eq!(slide.matches(r#"u:n="8""#).count(), 2);
            assert!(slide.contains(&second));
            let (_, saved) = Package::open(&data)?;
            let result = saved.snapshot()?;
            assert_eq!(
                result.model().object(result.model().order()[0])?,
                &Object::Drawing(reversed)
            );
        }
        Ok(())
    }

    #[test]
    fn unhandled_path_commands_do_not_become_simple_editable_lines() -> Result<()> {
        for class in [Conformance::Strict, Conformance::Transitional] {
            let shape = drawing((0, 0, 600, 200), [[0, 0], [600, 200]]).unwrap();
            let xml = write(&shape, class, 2)?;
            let extra = r#"<a:lnTo><a:pt x="123" y="0"/></a:lnTo>"#;
            let complex = xml.replace("</a:path>", &format!("{extra}</a:path>"));
            let doc = parse(&complex)?;
            assert!(read(doc.root_element(), class)?.is_none());
            assert!(matches!(
                patch(doc.root_element(), &shape, class, &mut Edits::default()),
                Err(Error::Unrepresentable)
            ));
            let parts = sample(class, &complex)?;
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            let initial = doc.snapshot()?;
            assert!(initial.model().order().is_empty());
            assert!(
                initial
                    .model()
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
            );
            assert_eq!(
                Parts::read(&pkg.encode(&initial)?)?.text(SLIDE)?,
                parts.text(SLIDE)?
            );
            let mut curve = shape.clone();
            if let Shape::Path(path) = &mut curve.shape {
                path.segments[1] = Segment::Quadratic([100, 150], [600, 200]);
            }
            assert!(matches!(
                write(&curve, class, 3),
                Err(Error::Unrepresentable)
            ));
        }
        Ok(())
    }
}
