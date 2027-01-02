//! Reads the outline that a shape defines itself, ECMA-376 Part 1, 20.1.9.8.
use eoc_model::{Form, FormPath, FormShade, FormStep, Operand};
use roxmltree::Node;

use super::child;
use crate::slides::design::boolean;
use crate::xml::{children, escape};
use crate::{Error, Result};

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    children(node).filter(Node::is_element)
}

fn guides(form: &mut Form, list: Option<Node<'_, '_>>) -> Result<Option<()>> {
    for guide in list.into_iter().flat_map(elements) {
        let text = |name| guide.attribute(name).ok_or(Error::InvalidXml);
        if form.guide(text("name")?, text("fmla")?).is_none() {
            return Ok(None);
        }
    }
    Ok(Some(()))
}

fn operand(form: &Form, node: Node<'_, '_>, name: &str) -> Result<Option<Operand>> {
    Ok(form.operand(node.attribute(name).ok_or(Error::InvalidXml)?))
}

fn pair(form: &Form, node: Node<'_, '_>, names: [&str; 2]) -> Result<Option<[Operand; 2]>> {
    let [x, y] = names;
    Ok(operand(form, node, x)?
        .zip(operand(form, node, y)?)
        .map(|(x, y)| [x, y]))
}

fn points<const N: usize>(form: &Form, step: Node<'_, '_>) -> Result<Option<[[Operand; 2]; N]>> {
    let mut found = Vec::with_capacity(N);
    for point in elements(step) {
        let Some(at) = pair(form, point, ["x", "y"])? else {
            return Ok(None);
        };
        found.push(at);
    }
    found.try_into().map(Some).map_err(|_| Error::InvalidXml)
}

fn step(form: &Form, node: Node<'_, '_>) -> Result<Option<FormStep>> {
    Ok(match node.tag_name().name() {
        "close" => Some(FormStep::Close),
        "moveTo" => points(form, node)?.map(|[to]| FormStep::Move(to)),
        "lnTo" => points(form, node)?.map(|[to]| FormStep::Line(to)),
        "quadBezTo" => points(form, node)?.map(FormStep::Quadratic),
        "cubicBezTo" => points(form, node)?.map(FormStep::Cubic),
        "arcTo" => pair(form, node, ["wR", "hR"])?
            .zip(pair(form, node, ["stAng", "swAng"])?)
            .map(|(radii, [start, sweep])| FormStep::Arc {
                radii,
                start,
                sweep,
            }),
        _ => None,
    })
}

fn path(form: &Form, node: Node<'_, '_>) -> Result<Option<FormPath>> {
    let size = |name| {
        let text = node.attribute(name).unwrap_or("0").trim();
        text.parse().map_err(|_| Error::InvalidXml)
    };
    let shade = match node.attribute("fill") {
        None | Some("norm") => FormShade::Normal,
        Some("none") => FormShade::None,
        Some("lighten") => FormShade::Lighten,
        Some("lightenLess") => FormShade::LightenLess,
        Some("darken") => FormShade::Darken,
        Some("darkenLess") => FormShade::DarkenLess,
        Some(_) => return Ok(None),
    };
    let mut steps = Vec::new();
    for node in elements(node) {
        let Some(step) = step(form, node)? else {
            return Ok(None);
        };
        steps.push(step);
    }
    Ok(Some(FormPath {
        size: [size("w")?, size("h")?],
        shade,
        stroked: boolean(node, "stroke")?.unwrap_or(true),
        steps,
    }))
}

/// None for an outline that is not understood in full. `own` holds the adjustments of a shape
/// that uses a preset; they replace those of the definition.
pub(in crate::slides) fn read(
    definition: Node<'_, '_>,
    own: Option<Node<'_, '_>>,
    a: &str,
) -> Result<Option<Form>> {
    let mut form = Form::default();
    for list in [
        child(definition, a, "avLst")?,
        own,
        child(definition, a, "gdLst")?,
    ] {
        if guides(&mut form, list)?.is_none() {
            return Ok(None);
        }
    }
    if let Some(area) = child(definition, a, "rect")? {
        let (Some([l, t]), Some([r, b])) = (
            pair(&form, area, ["l", "t"])?,
            pair(&form, area, ["r", "b"])?,
        ) else {
            return Ok(None);
        };
        form.text = Some([l, t, r, b]);
    }
    for site in child(definition, a, "cxnLst")?
        .into_iter()
        .flat_map(elements)
    {
        let place = child(site, a, "pos")?.ok_or(Error::InvalidXml)?;
        let Some(at) = pair(&form, place, ["x", "y"])? else {
            return Ok(None);
        };
        form.sites.push(at);
    }
    for node in child(definition, a, "pathLst")?
        .into_iter()
        .flat_map(elements)
    {
        let Some(path) = path(&form, node)? else {
            return Ok(None);
        };
        form.paths.push(path);
    }
    Ok((!form.paths.is_empty()).then_some(form))
}

/// The outline as a shape states its own.
pub(in crate::slides) fn write(form: &Form, a: &str) -> Result<String> {
    let quoted = |text: &str| -> Result<String> { Ok(escape(text)?.replace('"', "&quot;")) };
    let text = |operand| quoted(&form.text(operand));
    let point = |[x, y]: [Operand; 2]| -> Result<String> {
        Ok(format!(r#"<a:pt x="{}" y="{}"/>"#, text(x)?, text(y)?))
    };
    let points = |tag: &str, list: &[[Operand; 2]]| -> Result<String> {
        let inner = list
            .iter()
            .map(|&at| point(at))
            .collect::<Result<String>>()?;
        Ok(format!("<a:{tag}>{inner}</a:{tag}>"))
    };
    let mut out = format!(r#"<a:custGeom xmlns:a="{a}"><a:avLst/><a:gdLst>"#);
    for (name, formula) in form.formulas() {
        let (name, formula) = (quoted(name)?, quoted(&formula)?);
        out.push_str(&format!(r#"<a:gd name="{name}" fmla="{formula}"/>"#));
    }
    out.push_str("</a:gdLst><a:ahLst/><a:cxnLst>");
    for &[x, y] in &form.sites {
        let (x, y) = (text(x)?, text(y)?);
        out.push_str(&format!(
            r#"<a:cxn ang="0"><a:pos x="{x}" y="{y}"/></a:cxn>"#
        ));
    }
    out.push_str("</a:cxnLst>");
    if let Some([l, t, r, b]) = form.text {
        let [l, t, r, b] = [text(l)?, text(t)?, text(r)?, text(b)?];
        out.push_str(&format!(r#"<a:rect l="{l}" t="{t}" r="{r}" b="{b}"/>"#));
    }
    out.push_str("<a:pathLst>");
    for path in &form.paths {
        let [w, h] = path.size;
        let fill = match path.shade {
            FormShade::None => "none",
            FormShade::Normal => "norm",
            FormShade::Lighten => "lighten",
            FormShade::LightenLess => "lightenLess",
            FormShade::Darken => "darken",
            FormShade::DarkenLess => "darkenLess",
        };
        let stroke = u8::from(path.stroked);
        out.push_str(&format!(
            r#"<a:path w="{w}" h="{h}" fill="{fill}" stroke="{stroke}">"#
        ));
        for step in &path.steps {
            let step = match step {
                FormStep::Close => "<a:close/>".into(),
                FormStep::Move(to) => points("moveTo", &[*to])?,
                FormStep::Line(to) => points("lnTo", &[*to])?,
                FormStep::Quadratic(list) => points("quadBezTo", list)?,
                FormStep::Cubic(list) => points("cubicBezTo", list)?,
                FormStep::Arc {
                    radii: [w, h],
                    start,
                    sweep,
                } => format!(
                    r#"<a:arcTo wR="{}" hR="{}" stAng="{}" swAng="{}"/>"#,
                    text(*w)?,
                    text(*h)?,
                    text(*start)?,
                    text(*sweep)?
                ),
            };
            out.push_str(&step);
        }
        out.push_str("</a:path>");
    }
    out.push_str("</a:pathLst></a:custGeom>");
    Ok(out)
}
