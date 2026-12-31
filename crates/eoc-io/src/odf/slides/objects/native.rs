use super::*;
use crate::odf::XLINK;
use crate::odf::picture::Writer;
use crate::xml::parse;

fn extend(xml: &mut String, value: &str) -> Result<()> {
    if value.len() > MAX_EXPANDED_BYTES.saturating_sub(xml.len()) {
        return Err(Error::Limit);
    }
    xml.try_reserve(value.len()).map_err(|_| Error::Limit)?;
    xml.push_str(value);
    Ok(())
}

fn absolute(model: &Model, id: ObjectId) -> Result<(Drawing, transform::Turn)> {
    let (value, style) = transform::projected(model, id)?;
    Ok((value, turn(&style)))
}

fn turn(style: &DrawingStyle) -> transform::Turn {
    transform::Turn {
        angle: style.angle.rem_euclid(360 * 60_000),
        flip_x: style.flip_x,
        flip_y: style.flip_y,
    }
}

fn points(model: &Model, id: ObjectId) -> Result<[String; 4]> {
    let [[x1, y1], [x2, y2]] = model.connector_points(id)?;
    Ok([x1, y1, x2, y2].map(|n| cm(n.round() as i128)))
}

fn create(
    model: &Model,
    id: ObjectId,
    writer: &mut Writer<'_, '_>,
    z: Option<u64>,
    fragments: &mut BTreeMap<ObjectId, String>,
) -> Result<String> {
    if object_kind(model, id)? == Kind::Structured {
        return structured::write(None, model, id, writer, z, &mut Edits::default())?
            .ok_or(Error::Unrepresentable);
    }
    let z_index = z
        .map(|n| format!(r#" draw:z-index="{n}""#))
        .unwrap_or_default();
    match &drawing(model, id)?.shape {
        Shape::Group(members) => {
            let mut out = format!(r#"<draw:g xmlns:draw="{DRAW}"{z_index}>"#);
            for member in members {
                extend(
                    &mut out,
                    &fragments.remove(member).ok_or(Error::Unrepresentable)?,
                )?;
            }
            extend(&mut out, "</draw:g>")?;
            return Ok(out);
        }
        Shape::Connector { .. } => {
            let [x1, y1, x2, y2] = points(model, id)?;
            return Ok(format!(
                r#"<draw:connector xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{z_index} draw:type="line" svg:x1="{x1}" svg:y1="{y1}" svg:x2="{x2}" svg:y2="{y2}"/>"#
            ));
        }
        _ => {}
    }
    let (value, turn) = absolute(model, id)?;
    let (x, y, w, h) = bounds(&value);
    let xml = match &value.shape {
        Shape::Path(_) => return line::write(&value, turn, z),
        Shape::Picture(_) => writer.insert(&value, false, z)?,
        Shape::TextBox(text) => text_frame(bounds(&value), text, &z_index)?,
        Shape::Rectangle | Shape::Ellipse => {
            let tag = if matches!(value.shape, Shape::Rectangle) {
                "rect"
            } else {
                "ellipse"
            };
            format!(
                r#"<draw:{tag} xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{z_index} svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}"/>"#,
                cm(x.into()),
                cm(y.into()),
                cm(w.into()),
                cm(h.into())
            )
        }
        _ => return Err(Error::Unrepresentable),
    };
    if turn == transform::Turn::default() {
        return Ok(xml);
    }
    let parsed = parse(&xml)?;
    let mut edits = Edits::default();
    transform::patch(parsed.root_element(), bounds(&value), turn, &mut edits)?;
    edits.apply(&xml)
}

pub(in crate::odf::slides) fn new(
    model: &Model,
    roots: &[ObjectId],
    writer: &mut Writer<'_, '_>,
) -> Result<String> {
    let mut fragments = BTreeMap::new();
    for id in flatten(model, roots)?.into_iter().rev() {
        let xml = create(model, id, writer, None, &mut fragments)?;
        fragments.insert(id, xml);
    }
    let mut out = String::new();
    for id in roots {
        extend(
            &mut out,
            &fragments.remove(id).ok_or(Error::Unrepresentable)?,
        )?;
    }
    Ok(out)
}

fn shell(item: &Item<'_, '_>, deleting: bool) -> Result<()> {
    let frame = item.frame;
    if deleting {
        check(frame.attributes().all(|attr| {
            matches!(
                (attr.namespace(), attr.name()),
                (Some(DRAW), "id" | "name" | "z-index") | (Some(XML), "id")
            )
        }))?;
    }
    for node in frame.children().filter(Node::is_element) {
        if !graphical(&node) {
            anchors::verify(node, deleting)?;
            if deleting {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn link_delta(
    item: &Item<'_, '_>,
    model: &Model,
    id: ObjectId,
    count: isize,
    writer: &mut Writer<'_, '_>,
) -> Result<()> {
    if let Some(plugin) = slides::media::plugin(item.frame) {
        check(model.slide_media(id)?.is_some())?;
        let raw = &plugin.document().input_text()[plugin.range()];
        writer.link_delta(raw, count);
        writer.link_delta(
            plugin
                .attribute((XLINK, "href"))
                .ok_or(Error::Unrepresentable)?,
            count,
        );
    }
    let mut links = item
        .frame
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "event-listeners")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((PRESENTATION, "event-listener")))
        .chain((item.node != item.frame).then_some(item.node));
    if let Some(link) = links.next() {
        if model.show_action(id)?.is_some() {
            return check(link != item.node && links.next().is_none());
        }
        check(model.slide_link(id)?.is_some() && links.next().is_none())?;
        let href = link
            .attribute((XLINK, "href"))
            .ok_or(Error::Unrepresentable)?;
        check(
            href.starts_with('#')
                || href.starts_with("content.xml#")
                || href.starts_with("./content.xml#"),
        )?;
        if link == item.node {
            check(
                link.attributes()
                    .all(|a| a.namespace() == Some(XLINK) && matches!(a.name(), "type" | "href")),
            )?;
        }
        writer.link_delta(href, count);
    }
    Ok(())
}

fn replace(
    parent: Node<'_, '_>,
    slots: impl Iterator<Item = std::ops::Range<usize>>,
    children: &[ObjectId],
    fragments: &mut BTreeMap<ObjectId, String>,
    patch: &mut Edits,
) -> Result<()> {
    let mut next = children.iter();
    for range in slots {
        let xml = match next.next() {
            Some(id) => fragments.remove(id).ok_or(Error::Unrepresentable)?,
            None => String::new(),
        };
        if parent.document().input_text()[range.clone()] != xml {
            patch.replace(range, xml);
        }
    }
    let mut tail = String::new();
    for id in next {
        extend(
            &mut tail,
            &fragments.remove(id).ok_or(Error::Unrepresentable)?,
        )?;
    }
    if !tail.is_empty() {
        append(parent, tail, patch)?;
    }
    Ok(())
}

struct Existing<'a> {
    before: &'a Model,
    after: &'a Model,
    anchors: &'a mut anchors::References,
    fragments: BTreeMap<ObjectId, String>,
    inherited_z: BTreeSet<ObjectId>,
}

impl Existing<'_> {
    fn render(
        &mut self,
        item: &Item<'_, '_>,
        old_id: ObjectId,
        id: ObjectId,
        copy: bool,
        z: Option<u64>,
        writer: &mut Writer<'_, '_>,
    ) -> Result<String> {
        let frame = item.frame;
        check(
            object_kind(self.before, old_id)? == item.kind
                && object_kind(self.after, id)? == item.kind,
        )?;
        let mut edits = Edits::default();
        if copy {
            if item.kind == Kind::Group {
                shell(item, false)?;
                self.anchors.copy_anchors(frame, &mut edits)?;
            } else {
                self.anchors.copy(frame, &mut edits)?;
            }
            if item.kind == Kind::Image {
                writer.copy(frame)?;
            }
            link_delta(item, self.before, old_id, 1, writer)?;
        }
        if let Some(index) = z {
            attribute(frame, DRAW, "z-index", &index.to_string(), &mut edits)?;
        } else if self.inherited_z.contains(&id)
            && let Some(index) = frame.attribute_node((DRAW, "z-index"))
        {
            edits.replace(index.range(), String::new());
        }
        if item.kind == Kind::Structured {
            check(
                structured::write(
                    Some((frame, self.before, old_id)),
                    self.after,
                    id,
                    writer,
                    z,
                    &mut edits,
                )?
                .is_none(),
            )?;
            return edits.apply_node(item.node);
        }
        let old = drawing(self.before, old_id)?;
        let next = drawing(self.after, id)?;
        match &next.shape {
            Shape::Group(members) => {
                let slots = frame.children().filter(graphical).map(|n| n.range());
                replace(frame, slots, members, &mut self.fragments, &mut edits)?;
            }
            Shape::Path(_) => {
                let (value, style) = transform::projected(self.after, id)?;
                line::patch(frame, &value, turn(&style), style.stroke, &mut edits)?;
            }
            Shape::Connector { .. } => {
                if self.before.connector_points(old_id)? != self.after.connector_points(id)? {
                    check(
                        frame
                            .attribute((DRAW, "type"))
                            .is_none_or(|kind| kind == "line"),
                    )?;
                    check(
                        !frame.has_attribute((SVG, "d"))
                            && !frame.has_attribute((DRAW, "line-skew")),
                    )?;
                    for (key, val) in ["x1", "y1", "x2", "y2"]
                        .into_iter()
                        .zip(points(self.after, id)?)
                    {
                        attribute(frame, SVG, key, &val, &mut edits)?;
                    }
                }
            }
            _ => {
                let (value, turn) = absolute(self.after, id)?;
                if item.kind == Kind::Text
                    && self
                        .before
                        .box_design(old_id)?
                        .is_some_and(|d| d.inherit_frame)
                {
                    if !self.after.box_design(id)?.is_some_and(|d| d.inherit_frame)
                        || absolute(self.before, old_id)?.1 != turn
                    {
                        transform::write(frame, bounds(&value), turn, &mut edits)?;
                    }
                } else {
                    transform::patch(frame, bounds(&value), turn, &mut edits)?;
                }
                if let (Shape::TextBox(a), Shape::TextBox(b)) = (&old.shape, &next.shape) {
                    if a != b {
                        update(
                            frame,
                            text_box(frame).ok_or(Error::InvalidXml)?,
                            a,
                            b,
                            &mut edits,
                        )?;
                    }
                } else if item.kind == Kind::Image && old != &value {
                    writer.update(frame, old, &value, &mut edits)?;
                }
            }
        }
        edits.apply_node(item.node)
    }
}

pub(in crate::odf::slides) fn write(
    page: Node<'_, '_>,
    before: (&Model, &[ObjectId]),
    after: (&Model, &[ObjectId]),
    writer: &mut Writer<'_, '_>,
    edits: &mut Edits,
    anchors: &mut anchors::References,
    duplicate: bool,
) -> Result<()> {
    let (before, old) = before;
    let (after, new) = after;
    let source = flatten(before, old)?;
    let desired = flatten(after, new)?;
    let input = Items::collect(page, writer.parts(), |f| writer.source(f))?;
    check(input.entries.len() == source.len())?;
    let index: BTreeMap<_, _> = source.iter().copied().zip(0..).collect();
    let mut keep = BTreeSet::new();
    let mut bindings = BTreeMap::new();
    for &id in &desired {
        if index.contains_key(&id)
            || duplicate
                && after
                    .copy_source(id)
                    .is_some_and(|i| index.contains_key(&i))
        {
            let key = if index.contains_key(&id) {
                id
            } else {
                after.copy_source(id).ok_or(Error::Unrepresentable)?
            };
            if keep.insert(key) {
                bindings.insert(id, (key, false));
            }
        }
    }
    for &id in &desired {
        if !bindings.contains_key(&id)
            && let Some(old_id) = after.copy_source(id)
        {
            check(index.contains_key(&old_id))?;
            bindings.insert(id, (old_id, true));
        }
    }
    let roots = input
        .entries
        .iter()
        .filter(|item| item.parent.is_none())
        .map(|item| (item.frame, item.frame))
        .collect::<Vec<_>>();
    let positions = old.iter().copied().zip(0..).collect::<BTreeMap<_, _>>();
    let layers = new.iter().map(|id| {
        let binding = bindings.get(id);
        (
            binding.and_then(|(key, _)| positions.get(key).copied()),
            binding.is_some_and(|(_, copy)| *copy),
        )
    });
    let z = anchors.check_layers(page, &roots, &BTreeSet::new(), layers)?;
    if source != desired && !input.skipped.is_empty() {
        check(
            z.is_empty()
                && !input
                    .skipped
                    .iter()
                    .any(|n| n.has_attribute((DRAW, "z-index"))),
        )?;
    }
    let mut z: BTreeMap<_, _> = new.iter().copied().zip(z).collect();
    let mut inherited_z = BTreeSet::new();
    for &id in new {
        if bindings
            .get(&id)
            .is_some_and(|(key, _)| input.entries[index[key]].parent.is_some())
        {
            inherited_z.insert(id);
        }
    }
    for &group in &desired {
        let Object::Drawing(Drawing {
            shape: Shape::Group(members),
            ..
        }) = after.object(group)?
        else {
            continue;
        };
        let Some(&(original, _)) = bindings.get(&group) else {
            inherited_z.extend(members);
            continue;
        };
        let Shape::Group(previous) = &drawing(before, original)?.shape else {
            return Err(Error::Unrepresentable);
        };
        let old_members = previous
            .iter()
            .copied()
            .zip(0..)
            .collect::<BTreeMap<_, _>>();
        let mut frames = Vec::new();
        for member in previous {
            let item = &input.entries[index[member]];
            frames.push((item.frame, item.frame));
        }
        let order = members.iter().map(|id| {
            let old = bindings.get(id);
            let pos = old.and_then(|(key, _)| old_members.get(key).copied());
            if pos.is_none() {
                inherited_z.insert(*id);
            }
            (pos, old.is_some_and(|(_, copy)| *copy))
        });
        let node = input.entries[index[&original]].frame;
        let levels = anchors.check_layers(node, &frames, &BTreeSet::new(), order)?;
        z.extend(members.iter().copied().zip(levels));
    }
    let mut deleted = BTreeSet::new();
    for (i, (&old_id, item)) in source.iter().zip(&input.entries).enumerate() {
        if !keep.contains(&old_id) {
            if item.kind == Kind::Group {
                shell(item, true)?;
                for key in [object_id(item.frame), item.frame.attribute((DRAW, "name"))]
                    .into_iter()
                    .flatten()
                {
                    check(!anchors.referenced(key))?;
                }
            } else {
                deleted.insert(i);
            }
            if item.kind == Kind::Image {
                writer.remove(item.frame)?;
            } else if item.kind == Kind::Structured {
                structured::remove(item.frame, writer)?;
            }
            link_delta(item, before, old_id, -1, writer)?;
        }
    }
    if !deleted.is_empty() {
        let frames = input
            .entries
            .iter()
            .map(|item| (item.frame, item.frame))
            .collect::<Vec<_>>();
        anchors.check_layers(page, &frames, &deleted, std::iter::empty())?;
    }
    let mut render = Existing {
        before,
        after,
        anchors,
        fragments: BTreeMap::new(),
        inherited_z,
    };
    for id in desired.into_iter().rev() {
        let xml = if let Some(&(key, copy)) = bindings.get(&id) {
            let item = &input.entries[index[&key]];
            render.render(item, key, id, copy, z.get(&id).copied(), writer)?
        } else {
            create(
                after,
                id,
                writer,
                z.get(&id).copied(),
                &mut render.fragments,
            )?
        };
        render.fragments.insert(id, xml);
    }
    let ranges = input
        .entries
        .iter()
        .filter(|item| item.parent.is_none())
        .map(|item| item.node.range());
    replace(page, ranges, new, &mut render.fragments, edits)
}
