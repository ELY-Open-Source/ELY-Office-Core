use super::*;
use crate::odf::{self, STYLES, slides::anchors};

use eoc_model::{Drawing, Shape};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

pub(super) fn is_frame(node: Node<'_, '_>) -> bool {
    node.has_tag_name((DRAW, "frame")) && node.children().any(|n| n.has_tag_name((DRAW, "image")))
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
    drawing: Drawing,
    reader: &picture::Reader<'_, '_>,
    blocked: bool,
) -> Result<()> {
    let id = model.insert(Object::Drawing(drawing))?;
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
    if blocked {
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
) -> Result<(picture::Changes, Vec<ObjectId>)> {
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
    let mut original = Vec::new();
    let mut ids = before.order().iter().copied();
    let mut attached = BTreeMap::<ObjectId, Vec<ObjectId>>::new();
    let mut images = BTreeMap::new();
    let mut inline = BTreeSet::new();
    let restricted = runs::restricted(body);
    let mut sources = Vec::new();
    for p in units(body) {
        let id = ids.next().ok_or(Error::InvalidPackage)?;
        let mut selected = Vec::new();
        for frame in frames(p) {
            if let Some(object) = writer.source(frame)? {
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
            if drawing(before, image)? != &old {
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
            anchors::verify(frame, true)?;
            writer.remove(frame)?;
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
            let Some((source, node)) = origin else {
                return match after.object(id)? {
                    Object::Paragraph(value) => text::paragraph(value),
                    Object::Drawing(_) => {
                        let image = writer.insert(drawing(after, id)?, true, None)?;
                        Ok(format!(r#"<text:p xmlns:text="{TEXT}">{image}</text:p>"#))
                    }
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
                    writer.copy(frame)?;
                }
                writer.update(
                    frame,
                    drawing(before, source)?,
                    drawing(after, id)?,
                    &mut local,
                )?;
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
                            writer.update(
                                frame,
                                drawing(before, image)?,
                                drawing(after, image)?,
                                &mut local,
                            )?;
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
    Ok((writer.finish(edits)?, target))
}
