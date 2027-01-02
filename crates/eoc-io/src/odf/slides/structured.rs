//! ODF drawing frames containing a native table or a local chart subdocument.
use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    CellKind, DiagnosticKind, Location, Model, Object, ObjectId, SheetPrintSettings, SlideRect,
    Table,
};
use roxmltree::Node;

use super::{cm, geometry};
use crate::chart::Notes;
use crate::odf::{self, DRAW, OFFICE, STYLES, SVG, TABLE, XLINK, pages::attribute, picture, word};
use crate::slides::structured::rebind;
use crate::xml::{Edits, escape};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

mod charts;
mod package;
#[cfg(test)]
mod tests;
pub(in crate::odf) use package::content as chart_source;

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn payload<'a, 'i>(frame: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    if !frame.has_tag_name((DRAW, "frame"))
        || frame.has_attribute((DRAW, "transform"))
        || frame.has_attribute((DRAW, "copy-of"))
        || frame.ancestors().any(|n| n.has_tag_name((DRAW, "g")))
    {
        return Err(Error::Unsupported);
    }
    let mut nodes = frame.children().filter(|n| {
        n.has_tag_name((TABLE, "table"))
            || n.tag_name().namespace() == Some(DRAW)
                && matches!(
                    n.tag_name().name(),
                    "object" | "object-ole" | "text-box" | "plugin" | "applet" | "floating-frame"
                )
    });
    let source = nodes.next().ok_or(Error::Unsupported)?;
    if nodes.next().is_some()
        || !(source.has_tag_name((TABLE, "table")) || source.has_tag_name((DRAW, "object")))
    {
        return Err(Error::Unsupported);
    }
    Ok(source)
}

fn bounds(frame: Node<'_, '_>) -> Result<SlideRect> {
    let (left_emu, top_emu, width_emu, height_emu) = geometry(frame)?;
    let rect = SlideRect {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
    };
    rect.validate().map_err(|_| Error::Unsupported)?;
    Ok(rect)
}

fn native_table(node: Node<'_, '_>, parts: &Parts, remaining: &mut usize) -> Result<Table> {
    let version = node
        .document()
        .root_element()
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let styles = parts
        .contains(STYLES)
        .then(|| odf::styles(parts, version))
        .transpose()?;
    word::table::read(
        node,
        styles.as_ref().map(|doc| doc.root_element()),
        remaining,
    )
}

pub(in crate::odf) fn kind(frame: Node<'_, '_>, parts: &Parts) -> Result<bool> {
    let check = || -> Result<()> {
        let source = payload(frame)?;
        bounds(frame)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        if source.has_tag_name((TABLE, "table")) {
            native_table(source, parts, &mut remaining)?;
        } else {
            let path = package::content(parts, source)?;
            charts::load(parts.text(&path)?, &mut remaining, &Notes::default())?;
        }
        Ok(())
    };
    match check() {
        Ok(()) => Ok(true),
        Err(Error::Unsupported | Error::Unrepresentable | Error::InvalidRange) => Ok(false),
        Err(err) => Err(err),
    }
}

pub(in crate::odf) fn read(
    frame: Node<'_, '_>,
    model: &mut Model,
    parts: &Parts,
    remaining: &mut usize,
) -> Result<ObjectId> {
    let page = *model.slides().last().ok_or(Error::InvalidPackage)?;
    let rect = bounds(frame)?;
    let source = payload(frame)?;
    let notes = Notes::default();
    let mut part: Arc<str> = Arc::from("");
    let object = if source.has_tag_name((TABLE, "table")) {
        Object::Table(native_table(source, parts, remaining)?)
    } else {
        let path = package::content(parts, source)?;
        let (table, old, chart) = charts::load(parts.text(&path)?, remaining, &notes)?;
        let data = model.insert(Object::Table(table))?;
        part = path.into();
        Object::Chart(rebind(&chart, &BTreeMap::from([(old, data)]))?)
    };
    let id = model.insert_slide_structure(page, rect, object)?;
    for bytes in notes.visible() {
        let place = Location::Source {
            part: part.clone(),
            bytes,
            object: Some(id),
        };
        model.report(DiagnosticKind::UnknownLayoutOption, place)?;
    }
    Ok(id)
}

fn plain(table: &Table) -> Result<()> {
    if table.grid().is_some()
        || !table.annotations().is_empty()
        || !table.filters().is_empty()
        || !table.pivots().is_empty()
        || !table.structured_tables().is_empty()
        || !table.formula_regions().is_empty()
        || table.number_formats().next().is_some()
        || table.print_settings() != &SheetPrintSettings::default()
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn table_xml(
    table: &Table,
    old: Option<Node<'_, '_>>,
    writer: &mut picture::Writer<'_, '_>,
) -> Result<String> {
    plain(table)?;
    if table.cells().any(|((r, c), cell)| {
        cell.style.is_some() || !matches!(table.cell_kind(r, c), CellKind::Blank | CellKind::Text)
    }) {
        return Err(Error::Unrepresentable);
    }
    writer.slide_table(table, old)
}

fn record_preview(frame: Node<'_, '_>, writer: &mut picture::Writer<'_, '_>, delta: isize) {
    for node in frame.children().filter(|n| n.has_tag_name((DRAW, "image"))) {
        writer
            .changes
            .record(raw(node), node.attribute((XLINK, "href")), delta);
    }
}

pub(in crate::odf) fn remove(
    frame: Node<'_, '_>,
    writer: &mut picture::Writer<'_, '_>,
) -> Result<()> {
    let body = payload(frame)?;
    if body.has_tag_name((DRAW, "object")) {
        writer
            .changes
            .record(raw(body), body.attribute((XLINK, "href")), -1);
    }
    record_preview(frame, writer, -1);
    Ok(())
}

fn create(
    after: &Model,
    id: ObjectId,
    writer: &mut picture::Writer<'_, '_>,
    z: Option<u64>,
    rect: SlideRect,
) -> Result<String> {
    let body = match after.object(id)? {
        Object::Table(table) => table_xml(table, None, writer)?,
        Object::Chart(chart) => {
            let version = odf::version(writer.root, writer.parts())?;
            let xml = charts::create(after, id, chart, version)
                .map_err(|error| crate::chart::on(error, id))?;
            let href = package::insert(writer, package::Origin::New(version), xml)?;
            let body = format!(
                r#"<draw:object xmlns:xlink="{XLINK}" xlink:type="simple" xlink:href="{href}" xlink:show="embed" xlink:actuate="onLoad"/>"#
            );
            writer.changes.record(&body, Some(&href), 1);
            body
        }
        _ => return Err(Error::Unrepresentable),
    };
    let mut attributes = z
        .map(|z| format!(r#" draw:z-index="{z}""#))
        .unwrap_or_default();
    let name = &after.slide_object_settings(id)?.name;
    if !name.is_empty() {
        attributes.push_str(&format!(r#" draw:name="{}""#, escape(name)?));
    }
    Ok(format!(
        r#"<draw:frame xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{attributes} svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}">{body}</draw:frame>"#,
        cm(rect.left_emu.into()),
        cm(rect.top_emu.into()),
        cm(rect.width_emu.into()),
        cm(rect.height_emu.into())
    ))
}

pub(in crate::odf) fn write(
    old: Option<(Node<'_, '_>, &Model, ObjectId)>,
    after: &Model,
    id: ObjectId,
    writer: &mut picture::Writer<'_, '_>,
    z: Option<u64>,
    edits: &mut Edits,
) -> Result<Option<String>> {
    let rect = after.slide_frame(id)?.ok_or(Error::Unrepresentable)?;
    if after.object_style(id)?.is_some() || after.drawing_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let Some((frame, before, source)) = old else {
        return create(after, id, writer, z, rect).map(Some);
    };
    let original = before.slide_frame(source)?.ok_or(Error::Unrepresentable)?;
    if bounds(frame)? != original {
        return Err(Error::Unrepresentable);
    }
    for (key, was, now) in [
        (
            "x",
            i128::from(original.left_emu),
            i128::from(rect.left_emu),
        ),
        ("y", i128::from(original.top_emu), i128::from(rect.top_emu)),
        (
            "width",
            i128::from(original.width_emu),
            i128::from(rect.width_emu),
        ),
        (
            "height",
            i128::from(original.height_emu),
            i128::from(rect.height_emu),
        ),
    ] {
        if was != now {
            attribute(frame, SVG, key, &cm(now), edits)?;
        }
    }
    let copy = source != id;
    if copy {
        record_preview(frame, writer, 1);
    }
    let body = payload(frame)?;
    match (before.object(source)?, after.object(id)?) {
        (Object::Table(a), Object::Table(b)) if body.has_tag_name((TABLE, "table")) => {
            if a != b {
                edits.replace(body.range(), table_xml(b, Some(body), writer)?);
            }
        }
        (Object::Chart(a), Object::Chart(b)) if body.has_tag_name((DRAW, "object")) => {
            let path = package::content(writer.parts(), body)?;
            let xml = charts::update(writer.parts().text(&path)?, (before, a), (after, b))
                .map_err(|error| crate::chart::on(error, id))?;
            if copy {
                let href = package::insert(writer, package::Origin::Copy(&path), xml)?;
                let mut local = Edits::default();
                attribute(body, XLINK, "href", &href, &mut local)?;
                let node = local.apply_node(body)?;
                writer.changes.record(&node, Some(&href), 1);
                edits.replace(body.range(), node);
            } else {
                package::update(writer, &path, xml)?;
            }
        }
        _ => return Err(Error::Unrepresentable),
    }
    Ok(None)
}
