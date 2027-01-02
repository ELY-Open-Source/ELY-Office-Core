use super::*;
use crate::Parts;
use crate::odf::{STYLES, TEXT, body, pages::Names, verify};
use crate::xml::parse;
use eoc_model::SlideId;

pub(in crate::odf) fn changed(before: &Model, after: &Model) -> Result<bool> {
    for &id in after.order() {
        let Some(old) = source(before, after, id) else {
            if after.slide_object_settings(id)? != &SlideObjectSettings::default()
                || after.drawing_style(id)?.is_some()
                || matches!(
                    after.object(id)?,
                    Object::Drawing(Drawing {
                        shape: Shape::Connector { .. } | Shape::Group(_),
                        ..
                    })
                )
            {
                return Ok(true);
            }
            continue;
        };
        if before.slide_object_settings(old)? != after.slide_object_settings(id)?
            || before.drawing_style(old)? != after.drawing_style(id)?
            || matches!(
                after.object(id)?,
                Object::Drawing(Drawing {
                    shape: Shape::Connector { .. } | Shape::Group(_),
                    ..
                })
            ) && before.object(old)? != after.object(id)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn bind(
    frame: Node<'_, '_>,
    names: &mut Names,
    refs: &anchors::References,
    edits: &mut Edits,
) -> Result<String> {
    if let Some(id) = object_id(frame) {
        check(!id.is_empty())?;
        return Ok(id.to_owned());
    }
    let id = loop {
        let name = names.fresh("eocShape")?;
        if !refs.referenced(&name) {
            break name;
        }
    };
    let range = frame.range();
    let at = range.start
        + frame.document().input_text()[range]
            .find([' ', '\t', '\r', '\n', '/', '>'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(at..at, ids(frame, &id));
    Ok(id)
}

/// The name of an object or paragraph. PowerPoint finds it only by the older attribute.
pub(in crate::odf::slides) fn ids(node: Node<'_, '_>, name: &str) -> String {
    let source = &node.document().input_text()[node.range()];
    let older = matches!(node.tag_name().namespace(), Some(DRAW | TEXT));
    match source[1..].split_once(':').filter(|_| older) {
        Some((prefix, _)) if prefix.chars().all(char::is_alphanumeric) => {
            format!(r#" xml:id="{name}" {prefix}:id="{name}""#)
        }
        _ => format!(r#" xml:id="{name}""#),
    }
}

fn connect(
    model: &Model,
    frames: &BTreeMap<ObjectId, Node<'_, '_>>,
    names: &mut Names,
    refs: &anchors::References,
    edits: &mut Edits,
    altered: &mut BTreeSet<String>,
) -> Result<()> {
    let mut endpoints = BTreeMap::new();
    for (&id, &frame) in frames {
        let Object::Drawing(Drawing {
            shape: Shape::Connector { start, end },
            ..
        }) = model.object(id)?
        else {
            continue;
        };
        let sites = model.slide_object_settings(id)?.connection;
        for (i, (key, &target)) in [("start-shape", start), ("end-shape", end)]
            .into_iter()
            .enumerate()
        {
            let node = *frames.get(&target).ok_or(Error::Unrepresentable)?;
            check(matches!(
                object_kind(model, target)?,
                Kind::Text | Kind::Image | Kind::Rectangle | Kind::Ellipse
            ))?;
            let value = match endpoints.entry(target) {
                std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
                std::collections::btree_map::Entry::Vacant(v) => {
                    let key = bind(node, names, refs, edits)?;
                    if object_id(node).is_none() {
                        altered.insert(key.clone());
                    }
                    v.insert(key)
                }
            };
            let moved = frame.attribute((DRAW, key)) != Some(value.as_str());
            let glue = ["start-glue-point", "end-glue-point"][i];
            let shape = drawing(model, target)?;
            let old = glue::read(frame, glue, shape)?;
            if !moved && old == sites[i] {
                continue;
            }
            check(!frame.has_attribute((SVG, "d")) && !frame.has_attribute((DRAW, "line-skew")))?;
            if moved {
                attribute(frame, DRAW, key, value, edits)?;
            }
            match (sites[i], frame.attribute_node((DRAW, glue))) {
                (Some(site), _) => {
                    let number = glue::number(site, shape, node)?;
                    attribute(frame, DRAW, glue, &number, edits)?;
                }
                (None, Some(stored)) => edits.replace(stored.range(), String::new()),
                (None, None) => {}
            }
        }
    }
    Ok(())
}

fn hidden_layer(
    page: Node<'_, '_>,
    global: Option<Node<'_, '_>>,
    name: &str,
    edits: &mut Edits,
    style_edits: &mut Edits,
) -> Result<()> {
    let layer =
        format!(r#"<draw:layer xmlns:draw="{DRAW}" draw:name="{name}" draw:display="none"/>"#);
    if let Some(set) = page
        .children()
        .find(|n| n.has_tag_name((DRAW, "layer-set")))
    {
        edits.append(set, layer)?;
    } else if let Some(set) = global {
        style_edits.append(set, layer)?;
    } else {
        let at = page
            .first_element_child()
            .ok_or(Error::Unrepresentable)?
            .range()
            .start;
        edits.replace(
            at..at,
            format!(r#"<draw:layer-set xmlns:draw="{DRAW}">{layer}</draw:layer-set>"#),
        );
    }
    Ok(())
}

pub(in crate::odf) fn finish(
    parts: &mut Parts,
    before: &Model,
    after: &Model,
    ids: &[SlideId],
    names: &mut Names,
) -> Result<()> {
    let xml = parts.text(CONTENT)?;
    let content = parse(xml)?;
    let root = content.root_element();
    let style_xml = parts.text(STYLES)?;
    let styles = parse(style_xml)?;
    let style_root = styles.root_element();
    let presentation = body(root, DocumentApp::Show)?;
    let pages: Vec<_> = units(presentation, DocumentApp::Show).collect();
    check(pages.len() == ids.len())?;
    let objects = after.page_objects()?;
    let mut reader = picture::Reader::new(parts, root, Some(style_root))?;
    let global = style_root
        .children()
        .find(|n| n.has_tag_name((OFFICE, "master-styles")))
        .and_then(|node| {
            node.children()
                .find(|n| n.has_tag_name((DRAW, "layer-set")))
        });
    let graphics = graphic_styles(root, Some(style_root));
    let mut altered = BTreeSet::new();
    let mut edits = Edits::default();
    let mut style_edits = Edits::default();
    let mut automatic = String::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut global_hidden = None;
    let refs = anchors::References::read(presentation)?;
    names.reserve(root);
    names.reserve(style_root);
    for (page, slide) in pages.into_iter().zip(ids) {
        let Some(ids) = objects.get(slide) else {
            continue;
        };
        let ordered = layer_ids(after, ids)?;
        let found = Items::scan(page, parts, true, |f| reader.read(f, &mut remaining))?;
        check(ordered.len() == found.entries.len())?;
        let mut frames = BTreeMap::new();
        let mut local_hidden = None;
        for (&id, item) in ordered.iter().zip(&found.entries) {
            let frame = item.frame;
            check(object_kind(after, id)? == item.kind)?;
            frames.insert(id, frame);
            let old = source(before, after, id);
            let previous = old
                .map(|object| before.slide_object_settings(object))
                .transpose()?
                .cloned()
                .unwrap_or_default();
            let current = after.slide_object_settings(id)?;
            if previous.name != current.name {
                for label in [frame.attribute((DRAW, "name")), Some(current.name.as_str())]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty())
                {
                    check(!refs.referenced(label))?;
                    altered.insert(label.to_owned());
                }
                if current.name.is_empty() {
                    if let Some(attr) = frame.attribute_node((DRAW, "name")) {
                        edits.replace(attr.range(), String::new());
                    }
                } else {
                    attribute(frame, DRAW, "name", &current.name, &mut edits)?;
                }
            }
            // OpenDocument has no shape without a place, so one is hidden there.
            let hidden = |model: &Model, id| -> Result<bool> {
                Ok(model.slide_object_settings(id)?.hidden
                    || model.box_design(id)?.is_some_and(|design| design.frameless))
            };
            let concealed = hidden(after, id)?;
            if old.map_or(Ok(false), |old| hidden(before, old))? != concealed {
                if concealed {
                    let share = global.is_some()
                        && !page.children().any(|n| n.has_tag_name((DRAW, "layer-set")));
                    let slot = if share {
                        &mut global_hidden
                    } else {
                        &mut local_hidden
                    };
                    if slot.is_none() {
                        let name = names.fresh("eocLayer")?;
                        hidden_layer(page, global, &name, &mut edits, &mut style_edits)?;
                        *slot = Some(name);
                    }
                    attribute(
                        frame,
                        DRAW,
                        "layer",
                        slot.as_deref().ok_or(Error::Unrepresentable)?,
                        &mut edits,
                    )?;
                } else if let Some(layer) = frame.attribute_node((DRAW, "layer")) {
                    edits.replace(layer.range(), String::new());
                }
            }
            let next = if matches!(item.kind, Kind::Line | Kind::Group | Kind::Structured) {
                after.drawing_style(id)?.cloned().unwrap_or_default()
            } else {
                transform::projected(after, id)?.1
            };
            let prior = old
                .map(|old_id| before.drawing_style(old_id))
                .transpose()?
                .flatten()
                .cloned()
                .unwrap_or_default();
            let new_locks = (current.lock_position, current.lock_size);
            let old_locks = (previous.lock_position, previous.lock_size);
            let properties = paint::properties(
                &prior,
                &next,
                item.kind == Kind::Image,
                old_locks,
                new_locks,
            )?;
            if !properties.is_empty() {
                let name = names.fresh("eocGraphic")?;
                let extra = paint::style(frame, &graphics, &name, properties, &mut edits)?;
                if extra.len() > MAX_EXPANDED_BYTES.saturating_sub(automatic.len()) {
                    return Err(Error::Limit);
                }
                automatic.push_str(&extra);
            }
        }
        connect(after, &frames, names, &refs, &mut edits, &mut altered)?;
    }
    if !altered.is_empty() {
        let altered = altered.iter().map(String::as_str).collect::<BTreeSet<_>>();
        verify::verify_targets(root, &altered, true)?;
        for name in parts
            .names()
            .filter(|s| *s != CONTENT && (s.ends_with(".xml") || s.ends_with(".rdf")))
        {
            verify::verify_targets(parse(parts.text(name)?)?.root_element(), &altered, false)?;
        }
    }
    if !automatic.is_empty() {
        if let Some(styles) = root
            .children()
            .find(|n| n.has_tag_name((OFFICE, "automatic-styles")))
        {
            edits.append(styles, automatic)?;
        } else {
            let at = presentation
                .parent_element()
                .ok_or(Error::InvalidXml)?
                .range()
                .start;
            edits.replace(
                at..at,
                format!(
                    r#"<o:automatic-styles xmlns:o="{OFFICE}">{automatic}</o:automatic-styles>"#
                ),
            );
        }
    }
    let new_xml = edits.apply(xml)?;
    let new_styles = style_edits.apply(style_xml)?;
    drop(reader);
    let update_styles = new_styles != style_xml;
    parts.set(CONTENT, new_xml)?;
    if update_styles {
        parts.set(STYLES, new_styles)?;
    }
    Ok(())
}
