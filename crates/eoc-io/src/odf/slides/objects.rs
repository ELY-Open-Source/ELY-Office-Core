use super::*;
use crate::odf::{pages::attribute, slides};
use eoc_model::{ConnectionSite, DrawingStyle, SlideObjectSettings, SlideRect};

pub(in crate::odf) mod figure;
mod finish;
mod glue;
pub(crate) use glue::numbered;
mod line;
pub(super) mod native;
mod paint;
pub(super) mod transform;
pub(in crate::odf::slides) use finish::ids;
pub(in crate::odf) use finish::{changed, finish};
#[cfg(test)]
mod tests;

const XML: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::odf) enum Kind {
    Text,
    Image,
    Rectangle,
    Ellipse,
    Group,
    Line,
    Path,
    Structured,
}

pub(in crate::odf) struct Item<'a, 'i> {
    pub node: Node<'a, 'i>,
    pub frame: Node<'a, 'i>,
    pub kind: Kind,
    pub parent: Option<usize>,
    content: Option<Drawing>,
}

pub(in crate::odf) struct Items<'a, 'i> {
    pub entries: Vec<Item<'a, 'i>>,
    skipped: Vec<Node<'a, 'i>>,
}

fn graphical(node: &Node<'_, '_>) -> bool {
    node.tag_name().namespace() == Some(DRAW) && !node.has_tag_name((DRAW, "layer-set"))
        || node.has_tag_name((DR3D, "scene"))
}

fn object_id<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((XML, "id"))
        .or_else(|| node.attribute((DRAW, "id")))
}

impl<'a, 'i> Items<'a, 'i> {
    pub(in crate::odf) fn collect(
        page: Node<'a, 'i>,
        parts: &crate::Parts,
        image: impl FnMut(Node<'a, 'i>) -> Result<Option<Drawing>>,
    ) -> Result<Self> {
        Self::scan(page, parts, false, image)
    }

    fn scan(
        page: Node<'a, 'i>,
        parts: &crate::Parts,
        attaching: bool,
        mut image: impl FnMut(Node<'a, 'i>) -> Result<Option<Drawing>>,
    ) -> Result<Self> {
        let mut result = Self {
            entries: Vec::new(),
            skipped: Vec::new(),
        };
        for node in page.children().filter(graphical) {
            let start = result.entries.len();
            let mut stack = vec![(node, None, 0)];
            while let Some((element, parent, depth)) = stack.pop() {
                if depth >= 64 {
                    return Err(Error::Limit);
                }
                let frame = linked_frame(element);
                let mut content = None;
                let kind = if text_box(frame).is_some() {
                    Some(Kind::Text)
                } else if parent.is_none()
                    && frame.has_tag_name((DRAW, "frame"))
                    && structured::kind(frame, parts)?
                {
                    Some(Kind::Structured)
                } else if super::media::placeholder(frame) {
                    Some(Kind::Rectangle)
                } else if frame.has_tag_name((DRAW, "frame")) {
                    content = image(frame)?;
                    content.as_ref().map(|_| Kind::Image)
                } else if frame.has_tag_name((DRAW, "g"))
                    && !frame.has_attribute((DRAW, "transform"))
                {
                    let children = frame.children().filter(graphical).collect::<Vec<_>>();
                    let index = result.entries.len();
                    let valid = !children.is_empty();
                    stack.extend(
                        children
                            .into_iter()
                            .rev()
                            .map(|n| (n, Some(index), depth + 1)),
                    );
                    valid.then_some(Kind::Group)
                } else if frame.has_tag_name((DRAW, "connector"))
                    && (frame.has_attribute((DRAW, "start-shape"))
                        && frame.has_attribute((DRAW, "end-shape"))
                        || attaching
                            && frame.attribute((DRAW, "type")) == Some("line")
                            && !frame.has_attribute((DRAW, "start-shape"))
                            && !frame.has_attribute((DRAW, "end-shape")))
                    && !frame.has_attribute((DRAW, "transform"))
                {
                    Some(Kind::Line)
                } else if frame.tag_name().namespace() == Some(DRAW)
                    && matches!(frame.tag_name().name(), "path" | "line")
                    && !frame.children().any(paragraph)
                {
                    match line::read(frame) {
                        Ok(value) => {
                            content = Some(value);
                            Some(Kind::Path)
                        }
                        Err(Error::Unsupported) => None,
                        Err(error) => return Err(error),
                    }
                } else if frame.tag_name().namespace() == Some(DRAW)
                    && matches!(frame.tag_name().name(), "rect" | "ellipse")
                    && !frame.has_attribute((DRAW, "corner-radius"))
                    && !frame.children().any(paragraph)
                    && frame
                        .attribute((DRAW, "kind"))
                        .is_none_or(|kind| kind == "full")
                {
                    match geometry(frame) {
                        Ok((_, _, 0, _) | (_, _, _, 0)) => None,
                        Ok(_) if frame.has_tag_name((DRAW, "rect")) => Some(Kind::Rectangle),
                        Ok(_) => Some(Kind::Ellipse),
                        Err(Error::Unsupported) => None,
                        Err(error) => return Err(error),
                    }
                } else {
                    None
                };
                let Some(kind) = kind else {
                    result.entries.truncate(start);
                    result.skipped.push(node);
                    break;
                };
                result.entries.push(Item {
                    node: element,
                    frame,
                    kind,
                    parent,
                    content,
                });
            }
        }
        result.keep_bound_connectors(attaching);
        Ok(result)
    }

    fn keep_bound_connectors(&mut self, attaching: bool) {
        if !self.entries.iter().any(|entry| entry.kind == Kind::Line) {
            return;
        }
        let mut root = 0;
        let mut roots = Vec::new();
        let mut keys = BTreeMap::new();
        for (i, item) in self.entries.iter().enumerate() {
            if item.parent.is_none() {
                root = i;
            }
            roots.push(root);
            if let Some(id) = object_id(item.frame) {
                keys.entry(id)
                    .and_modify(|key| *key = None)
                    .or_insert(Some(i));
            }
        }
        let mut dependents = BTreeMap::<usize, Vec<usize>>::new();
        let mut bad = Vec::new();
        for (i, item) in self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind == Kind::Line)
        {
            let endpoint = |name: &str| {
                item.frame
                    .attribute((DRAW, name))
                    .and_then(|key| keys.get(key).copied().flatten())
            };
            if attaching && !item.frame.has_attribute((DRAW, "start-shape")) {
                continue;
            }
            match (endpoint("start-shape"), endpoint("end-shape")) {
                (Some(a), Some(b))
                    if a != b
                        && [a, b].iter().all(|&k| {
                            matches!(
                                self.entries[k].kind,
                                Kind::Rectangle | Kind::Ellipse | Kind::Image | Kind::Text
                            )
                        }) =>
                {
                    for k in [a, b] {
                        if roots[i] != roots[k] {
                            dependents.entry(roots[k]).or_default().push(roots[i]);
                        }
                    }
                }
                _ => bad.push(roots[i]),
            }
        }
        if bad.is_empty() {
            return;
        }
        let mut removed = BTreeSet::new();
        while let Some(root) = bad.pop() {
            if removed.insert(root) {
                self.skipped.push(self.entries[root].node);
                if let Some(affected) = dependents.remove(&root) {
                    bad.extend(affected);
                }
            }
        }
        let mut mapped = Vec::with_capacity(self.entries.len());
        for (mut entry, root) in std::mem::take(&mut self.entries).into_iter().zip(roots) {
            mapped.push(self.entries.len());
            if !removed.contains(&root) {
                entry.parent = entry.parent.map(|parent| mapped[parent]);
                self.entries.push(entry);
            }
        }
    }
}

fn leaf(frame: Node<'_, '_>, shape: Shape) -> Result<Drawing> {
    let (left_emu, top_emu, width_emu, height_emu) = geometry(frame)?;
    Ok(Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape,
    })
}

fn at(bounds: SlideRect, shape: Shape) -> Drawing {
    Drawing {
        left_emu: bounds.left_emu,
        top_emu: bounds.top_emu,
        width_emu: bounds.width_emu,
        height_emu: bounds.height_emu,
        shape,
    }
}

fn enclosing(old: SlideRect, next: SlideRect) -> SlideRect {
    let x = old.left_emu.min(next.left_emu);
    let y = old.top_emu.min(next.top_emu);
    let right = (old.left_emu + old.width_emu as i64).max(next.left_emu + next.width_emu as i64);
    let bottom = (old.top_emu + old.height_emu as i64).max(next.top_emu + next.height_emu as i64);
    SlideRect {
        left_emu: x,
        top_emu: y,
        width_emu: (right - x) as u64,
        height_emu: (bottom - y) as u64,
    }
}

pub(super) struct Loader<'a, 'i> {
    pub fonts: text::Fonts<'a, 'i>,
    pub pictures: picture::Reader<'a, 'i>,
    pub targets: BTreeSet<&'a str>,
    pub styles: GraphicStyles<'a, 'i>,
}

impl Loader<'_, '_> {
    pub(super) fn page<'a, 'i>(
        &mut self,
        page: Node<'a, 'i>,
        layers: Option<Node<'_, '_>>,
        model: &mut Model,
        remaining: &mut usize,
        frames: &mut Vec<(Node<'a, 'i>, ObjectId)>,
    ) -> Result<()> {
        let mut items = Items::collect(page, self.pictures.parts, |frame| {
            self.pictures.read(frame, remaining)
        })?;
        let mut ids = Vec::with_capacity(items.entries.len());
        let mut handles = BTreeMap::new();
        let mut children = BTreeMap::<usize, Vec<ObjectId>>::new();
        let mut settings = Vec::new();
        for item in &mut items.entries {
            let frame = item.frame;
            let turn = transform::read(frame, (0, 0, 1, 1))?.1;
            let style = if item.kind == Kind::Structured {
                DrawingStyle::default()
            } else {
                paint::read(frame, &self.styles, turn)
            };
            let id = if let Some(container) = text_box(frame) {
                read_box(frame, container, &self.fonts, model, remaining)?
            } else if item.kind == Kind::Structured {
                structured::read(frame, model, self.pictures.parts, remaining)?
            } else {
                let mut drawing = match item.kind {
                    Kind::Image | Kind::Path => item.content.take().ok_or(Error::InvalidPackage)?,
                    Kind::Rectangle => leaf(frame, Shape::Rectangle)?,
                    Kind::Ellipse => leaf(frame, Shape::Ellipse)?,
                    Kind::Group | Kind::Line => Drawing {
                        left_emu: 0,
                        top_emu: 0,
                        width_emu: 1,
                        height_emu: 1,
                        shape: Shape::Rectangle,
                    },
                    Kind::Text | Kind::Structured => return Err(Error::InvalidXml),
                };
                if item.kind != Kind::Image {
                    *remaining = remaining
                        .checked_sub(size_of::<Object>())
                        .ok_or(Error::Limit)?;
                }
                if let Shape::Path(path) = &drawing.shape {
                    *remaining = remaining
                        .checked_sub(std::mem::size_of_val(path.segments.as_slice()))
                        .ok_or(Error::Limit)?;
                    line::pad(frame, &mut drawing, style.stroke)?;
                }
                model.insert(Object::Drawing(drawing))?
            };
            ids.push(id);
            if item.kind == Kind::Text {
                frames.push((item.frame, id));
            }
            if let Some(key) = object_id(frame) {
                handles
                    .entry(key)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(id));
            }
            if let Some(parent) = item.parent {
                children.entry(parent).or_default().push(id);
            }
            if style != DrawingStyle::default() {
                model.set_drawing_style(id, style)?;
            }
            let name = frame.attribute((DRAW, "name")).unwrap_or("");
            *remaining = remaining.checked_sub(name.len()).ok_or(Error::Limit)?;
            let hidden = frame.attribute((DRAW, "layer")).is_some_and(|key| {
                layers.into_iter().flat_map(|n| n.children()).any(|n| {
                    n.has_tag_name((DRAW, "layer"))
                        && n.attribute((DRAW, "name")) == Some(key)
                        && n.attribute((DRAW, "display")) == Some("none")
                })
            });
            let flags = protection_flags(frame, &self.styles).unwrap_or("");
            let lock_position = flags.split_whitespace().any(|s| s == "position");
            let lock_size = flags.split_whitespace().any(|s| s == "size");
            settings.push(SlideObjectSettings {
                name: name.into(),
                hidden,
                lock_position,
                lock_size,
                child_space: None,
                connection: [None; 2],
            });
        }
        for (i, item) in items.entries.iter().enumerate() {
            if item.kind == Kind::Line {
                let end = |key: &str| {
                    let target = item.frame.attribute((DRAW, key)).ok_or(Error::InvalidXml)?;
                    handles
                        .get(target)
                        .copied()
                        .flatten()
                        .ok_or(Error::Unrepresentable)
                };
                let (start, end) = (end("start-shape")?, end("end-shape")?);
                let line = Shape::Connector { start, end };
                settings[i].connection = [
                    glue::read(item.frame, "start-glue-point", drawing(model, start)?)?,
                    glue::read(item.frame, "end-glue-point", drawing(model, end)?)?,
                ];
                let id = ids[i];
                let Object::Drawing(mut drawing) = model.object(id)?.clone() else {
                    return Err(Error::InvalidPackage);
                };
                drawing.shape = line;
                model.replace(id, Object::Drawing(drawing))?;
            }
        }
        for (i, item) in items.entries.iter().enumerate().rev() {
            if item.kind == Kind::Group {
                let members = children.remove(&i).ok_or(Error::InvalidPackage)?;
                let mut area: Option<SlideRect> = None;
                for &member in &members {
                    let bounds = model.slide_geometry(member)?.bounds;
                    area = Some(area.map_or(bounds, |old| enclosing(old, bounds)));
                }
                settings[i].child_space = area;
                let shape = Shape::Group(members);
                model.replace(
                    ids[i],
                    Object::Drawing(at(area.ok_or(Error::InvalidPackage)?, shape)),
                )?;
                model.set_slide_object_settings(
                    ids[i],
                    SlideObjectSettings {
                        child_space: area,
                        ..Default::default()
                    },
                )?;
            }
        }
        for (i, item) in items.entries.iter().enumerate() {
            if item.kind == Kind::Line {
                let Object::Drawing(drawing) = model.object(ids[i])? else {
                    return Err(Error::InvalidPackage);
                };
                let shape = drawing.shape.clone();
                let entry = SlideObjectSettings {
                    connection: settings[i].connection,
                    ..Default::default()
                };
                model.set_slide_object_settings(ids[i], entry)?;
                let bounds = model.slide_geometry(ids[i])?.bounds;
                model.replace(ids[i], Object::Drawing(at(bounds, shape)))?;
            }
        }
        for (&id, settings) in ids.iter().zip(settings) {
            model.set_slide_object_settings(id, settings)?;
        }
        for (item, &id) in items.entries.iter().zip(&ids) {
            diagnose(
                item.frame,
                Some(id),
                &self.pictures,
                layers,
                &self.targets,
                model,
            )?;
        }
        for unsupported in items.skipped {
            diagnose(
                unsupported,
                None,
                &self.pictures,
                layers,
                &self.targets,
                model,
            )?;
        }
        Ok(())
    }
}

fn drawing(model: &Model, id: ObjectId) -> Result<&Drawing> {
    let Object::Drawing(value) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    Ok(value)
}

fn kind(value: &Drawing) -> Kind {
    match value.shape {
        Shape::Rectangle => Kind::Rectangle,
        Shape::Ellipse => Kind::Ellipse,
        Shape::TextBox(_) | Shape::StoryBox(_) => Kind::Text,
        Shape::Picture(_) => Kind::Image,
        Shape::Group(_) => Kind::Group,
        Shape::Connector { .. } => Kind::Line,
        Shape::Path(_) => Kind::Path,
    }
}

fn object_kind(model: &Model, id: ObjectId) -> Result<Kind> {
    match model.object(id)? {
        Object::Drawing(value) => Ok(kind(value)),
        Object::Table(_) | Object::Chart(_) if model.slide_frame(id)?.is_some() => {
            Ok(Kind::Structured)
        }
        _ => Err(Error::Unrepresentable),
    }
}

fn bounds(value: &Drawing) -> Bounds {
    (
        value.left_emu,
        value.top_emu,
        value.width_emu,
        value.height_emu,
    )
}

fn source(before: &Model, after: &Model, id: ObjectId) -> Option<ObjectId> {
    if before.object(id).is_ok() {
        Some(id)
    } else {
        after
            .copy_source(id)
            .filter(|&old| before.object(old).is_ok())
    }
}

fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Unrepresentable)
    }
}

pub(in crate::odf) fn needed(body: Node<'_, '_>, before: &Model, after: &Model) -> Result<bool> {
    if body.descendants().any(|node| {
        node.has_tag_name((DRAW, "a")) || node.has_tag_name((PRESENTATION, "event-listener"))
    }) {
        return Ok(true);
    }
    for model in [before, after] {
        for &id in model.order() {
            if matches!(model.object(id)?, Object::Table(_) | Object::Chart(_)) {
                return Ok(true);
            }
            if let Object::Drawing(value) = model.object(id)?
                && (!matches!(value.shape, Shape::TextBox(_)) || model.drawing_style(id)?.is_some())
            {
                return Ok(true);
            }
        }
    }
    for &id in after.order() {
        if let Object::Drawing(next) = after.object(id)? {
            if let Some(prev) = source(before, after, id) {
                if bounds(drawing(before, prev)?) != bounds(next) {
                    return Ok(true);
                }
            } else if !before.order().is_empty()
                || after.order().len() != 1
                || before.slides().len() != 1
                || before.slides() != after.slides()
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn complex(
    page: Option<Node<'_, '_>>,
    model: &Model,
    ids: impl IntoIterator<Item = ObjectId>,
) -> Result<bool> {
    if page.is_some_and(|page| {
        page.children().any(|n| {
            n.has_tag_name((DRAW, "a"))
                || n.children()
                    .any(|c| c.has_tag_name((OFFICE, "event-listeners")))
        })
    }) {
        return Ok(true);
    }
    for id in ids {
        if model.slide_media(id)?.is_some()
            || model.box_design(id)?.is_some_and(|d| d.inherit_frame)
            || !matches!(object_kind(model, id)?, Kind::Image | Kind::Text)
            || model.drawing_style(id)?.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn patch_bounds(
    frame: Node<'_, '_>,
    old: &Drawing,
    new: &Drawing,
    edits: &mut Edits,
) -> Result<()> {
    if bounds(old) != bounds(new) {
        transform::patch(frame, bounds(new), transform::Turn::default(), edits)?;
    }
    Ok(())
}

fn flatten(model: &Model, roots: &[ObjectId]) -> Result<Vec<ObjectId>> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<_> = roots.iter().rev().map(|&id| (id, 0)).collect();
    let mut result = Vec::new();
    while let Some((id, depth)) = stack.pop() {
        if depth >= 64 || !seen.insert(id) {
            return Err(Error::Unrepresentable);
        }
        result.push(id);
        if let Object::Drawing(Drawing {
            shape: Shape::Group(members),
            ..
        }) = model.object(id)?
        {
            stack.extend(members.iter().rev().map(|&member| (member, depth + 1)));
        }
    }
    Ok(result)
}

pub(in crate::odf) fn layer_ids(model: &Model, ids: &[ObjectId]) -> Result<Vec<ObjectId>> {
    flatten(model, &order::roots(model, ids)?)
}
