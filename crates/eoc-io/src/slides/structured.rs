//! PresentationML graphic frames retain their own XML, relationships and frame geometry.
use eoc_model::{Model, Object, ObjectId, SlideRect};
use roxmltree::Node;

use super::{child, required, valid_bounds};
use crate::opc::{Opc, picture::set_attribute};
use crate::xml::{self, Edits, escape};
use crate::{Conformance, Error, Parts, Result, chart};

mod charts;
pub(crate) use charts::{rebind, sources, verify_chart};
mod tables;
pub(super) use tables::extent;
#[cfg(test)]
mod tests;

fn table_uri(class: Conformance) -> &'static str {
    match class {
        Conformance::Strict => "http://purl.oclc.org/ooxml/drawingml/table",
        Conformance::Transitional => "http://schemas.openxmlformats.org/drawingml/2006/table",
    }
}

fn dimensions<'a, 'i>(
    frame: Node<'a, 'i>,
    class: Conformance,
) -> Result<(Node<'a, 'i>, Node<'a, 'i>)> {
    let transform = child(frame, class.presentation(), "xfrm")?.ok_or(Error::Unsupported)?;
    if transform.attributes().any(|a| {
        matches!(a.name(), "rot" | "flipH" | "flipV") && !matches!(a.value(), "0" | "false")
    }) {
        return Err(Error::Unsupported);
    }
    let a = class.drawing();
    Ok((
        required(transform, a, "off")?,
        required(transform, a, "ext")?,
    ))
}

fn number<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Result<T> {
    xml::unqualified(node, name)
        .ok_or(Error::InvalidXml)?
        .value()
        .trim()
        .parse()
        .map_err(|_| Error::Unsupported)
}

fn check(rect: SlideRect) -> Result<()> {
    if rect.validate().is_err()
        || !valid_bounds((rect.left_emu, rect.top_emu, rect.width_emu, rect.height_emu))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn data<'a, 'i>(frame: Node<'a, 'i>, class: Conformance) -> Result<Node<'a, 'i>> {
    let a = class.drawing();
    let graphic = child(frame, a, "graphic")?.ok_or(Error::Unsupported)?;
    let body = required(graphic, a, "graphicData")?;
    let uri = body.attribute("uri").ok_or(Error::Unsupported)?;
    let mut nodes = xml::children(body).filter(Node::is_element);
    let node = nodes.next().ok_or(Error::Unsupported)?;
    if nodes.next().is_none()
        && ((uri == table_uri(class) && node.has_tag_name((a, "tbl")))
            || (uri == chart::namespace(class) && node.has_tag_name((uri, "chart"))))
    {
        Ok(node)
    } else {
        Err(Error::Unsupported)
    }
}

pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    shape: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<Option<ObjectId>> {
    let mut place = charts::Place::default();
    let mut read = || -> Result<(SlideRect, Object)> {
        let source = data(shape, book.class)?;
        let (off, ext) = dimensions(shape, book.class)?;
        let mut rect = SlideRect {
            left_emu: number(off, "x")?,
            top_emu: number(off, "y")?,
            width_emu: number(ext, "cx")?,
            height_emu: number(ext, "cy")?,
        };
        check(rect)?;
        let object = if source.has_tag_name((book.class.drawing(), "tbl")) {
            let table = tables::read(source, book.class.drawing(), remaining)?;
            if let Some([width, height]) = tables::extent(&table) {
                (rect.width_emu, rect.height_emu) = (width, height);
                check(rect)?;
            }
            Object::Table(table)
        } else {
            Object::Chart(charts::read(
                book, path, source, model, remaining, &mut place,
            )?)
        };
        Ok((rect, object))
    };
    let (rect, object) = match read() {
        Ok(pair) => pair,
        Err(
            Error::Unsupported
            | Error::Unrepresentable
            | Error::InvalidRange
            | Error::CredentialRequired
            | Error::ProtectionRequired,
        ) => {
            place.report(model, None)?;
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let page = *model.slides().last().ok_or(Error::InvalidPackage)?;
    let chart = matches!(object, Object::Chart(_));
    let id = model.insert_slide_structure(page, rect, object)?;
    if chart {
        model.protect_chart_formulas(id)?;
        place.report(model, Some(id))?;
    }
    Ok(Some(id))
}

pub(crate) fn supported(book: &Opc<'_>, path: &str, node: Node<'_, '_>) -> Result<bool> {
    let mut model = Model::default();
    model.begin_slide()?;
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    Ok(read(book, path, node, &mut model, &mut remaining)?.is_some())
}

pub(super) fn changed(before: &Model, old: ObjectId, after: &Model, new: ObjectId) -> Result<bool> {
    if before.slide_frame(old)? != after.slide_frame(new)?
        || before.object(old)? != after.object(new)?
        || before.object_style(old)? != after.object_style(new)?
    {
        return Ok(true);
    }
    if let Object::Chart(chart) = before.object(old)? {
        for source in charts::sources(chart) {
            if before.object(source)? != after.object(source)?
                || before.object_style(source)? != after.object_style(source)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn update_bounds(
    node: Node<'_, '_>,
    class: Conformance,
    old: SlideRect,
    new: SlideRect,
    edits: &mut Edits,
) -> Result<()> {
    check(new)?;
    let (off, ext) = dimensions(node, class)?;
    for (name, old, new) in [
        ("x", old.left_emu, new.left_emu),
        ("y", old.top_emu, new.top_emu),
    ] {
        if old != new {
            set_attribute(off, name, &new.to_string(), edits)?;
        }
    }
    for (name, old, new) in [
        ("cx", old.width_emu, new.width_emu),
        ("cy", old.height_emu, new.height_emu),
    ] {
        if old != new {
            set_attribute(ext, name, &new.to_string(), edits)?;
        }
    }
    Ok(())
}

fn update(
    book: &Opc<'_>,
    paths: (&str, Option<&str>),
    node: Node<'_, '_>,
    original: (&Model, ObjectId),
    current: (&Model, ObjectId),
    out: &mut Parts,
) -> Result<String> {
    let (before, old) = original;
    let (after, new) = current;
    if before.object_style(old)? != after.object_style(new)? {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    let rect = after.slide_frame(new)?.ok_or(Error::Unrepresentable)?;
    update_bounds(
        node,
        book.class,
        before.slide_frame(old)?.ok_or(Error::Unrepresentable)?,
        rect,
        &mut edits,
    )?;
    let source = data(node, book.class)?;
    match (before.object(old)?, after.object(new)?) {
        (Object::Table(a), Object::Table(b))
            if source.has_tag_name((book.class.drawing(), "tbl")) =>
        {
            let size = |rect: SlideRect| (rect.width_emu, rect.height_emu);
            let old = before.slide_frame(old)?.ok_or(Error::Unrepresentable)?;
            if a != b || size(old) != size(rect) {
                tables::update(source, book.class, a, b, rect, &mut edits)?;
            }
        }
        (Object::Chart(a), Object::Chart(b))
            if source.has_tag_name((chart::namespace(book.class), "chart")) =>
        {
            charts::update(book, paths, source, (before, a), (after, b), out)?;
        }
        _ => return Err(Error::Unrepresentable),
    }
    edits.apply_node(node)
}

#[expect(clippy::too_many_arguments)]
pub(super) fn write(
    book: &Opc<'_>,
    path: &str,
    node: Node<'_, '_>,
    before: &Model,
    old: ObjectId,
    after: &Model,
    new: ObjectId,
    out: &mut Parts,
) -> Result<String> {
    update(book, (path, None), node, (before, old), (after, new), out)
}

#[expect(clippy::too_many_arguments)]
pub(super) fn duplicate(
    book: &Opc<'_>,
    paths: (&str, &str),
    node: Node<'_, '_>,
    before: &Model,
    old: ObjectId,
    after: &Model,
    new: ObjectId,
    out: &mut Parts,
) -> Result<String> {
    update(
        book,
        (paths.0, Some(paths.1)),
        node,
        (before, old),
        (after, new),
        out,
    )
}

pub(super) fn create(
    book: &Opc<'_>,
    path: &str,
    model: &Model,
    id: ObjectId,
    shape_id: u32,
    out: &mut Parts,
) -> Result<String> {
    if model.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let rect = model.slide_frame(id)?.ok_or(Error::Unrepresentable)?;
    check(rect)?;
    let class = book.class;
    let p = class.presentation();
    let a = class.drawing();
    let (uri, body) = match model.object(id)? {
        Object::Table(table) => (table_uri(class), tables::create(table, rect, class)?),
        Object::Chart(chart) => {
            let id = charts::create(book, path, model, chart, out)?;
            let c = chart::namespace(class);
            (
                c,
                format!(
                    r#"<c:chart xmlns:c="{c}" xmlns:r="{}" r:id="{}"/>"#,
                    class.rel(),
                    escape(&id)?
                ),
            )
        }
        _ => return Err(Error::Unrepresentable),
    };
    Ok(format!(
        concat!(
            r#"<p:graphicFrame xmlns:p="{}" xmlns:a="{}"><p:nvGraphicFramePr><p:cNvPr id="{}" name="{}"/>"#,
            r#"<p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{}" y="{}"/>"#,
            r#"<a:ext cx="{}" cy="{}"/></p:xfrm><a:graphic><a:graphicData uri="{}">{}</a:graphicData>"#,
            "</a:graphic></p:graphicFrame>"
        ),
        p,
        a,
        shape_id,
        shape_id,
        rect.left_emu,
        rect.top_emu,
        rect.width_emu,
        rect.height_emu,
        uri,
        body
    ))
}
