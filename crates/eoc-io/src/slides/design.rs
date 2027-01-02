use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    Alignment, BoxDesign, BoxFit, BoxFont, BoxOverflow, BoxParagraph, BoxProperties, BoxThemeRun,
    BoxVertical, BoxWriting, DiagnosticKind, Fill, Format, LineSpacing, ListLevel, ListSuffix,
    Location, Marker, Model, NumberFormat, Numbering, Object, ObjectId, PageDesign, ParagraphFlow,
    Placeholder, PlaceholderKind, Shape, SlideColorMap, SlideDesign, SlideFonts, SlideLayer,
    SlideLayout, SlideMaster, SlidePaint, SlideRect, TabAlignment, TabLeader, TabStop, TextFormat,
    Theme, ThemeColor, ThemeFont,
};
use roxmltree::Node;

use super::{child, paths, required, text, tree};
use crate::opc::{
    Opc,
    picture::{measure, percentage, set_attribute},
};
use crate::word::theme::{SLOTS, Scheme, drawing_name};
use crate::xml::{self, Edits, escape, parse};
use crate::{Conformance, Error, Parts, Result};

pub(super) mod cast;
mod catalog;
pub(crate) mod colors;
mod create;
mod decode;
mod encode;
pub(crate) use encode::writes;
pub(super) use encode::{cell_body, cell_text, changed_cell, fill_markup};
mod frames;
pub(super) use frames::layout_bounds;
mod keep;
mod list;
mod overrides;
pub(super) mod paper;
mod patch;
pub(super) mod pictured;
mod save;
mod style;
#[cfg(test)]
mod tests;

/// `Node::attribute` also finds an attribute of another namespace with this name.
fn plain<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    xml::unqualified(node, name).map(|found| found.value())
}

fn numeric<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Result<Option<T>> {
    plain(node, name)
        .map(|s| s.trim().parse().map_err(|_| Error::InvalidXml))
        .transpose()
}

fn value<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    plain(node, "val").ok_or(Error::InvalidXml)
}

pub(super) fn boolean(node: Node<'_, '_>, name: &str) -> Result<Option<bool>> {
    plain(node, name)
        .map(|s| match s.trim() {
            "1" | "true" => Ok(true),
            "0" | "false" => Ok(false),
            _ => Err(Error::InvalidXml),
        })
        .transpose()
}

fn identity() -> BTreeMap<ThemeColor, ThemeColor> {
    SLOTS.into_iter().map(|slot| (slot, slot)).collect()
}

fn color_slot(s: &str) -> Option<ThemeColor> {
    match s {
        "tx1" => Some(ThemeColor::Text1),
        "bg1" => Some(ThemeColor::Background1),
        "tx2" => Some(ThemeColor::Text2),
        "bg2" => Some(ThemeColor::Background2),
        _ => SLOTS.into_iter().find(|&slot| drawing_name(slot) == s),
    }
}

const ROLES: [(&str, PlaceholderKind); 16] = {
    use PlaceholderKind::*;
    [
        ("title", Title),
        ("ctrTitle", CenterTitle),
        ("subTitle", Subtitle),
        ("body", Body),
        ("obj", Object),
        ("pic", Picture),
        ("tbl", Table),
        ("chart", Chart),
        ("dgm", Diagram),
        ("media", Media),
        ("clipArt", ClipArt),
        ("hdr", Header),
        ("ftr", Footer),
        ("dt", Date),
        ("sldNum", SlideNumber),
        ("sldImg", SlideImage),
    ]
};

fn placeholder_node<'a, 'i>(shape: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    let Some(nv) = child(shape, p, "nvSpPr")? else {
        return Ok(None);
    };
    let Some(props) = child(nv, p, "nvPr")? else {
        return Ok(None);
    };
    child(props, p, "ph")
}

/// PowerPoint shows no trace of an empty placeholder outside its editing view.
/// One with a body, fill, line or style of its own is not certain to be empty.
pub(super) fn empty_placeholder(shape: Node<'_, '_>, class: Conformance) -> Result<bool> {
    let (p, a) = (class.presentation(), class.drawing());
    if !shape.has_tag_name((p, "sp"))
        || placeholder_node(shape, p)?.is_none()
        || child(shape, p, "txBody")?.is_some()
        || child(shape, p, "style")?.is_some()
    {
        return Ok(false);
    }
    Ok(child(shape, p, "spPr")?.is_none_or(|props| {
        props
            .children()
            .filter(Node::is_element)
            .all(|n| n.has_tag_name((a, "xfrm")) || n.has_tag_name((a, "prstGeom")))
    }))
}

fn prompt(shape: Node<'_, '_>, p: &str) -> Result<bool> {
    Ok(placeholder_node(shape, p)?
        .map(|node| boolean(node, "hasCustomPrompt"))
        .transpose()?
        .flatten()
        .unwrap_or(false))
}

fn placeholder(
    shape: Node<'_, '_>,
    p: &str,
    layout: Option<&SlideLayout>,
) -> Result<Option<Placeholder>> {
    let Some(ph) = placeholder_node(shape, p)? else {
        return Ok(None);
    };
    let idx = numeric(ph, "idx")?.unwrap_or(0);
    let index = (idx != u32::MAX).then_some(idx);
    let inherited = layout.and_then(|l| l.layer.placeholder_at(index?));
    let kind = if let Some(kind) = ph.attribute("type") {
        ROLES
            .iter()
            .find(|(s, _)| *s == kind)
            .map(|(_, role)| *role)
            .ok_or(Error::InvalidXml)?
    } else {
        inherited.map_or(PlaceholderKind::Object, |key| key.kind)
    };
    Ok(Some(Placeholder { kind, index }))
}

type TextBoxNodes<'a, 'i> = (Node<'a, 'i>, Node<'a, 'i>);

fn slots<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Result<Vec<TextBoxNodes<'a, 'i>>> {
    let mut result = Vec::new();
    for parent in super::art::order(root, p)? {
        if parent.has_tag_name((p, "sp"))
            && let Some(body) = child(parent, p, "txBody")?
        {
            result.push((parent, body));
        }
    }
    Ok(result)
}

fn text_ids(model: &Model, ids: &[ObjectId]) -> Result<Vec<ObjectId>> {
    let mut result = Vec::new();
    for id in super::art::complete(model, super::order::roots(model, ids)?)? {
        if matches!(model.object(id)?, Object::Drawing(d) if matches!(d.shape, Shape::TextBox(_))) {
            result.push(id);
        }
    }
    Ok(result)
}

/// `members` names the object read from the shape that starts at a byte of each slide.
pub(super) fn read(
    book: &Opc<'_>,
    model: &mut Model,
    start: usize,
    members: &[BTreeMap<usize, ObjectId>],
) -> Result<()> {
    let all = paths(book)?;
    let active: Vec<_> = all
        .iter()
        .skip(start)
        .take(model.slides().len())
        .cloned()
        .collect();
    if active.len() != model.slides().len() || active.len() != members.len() {
        return Err(Error::InvalidSlideIndex);
    }
    // Every block of slides needs the same design, also when a slide uses a layout that no master lists.
    let mut catalog = catalog::Catalog::load(book, &all)?;
    model.set_slide_design(std::mem::take(&mut catalog.design))?;
    let tables = style::TableStyles::load(book)?;
    for path in &catalog.incomplete {
        let doc = parse(book.xml(path)?)?;
        report(model, path, doc.root_element(), None)?;
    }
    let pages = model.page_objects()?;
    let p = book.class.presentation();
    for (index, path) in active.iter().enumerate() {
        let page = model.slides()[index];
        let doc = parse(book.xml(path)?)?;
        let root = doc.root_element();
        let layout = book.single_related(path, "slideLayout")?;
        let mut decoder = catalog.page_reader(book.class, layout.as_deref(), root)?;
        let local = overrides::read(book, path, &mut decoder)?;
        decoder.media.open(book, path, root)?;
        let mut layer = colors::layer(root, &mut decoder)?;
        if let Some(value) = local {
            if !value.complete {
                let doc = parse(book.xml(&value.path)?)?;
                model.report_slide(
                    page,
                    DiagnosticKind::UnknownLayoutOption,
                    Location::Source {
                        part: Arc::from(value.path.as_str()),
                        bytes: doc.root_element().range(),
                        object: None,
                    },
                )?;
            }
            value.apply(&mut layer);
        }
        model.set_page_design(
            page,
            PageDesign {
                layout,
                layer,
                defaults: None,
            },
        )?;
        if !decoder.complete {
            report(model, path, root, None)?;
        }
        let objects = text_ids(model, &pages[&page])?;
        let shapes = slots(tree(&doc, p, "sld")?, p)?;
        if objects.len() != shapes.len() {
            return Err(Error::InvalidSlideIndex);
        }
        let mut bound = BTreeSet::new();
        for (&id, (shape, body)) in objects.iter().zip(shapes) {
            let key = placeholder(shape, p, model.slide_layout(page)?)?;
            if let Some(index) = key.and_then(|k| k.index)
                && !bound.insert(index)
            {
                return Err(Error::InvalidPackage);
            }
            decoder.complete = true;
            let (mut design, formats) = decoder.body(body)?;
            design.placeholder = key;
            design.edit_prompt = prompt(shape, p)?;
            if super::bounds(shape, book.class)?.is_none() {
                let ((left_emu, top_emu, width_emu, height_emu), _) = crate::textbox(model, id)?;
                let drawn = SlideRect {
                    left_emu,
                    top_emu,
                    width_emu,
                    height_emu,
                };
                let frame = key
                    .map(|key| model.placeholder_frame(page, key))
                    .transpose()?
                    .flatten();
                design.inherit_frame = frame == Some(drawn);
                design.frameless = !design.inherit_frame;
            }
            let props = required(shape, p, "spPr")?;
            design.properties.fill = frames::local_fill(&mut decoder, shape, props, key.is_some())?;
            if text(body, book.class.drawing())? != crate::textbox(model, id)?.1 {
                return Err(Error::InvalidPackage);
            }
            if !decoder.complete {
                report(model, path, body, Some(id))?;
            }
            model.record_text_formats(id, &formats)?;
            model.record_box_design(id, design)?;
            undrawn(model, path, body, book.class.drawing(), id)?;
        }
        let slide = tree(&doc, p, "sld")?;
        style::apply(model, &decoder, path, slide, &members[index])?;
        style::apply_tables(model, &mut decoder, &tables, path, slide, &members[index])?;
        for id in objects {
            model.record_fitted_text(id)?;
        }
    }
    Ok(())
}

/// Names run settings that change the picture and are not drawn. `kumimoji` lays the numbers of
/// vertical East Asian text across the line and does nothing elsewhere.
fn undrawn(model: &mut Model, path: &str, body: Node<'_, '_>, a: &str, id: ObjectId) -> Result<()> {
    for name in ["kumimoji", "normalizeH"] {
        for run in body.descendants().filter(|n| n.has_tag_name((a, "r"))) {
            let Some(props) = child(run, a, "rPr")? else {
                continue;
            };
            if boolean(props, name)? != Some(true) {
                continue;
            }
            let text = child(run, a, "t")?.and_then(|t| t.text()).unwrap_or("");
            let seen = if name == "kumimoji" {
                text.contains(|c: char| c.is_ascii_digit())
                    && model.effective_box(id).is_ok_and(|value| {
                        matches!(
                            value.writing,
                            BoxWriting::EastAsianVertical | BoxWriting::MongolianVertical
                        )
                    })
            } else {
                !text.trim().is_empty()
            };
            if seen {
                let location = Location::Source {
                    part: Arc::from(path),
                    bytes: props.range(),
                    object: Some(id),
                };
                model.report_text_setting(name, location)?;
                break;
            }
        }
    }
    Ok(())
}

fn report(
    model: &mut Model,
    path: &str,
    node: Node<'_, '_>,
    object: Option<ObjectId>,
) -> Result<()> {
    Ok(model.report(
        DiagnosticKind::UnknownLayoutOption,
        Location::Source {
            part: Arc::from(path),
            bytes: node.range(),
            object,
        },
    )?)
}

pub(super) fn editable(body: Node<'_, '_>, class: Conformance) -> Result<bool> {
    let mut decoder = decode::Decoder::new(class);
    decoder.body(body)?;
    Ok(decoder.complete && keep::safe(body, class)?)
}

pub(super) fn body(class: Conformance, model: &Model, id: ObjectId) -> Result<String> {
    encode::body(class, model, id, &keep::Kept::default())
}

pub(super) fn replace_body(
    node: Node<'_, '_>,
    class: Conformance,
    model: &Model,
    id: ObjectId,
    edits: &mut Edits,
) -> Result<()> {
    if !editable(node, class)? {
        return Err(Error::Unrepresentable);
    }
    let kept = keep::Kept::read(node, class, crate::textbox(model, id)?.1)?;
    let body = encode::body(class, model, id, &kept)?;
    edits.replace(node.range(), kept.fonts(body)?);
    Ok(())
}

pub(super) fn write(
    source: &Opc<'_>,
    out: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    save::write(source, out, before, after)
}
