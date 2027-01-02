//! Finds shape markup that the model does not describe.
use std::ops::Range;

use eoc_model::{Model, ObjectId, SlideId};
use roxmltree::Node;

use super::{art, child, order, pictures, tree};
use crate::opc::Opc;
use crate::xml::{children, parse};
use crate::{Conformance, Result};

pub(crate) struct Unmodelled {
    pub object: ObjectId,
    pub bytes: Range<usize>,
    pub name: String,
}

fn solid(fill: Node<'_, '_>, a: &str, scheme: bool) -> bool {
    children(fill).filter(Node::is_element).all(|color| {
        if color.has_tag_name((a, "srgbClr")) {
            children(color)
                .filter(Node::is_element)
                .all(|n| n.has_tag_name((a, "alpha")))
        } else {
            scheme
                && color.has_tag_name((a, "schemeClr"))
                && !children(color).any(|n| n.is_element())
        }
    })
}

fn visible(line: Node<'_, '_>, a: &str) -> bool {
    children(line).filter(Node::is_element).any(|n| {
        if n.has_tag_name((a, "solidFill")) {
            line.attribute("w").is_none() || !solid(n, a, false)
        } else {
            !n.has_tag_name((a, "noFill"))
        }
    })
}

fn inspect<'a, 'i>(
    shape: Node<'a, 'i>,
    class: Conformance,
    mut lose: impl FnMut(Node<'a, 'i>),
) -> Result<()> {
    let (p, a) = (class.presentation(), class.drawing());
    if let Some(style) = child(shape, p, "style")? {
        lose(style);
    }
    let picture = shape.has_tag_name((p, "pic"));
    if let Some(props) = art::property(shape, p)?
        && !picture
        && ["descr", "title"]
            .iter()
            .any(|key| props.attribute(*key).is_some_and(|v| !v.is_empty()))
    {
        lose(props);
    }
    if shape.has_tag_name((p, "graphicFrame")) {
        for node in shape.descendants().filter(Node::is_element) {
            let known = match node.tag_name().name() {
                "tableStyleId" | "chart" | "tcPr" => false,
                "tblPr" | "rPr" => node.attributes().next().is_none(),
                _ => true,
            };
            if !known {
                lose(node);
            }
        }
        return Ok(());
    }
    if let Some(blip) = child(shape, p, "blipFill")?
        .map(|fill| child(fill, a, "blip"))
        .transpose()?
        .flatten()
    {
        for effect in children(blip).filter(Node::is_element) {
            lose(effect);
        }
    }
    let text = child(shape, p, "txBody")?.is_some();
    let group = shape.has_tag_name((p, "grpSp"));
    let line = art::line::read(shape, class)?.is_some();
    let Some(props) = child(shape, p, if group { "grpSpPr" } else { "spPr" })? else {
        return Ok(());
    };
    for node in children(props).filter(Node::is_element) {
        let known = match node.tag_name().name() {
            "xfrm" | "noFill" | "extLst" => true,
            "prstGeom" => {
                node.attribute("prst") == Some("rect")
                    || !text && !picture && node.attribute("prst") != Some("roundRect")
            }
            "custGeom" => line,
            "solidFill" => solid(node, a, text),
            "ln" => !visible(node, a),
            "effectLst" => {
                let mut effects = children(node).filter(Node::is_element);
                super::design::cast::complete(node, class)? && effects.all(|n| solid(n, a, text))
            }
            _ => false,
        };
        if !known {
            lose(node);
        }
    }
    Ok(())
}

fn walk(
    book: &Opc<'_>,
    path: &str,
    model: &Model,
    page: SlideId,
    mut visit: impl FnMut(Node<'_, '_>, ObjectId) -> Result<()>,
) -> Result<()> {
    let class = book.class;
    let doc = parse(book.xml(path)?)?;
    let slide = tree(&doc, class.presentation(), "sld")?;
    let pages = model.page_objects()?;
    let ids = pages.get(&page).ok_or(crate::Error::InvalidSlideIndex)?;
    let mut ids = art::complete(model, order::roots(model, ids)?)?.into_iter();
    let reader = pictures::Page {
        book,
        path,
        source: None,
        slide,
        before: model,
        after: model,
        ids: &[],
        target: &[],
    };
    for node in art::order(slide, class.presentation())? {
        if reader.slot(node)?.is_some() {
            visit(node, ids.next().ok_or(crate::Error::Unrepresentable)?)?;
        }
    }
    Ok(())
}

pub(crate) fn unmodelled(
    book: &Opc<'_>,
    path: &str,
    model: &Model,
    page: SlideId,
) -> Result<Vec<Unmodelled>> {
    let mut result = Vec::new();
    walk(book, path, model, page, |node, object| {
        inspect(node, book.class, |lost| {
            result.push(Unmodelled {
                object,
                bytes: lost.range(),
                name: lost.tag_name().name().to_owned(),
            });
        })
    })?;
    Ok(result)
}

/// The markup range of each object. Group members lie inside the range of their group.
pub(crate) fn ranges(
    book: &Opc<'_>,
    path: &str,
    model: &Model,
    page: SlideId,
) -> Result<Vec<(Range<usize>, ObjectId)>> {
    let mut result = Vec::new();
    walk(book, path, model, page, |node, object| {
        result.push((node.range(), object));
        Ok(())
    })?;
    Ok(result)
}

/// Layout and master parts that draw shapes besides placeholders.
pub(crate) fn decorated(book: &Opc<'_>, path: &str) -> Result<bool> {
    let p = book.class.presentation();
    let mut next = book.single_related(path, "slideLayout")?;
    let mut root = "sldLayout";
    while let Some(part) = next {
        let doc = parse(book.xml(&part)?)?;
        for shape in art::order(tree(&doc, p, root)?, p)? {
            let bound = child(shape, p, art::names(shape).0)?
                .map(|nv| child(nv, p, "nvPr"))
                .transpose()?
                .flatten()
                .map(|props| child(props, p, "ph"))
                .transpose()?
                .flatten()
                .is_some();
            if !bound {
                return Ok(true);
            }
        }
        if root == "sldMaster" {
            break;
        }
        root = "sldMaster";
        next = book.single_related(&part, "slideMaster")?;
    }
    Ok(false)
}
