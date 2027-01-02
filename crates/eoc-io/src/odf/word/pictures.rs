use super::*;
use crate::odf::{self, STYLES, slides::anchors};

use eoc_model::{Drawing, Equation, Shape};
use std::collections::{BTreeMap, BTreeSet};

pub(super) mod place;
#[cfg(test)]
mod tests;

pub(super) fn is_frame(node: Node<'_, '_>) -> bool {
    node.has_tag_name((DRAW, "frame"))
        && node
            .children()
            .any(|n| n.has_tag_name((DRAW, "image")) || n.has_tag_name((DRAW, "object")))
}

pub(super) fn frames<'a, 'i>(p: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    p.descendants().filter(move |n| {
        is_frame(*n)
            && n.ancestors()
                .skip(1)
                .take_while(|a| *a != p)
                .all(|a| a.has_tag_name((TEXT, "span")) || a.has_tag_name((TEXT, "a")))
    })
}

pub(super) fn standalone(p: Node<'_, '_>, frame: Node<'_, '_>) -> bool {
    p.has_tag_name((TEXT, "p"))
        && p.children()
            .all(|n| n == frame || (n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())))
}

pub(super) fn insert(
    model: &mut Model,
    frame: Node<'_, '_>,
    object: Object,
    anchor: Option<(ObjectId, usize)>,
    reader: &picture::Reader<'_, '_>,
    blocked: bool,
) -> Result<()> {
    let preview = matches!(object, Object::Equation(_))
        && frame.children().any(|n| n.has_tag_name((DRAW, "image")));
    let id = model.insert(object)?;
    let unsupported = if matches!(model.object(id)?, Object::Drawing(_)) {
        let layout = reader.word_layout(frame);
        if let Some(layout) = layout {
            model.set_picture_layout(id, layout.clone())?;
        }
        if let Some((paragraph, byte)) = anchor {
            model.set_picture_anchor(id, paragraph, byte)?;
        }
        layout.is_none()
    } else {
        false
    };
    let mut report = |kind| {
        model.report(
            kind,
            Location::Source {
                part: Arc::from(CONTENT),
                bytes: frame.range(),
                object: Some(id),
            },
        )
    };
    if protected(frame)? {
        report(DiagnosticKind::ProtectedRegion)?;
    }
    if blocked || preview || unsupported {
        report(DiagnosticKind::UnsupportedObject)?;
    }
    if let Some(kind) = reader.protection(frame) {
        report(kind)?;
    }
    Ok(())
}

fn drawing(model: &Model, id: ObjectId) -> Result<&Drawing> {
    let Object::Drawing(value) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if !matches!(value.shape, Shape::Picture(_)) || model.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(value)
}

fn equation(model: &Model, id: ObjectId) -> Result<&Equation> {
    match model.object(id)? {
        Object::Equation(value) if model.object_style(id)?.is_none() => Ok(value),
        _ => Err(Error::Unrepresentable),
    }
}

fn editable_image(p: Node<'_, '_>) -> bool {
    p.attributes()
        .all(|a| a.namespace() == Some(TEXT) && matches!(a.name(), "style-name" | "class-names"))
}

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
    parts: &Parts,
    out: &mut Parts,
) -> Result<Written> {
    let root = body.document().root_element();
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let styles = parts
        .contains(STYLES)
        .then(|| odf::styles(parts, version))
        .transpose()?;
    let mut writer = picture::Writer::new(
        parts,
        out,
        root,
        styles.as_ref().map(|doc| doc.root_element()),
    )?;
    let mut tables = table::Writer::new(root)?;
    let mut formulas = equations::Reader::new(parts);
    let mut formula_writer = equations::Writer::new(parts);
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let mut original = Vec::new();
    let mut ids = before.order().iter().copied();
    let mut attached = BTreeMap::<ObjectId, Vec<ObjectId>>::new();
    let mut images = BTreeMap::new();
    let mut inline = BTreeSet::new();
    let restricted = runs::restricted(body);
    let mut sources = Vec::new();
    let skipped = order::opaque_blocks(before, CONTENT);
    for p in body_units(body) {
        if p.has_tag_name((TABLE, "table")) {
            if skipped.contains(&p.range().start) {
                continue;
            }
            let id = ids.next().ok_or(Error::InvalidPackage)?;
            if !matches!(before.object(id)?, Object::Table(_)) {
                return Err(Error::InvalidPackage);
            }
            original.push(id);
            sources.push(order::SourceParagraph {
                node: p,
                fixed: protected(p)? || runs::intersects(&restricted, p),
                repeatable: !p.has_attribute((TABLE, "name")),
                removable: false,
                entry: None,
            });
            continue;
        }
        let id = ids.next().ok_or(Error::InvalidPackage)?;
        let mut selected = Vec::new();
        for frame in frames(p) {
            let value = if equations::has_object(frame) {
                formulas.read(frame, &mut remaining)?.map(Object::Equation)
            } else {
                writer.source(frame)?.map(Object::Drawing)
            };
            if let Some(object) = value {
                selected.push((frame, object));
            }
        }
        original.push(id);
        let single = selected.len() == 1 && standalone(p, selected[0].0);
        if !single {
            paragraph(before, id)?;
        }
        let anchored = !selected.is_empty() && !single;
        for (frame, old) in selected {
            let image = if single {
                id
            } else {
                let image = ids.next().ok_or(Error::InvalidPackage)?;
                inline.insert(image);
                attached.entry(id).or_default().push(image);
                image
            };
            if before.object(image)? != &old {
                return Err(Error::Unrepresentable);
            }
            images.insert(image, frame);
        }
        let fixed = protected(p)?
            || runs::intersects(&restricted, p)
            || anchored
            || p.descendants().any(|n| {
                n.tag_name().namespace() == Some(TEXT)
                    && !matches!(
                        n.tag_name().name(),
                        "p" | "h" | "span" | "s" | "tab" | "line-break"
                    )
            });
        sources.push(order::SourceParagraph {
            node: p,
            fixed,
            repeatable: if single {
                editable_image(p)
            } else {
                repeatable(p)
            },
            removable: false,
            entry: super::references::contents::entry(p),
        });
    }
    if ids.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    let target = after
        .order()
        .iter()
        .copied()
        .filter(|id| !inline.contains(id))
        .collect::<Vec<_>>();
    let mut changed = BTreeSet::new();
    let mut removed = BTreeSet::new();
    order::check_anchors(before, after, &attached, &mut removed, &mut changed)?;
    for (&id, &frame) in &images {
        if matches!(
            after.object(id),
            Err(eoc_model::ModelError::MissingObject(_))
        ) {
            if equations::has_object(frame) {
                formula_writer.remove(frame)?;
            } else {
                anchors::verify(frame, true)?;
                writer.remove(frame)?;
            }
        }
    }
    let old = order::Sequence {
        model: before,
        units: &original,
        changed: None,
    };
    let new = order::Sequence {
        model: after,
        units: &target,
        changed: Some(&changed),
    };
    order::write(
        body,
        None,
        sources.into_iter(),
        old,
        new,
        edits,
        |origin, id| {
            if let Object::Table(_) = after.object(id)? {
                if let Some((source, node)) = origin {
                    if !node.has_tag_name((TABLE, "table")) {
                        return Err(Error::Unrepresentable);
                    }
                    if before.object(source)? == after.object(id)? {
                        return Ok(node.document().input_text()[node.range()].to_owned());
                    }
                }
                let grid = after.plain_table(id).map_err(|error| match error {
                    eoc_model::ModelError::CellContent(_) => Error::Unrepresentable,
                    other => other.into(),
                })?;
                return tables.write(&grid, origin.map(|(_, node)| node));
            }
            let Some((source, node)) = origin else {
                return match after.object(id)? {
                    Object::Paragraph(value) => text::paragraph(value),
                    Object::Drawing(_) => {
                        let image =
                            writer.insert_word(drawing(after, id)?, after.picture_layout(id)?)?;
                        Ok(format!(r#"<text:p xmlns:text="{TEXT}">{image}</text:p>"#))
                    }
                    Object::Equation(_) => formula_writer.insert(equation(after, id)?),
                    _ => Err(Error::Unrepresentable),
                };
            };
            let mut local = Edits::default();
            if let Some(&frame) = images.get(&source) {
                if source != id {
                    anchors::verify(frame, false)?;
                    if frame
                        .attributes()
                        .any(|a| matches!(a.name(), "id" | "name" | "z-index"))
                    {
                        return Err(Error::Unrepresentable);
                    }
                }
                if equations::has_object(frame) {
                    formula_writer.update(
                        frame,
                        equation(before, source)?,
                        equation(after, id)?,
                        source != id,
                        &mut local,
                    )?;
                } else {
                    if source != id {
                        writer.copy(frame)?;
                    }
                    writer.update_word(
                        frame,
                        (drawing(before, source)?, before.picture_layout(source)?),
                        (drawing(after, id)?, after.picture_layout(id)?),
                        &mut local,
                    )?;
                }
            } else {
                patch(before, after, source, id, node, &restricted, &mut local)?;
                if let Some(members) = attached.get(&source) {
                    if source != id {
                        return Err(Error::Unrepresentable);
                    }
                    let mut retained = 0;
                    for &image in members {
                        let frame = images[&image];
                        if removed.contains(&image) {
                            local.replace(frame.range(), String::new());
                        } else {
                            retained += 1;
                            if equations::has_object(frame) {
                                formula_writer.update(
                                    frame,
                                    equation(before, image)?,
                                    equation(after, image)?,
                                    false,
                                    &mut local,
                                )?;
                            } else {
                                writer.update_word(
                                    frame,
                                    (drawing(before, image)?, before.picture_layout(image)?),
                                    (drawing(after, image)?, after.picture_layout(image)?),
                                    &mut local,
                                )?;
                            }
                        }
                    }
                    if retained == 1
                        && (members.len() > 1 || !paragraph(before, source)?.is_empty())
                        && node
                            .children()
                            .all(|n| n.is_text() || text::plain(n) || is_frame(n))
                        && paragraph(after, id)?.is_empty()
                        && node.has_tag_name((TEXT, "p"))
                    {
                        local.append(node, format!(r#"<text:span xmlns:text="{TEXT}"/>"#))?;
                    }
                }
            }
            local.apply_node(node)
        },
    )?;
    let changes = writer.finish(edits)?;
    let ids = target
        .into_iter()
        .filter(|&id| !matches!(after.object(id), Ok(Object::Table(_))))
        .collect();
    Ok(Written {
        changes: formula_writer.finish(out, changes)?,
        ids,
        tables,
    })
}
