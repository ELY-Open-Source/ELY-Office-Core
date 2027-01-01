use super::*;
use eoc_model::{Drawing, Object, ObjectId, Shape};

pub(in crate::odf::slides) struct Files {
    used: BTreeSet<String>,
    serial: usize,
    declarations: String,
    remaining: usize,
}

impl Files {
    pub(in crate::odf::slides) fn new(
        parts: &Parts,
        root: Node<'_, '_>,
        types: &Types<'_>,
    ) -> Self {
        let used = parts
            .names()
            .chain(types.keys().copied())
            .map(str::to_ascii_lowercase)
            .chain(
                root.descendants()
                    .filter_map(|n| n.attribute((XLINK, "href")))
                    .filter_map(|href| odf::image_path(href).ok().flatten())
                    .map(|path| path.to_ascii_lowercase()),
            )
            .collect();
        Self {
            used,
            serial: 0,
            declarations: String::new(),
            remaining: crate::MAX_EXPANDED_BYTES,
        }
    }

    fn store(&mut self, out: &mut Parts, mime: &str, bytes: &[u8]) -> Result<String> {
        let ext = assets::suffix(mime);
        let name = self.fresh(&format!(".{ext}"))?;
        self.put(out, mime, bytes, name)
    }

    fn fresh(&mut self, tail: &str) -> Result<String> {
        loop {
            self.serial = self.serial.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("Media/eoc{}{tail}", self.serial);
            if self.used.insert(name.to_ascii_lowercase()) {
                return Ok(name);
            }
        }
    }

    pub(in crate::odf::slides) fn store_named(
        &mut self,
        out: &mut Parts,
        mime: &str,
        bytes: &[u8],
        name: &str,
    ) -> Result<String> {
        if name.is_empty() {
            return self.store(out, mime, bytes);
        }
        if matches!(name, "." | "..")
            || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '#', '%'])
            || name.chars().any(char::is_control)
        {
            return Err(Error::Unrepresentable);
        }
        let path = format!("Media/{name}");
        let path = if out.contains(&path) && out.bytes(&path)? == bytes {
            return Ok(path);
        } else if self.used.insert(path.to_ascii_lowercase()) {
            path
        } else {
            self.fresh(&format!("/{name}"))?
        };
        self.put(out, mime, bytes, path)
    }

    pub(in crate::odf::slides) fn declare(
        self,
        manifest: &roxmltree::Document<'_>,
        out: &mut Parts,
    ) -> Result<()> {
        if self.declarations.is_empty() {
            return Ok(());
        }
        let mut edits = Edits::default();
        edits.append(manifest.root_element(), self.declarations)?;
        out.set(INDEX, edits.apply(manifest.input_text())?)
    }

    fn put(&mut self, out: &mut Parts, mime: &str, bytes: &[u8], name: String) -> Result<String> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or(Error::Limit)?;
        self.declarations.push_str(&format!(r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{name}" manifest:media-type="{}"/>"#,escape(mime)?));
        out.add_bytes(&name, bytes.to_vec())?;
        Ok(name)
    }
}

pub(in crate::odf::slides) fn linked(source: &MediaSource) -> Result<String> {
    let target = assets::link(source)?;
    Ok(if matches!(source, MediaSource::Relative(_)) {
        format!("../{target}")
    } else {
        target.to_owned()
    })
}

fn rename(frame: Node<'_, '_>, to: &str, edits: &mut Edits) -> Result<()> {
    let range = frame.range();
    let source = &frame.document().input_text()[range.clone()];
    let name = source[1..]
        .split([' ', '\r', '\n', '\t', '/', '>'])
        .next()
        .ok_or(Error::InvalidXml)?;
    let tag = name
        .rsplit_once(':')
        .map_or_else(|| to.to_owned(), |(prefix, _)| format!("{prefix}:{to}"));
    edits.replace(range.start + 1..range.start + 1 + name.len(), tag.clone());
    if !source.ends_with("/>") {
        let start = range.start + source.rfind("</").ok_or(Error::InvalidXml)? + 2;
        edits.replace(start..start + name.len(), tag);
    }
    Ok(())
}

fn param(node: Node<'_, '_>) -> bool {
    node.has_tag_name((DRAW, "param")) && node.attribute((DRAW, "name")).is_some_and(params::known)
}

fn simple(node: Node<'_, '_>) -> bool {
    node.attributes()
        .all(|attr| match (attr.namespace(), attr.name()) {
            (Some(DRAW), "name" | "value") => param(node),
            (Some(XLINK), "href" | "type" | "show" | "actuate") | (Some(DRAW), "mime-type") => {
                node.has_tag_name((DRAW, "plugin"))
            }
            _ => false,
        })
}

fn settings(values: BTreeMap<String, String>) -> Result<String> {
    let mut xml = String::new();
    for (name, value) in values {
        xml.push_str(&format!(
            r#"<draw:param xmlns:draw="{DRAW}" draw:name="{name}" draw:value="{}"/>"#,
            escape(&value)?
        ));
    }
    Ok(xml)
}

fn update(
    node: Node<'_, '_>,
    mime: &str,
    href: &str,
    mut fields: BTreeMap<String, String>,
    edits: &mut Edits,
) -> Result<()> {
    attribute(node, DRAW, "mime-type", mime, edits)?;
    attribute(node, XLINK, "href", href, edits)?;
    for n in node.children().filter(|n| param(*n)) {
        let key = n.attribute((DRAW, "name")).ok_or(Error::InvalidXml)?;
        if let Some(value) = fields.remove(key) {
            let attr = n
                .attribute_node((DRAW, "value"))
                .ok_or(Error::Unrepresentable)?;
            if attr.value() != value {
                edits.replace(attr.range_value(), escape(&value)?);
            }
        } else if simple(n) && !n.has_children() {
            edits.replace(n.range(), String::new());
        } else {
            return Err(Error::Unrepresentable);
        }
    }
    if !fields.is_empty() {
        edits.append(node, settings(fields)?)?;
    }
    Ok(())
}

fn remove(frame: Node<'_, '_>, node: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    if !simple(node)
        || node.children().any(|n| {
            if n.is_text() {
                return n.text().is_some_and(|s| !s.trim().is_empty());
            }
            !param(n) || !simple(n) || n.has_children()
        })
    {
        return Err(Error::Unrepresentable);
    }
    if placeholder(frame) {
        rename(frame, "rect", edits)?;
    }
    edits.replace(node.range(), String::new());
    Ok(())
}

fn patch(
    frame: Node<'_, '_>,
    old: Option<&SlideMedia>,
    new: Option<&SlideMedia>,
    files: &mut Files,
    out: &mut Parts,
    edits: &mut Edits,
) -> Result<()> {
    let existing = plugin(frame);
    if old.is_some() != existing.is_some() {
        return Err(Error::Unrepresentable);
    }
    let Some(media) = new else {
        return remove(frame, existing.ok_or(Error::Unrepresentable)?, edits);
    };
    media.validate()?;
    let (mime, href) = if let Some(node) = existing
        && old.is_some_and(|o| o.source == media.source && o.kind == media.kind)
    {
        (
            node.attribute((DRAW, "mime-type"))
                .ok_or(Error::InvalidXml)?,
            node.attribute((XLINK, "href"))
                .ok_or(Error::InvalidXml)?
                .to_owned(),
        )
    } else if let MediaSource::Embedded { mime, bytes } = &media.source {
        if assets::kind(mime) != Some(media.kind) {
            return Err(Error::Unrepresentable);
        }
        (mime.as_str(), files.store(out, mime, bytes)?)
    } else {
        let target = linked(&media.source)?;
        if let Some(name) = odf::image_path(&target)?
            && out.contains(&name)
        {
            return Err(Error::Unrepresentable);
        }
        (GENERIC, target)
    };
    let prior = existing
        .map(params::collect)
        .transpose()?
        .unwrap_or_default();
    let mut paths = Vec::with_capacity(media.captions.len());
    for (index, track) in media.captions.iter().enumerate() {
        if old
            .and_then(|m| m.captions.get(index))
            .is_some_and(|o| o.webvtt == track.webvtt)
        {
            let name = prior
                .get(format!("EOC.Caption.{index}").as_str())
                .ok_or(Error::Unrepresentable)?;
            paths.push((*name).to_string());
        } else {
            paths.push(files.store(out, "text/vtt", &track.webvtt)?);
        }
    }
    let fields = params::write(media, &paths);
    if let Some(node) = existing {
        return update(node, mime, &href, fields, edits);
    }
    let xml = format!(
        r#"<draw:plugin xmlns:draw="{DRAW}" xmlns:xlink="{XLINK}" draw:mime-type="{}" xlink:href="{}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad">{}</draw:plugin>"#,
        escape(mime)?,
        escape(&href)?,
        settings(fields)?
    );
    if frame.has_tag_name((DRAW, "rect")) {
        if frame.has_attribute((DRAW, "corner-radius"))
            || frame
                .children()
                .any(|n| n.is_element() && n.tag_name().namespace() == Some(DRAW))
        {
            return Err(Error::Unrepresentable);
        }
        rename(frame, "frame", edits)?;
        if frame.document().input_text()[frame.range()].ends_with("/>") {
            let name = frame
                .lookup_prefix(DRAW)
                .map(|p| format!("{p}:frame"))
                .unwrap_or_else(|| "frame".into());
            edits.replace(
                frame.range().end - 2..frame.range().end,
                format!(">{xml}</{name}>"),
            );
            return Ok(());
        }
    } else if !frame.has_tag_name((DRAW, "frame"))
        || !frame.children().any(|n| n.has_tag_name((DRAW, "image")))
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(child) = frame.children().find(Node::is_element) {
        edits.replace(child.range().start..child.range().start, xml);
    } else {
        edits.append(frame, xml)?;
    }
    Ok(())
}

fn changed(before: &Model, after: &Model) -> Result<BTreeSet<ObjectId>> {
    let mut ids = BTreeSet::new();
    for &id in after.order() {
        if assets::original(before, after, id)? != after.slide_media(id)? {
            ids.insert(id);
        }
    }
    Ok(ids)
}

fn verify(parts: &Parts, model: &Model, mut changed: BTreeSet<ObjectId>) -> Result<()> {
    let manifest = parse(parts.text(INDEX)?)?;
    let types = entries(manifest.root_element());
    let doc = parse(parts.text(CONTENT)?)?;
    let body = odf::body(doc.root_element(), DocumentApp::Show)?;
    let pages = model.page_objects()?;
    let mut data = Resources::new(parts);
    for (&id, page) in model
        .slides()
        .iter()
        .zip(odf::units(body, DocumentApp::Show))
    {
        let ids = &pages[&id];
        if !ids.iter().any(|i| changed.contains(i)) {
            continue;
        }
        for (frame, key) in frames(parts, page, model, ids)? {
            if !changed.remove(&key) {
                continue;
            }
            let mut media = plugin(frame)
                .map(|n| decode(n, &types, &mut data))
                .transpose()?;
            let rect = matches!(
                model.object(key)?,
                Object::Drawing(Drawing {
                    shape: Shape::Rectangle,
                    ..
                })
            );
            let expected = data.resolve(model.slide_media(key)?)?;
            // The start mode follows from the calls, which are written and checked later.
            if let (Some(media), Some(expected)) = (&mut media, &expected) {
                media.start = expected.start;
            }
            if media.as_ref() != expected.as_deref()
                || rect != (placeholder(frame) || frame.has_tag_name((DRAW, "rect")))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if !changed.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let changed = changed(before, after)?;
    if changed.is_empty() {
        return Ok(());
    }
    let mut staged = out.clone();
    let doc = parse(out.text(CONTENT)?)?;
    let body = odf::body(doc.root_element(), DocumentApp::Show)?;
    let manifest = parse(out.text(INDEX)?)?;
    let types = entries(manifest.root_element());
    let mut files = Files::new(out, doc.root_element(), &types);
    let mut resources = Resources::new(out);
    let pages = after.page_objects()?;
    let mut edits = Edits::default();
    for (&page, node) in after
        .slides()
        .iter()
        .zip(odf::units(body, DocumentApp::Show))
    {
        let ids = &pages[&page];
        if !ids.iter().any(|i| changed.contains(i)) {
            continue;
        }
        for (frame, id) in frames(out, node, after, ids)? {
            if !changed.contains(&id) {
                continue;
            }
            patch(
                frame,
                resources
                    .resolve(assets::original(before, after, id)?)?
                    .as_deref(),
                resources.resolve(after.slide_media(id)?)?.as_deref(),
                &mut files,
                &mut staged,
                &mut edits,
            )?;
        }
    }
    staged.set(CONTENT, edits.apply(doc.input_text())?)?;
    files.declare(&manifest, &mut staged)?;
    verify(&staged, after, changed)?;
    *out = staged;
    Ok(())
}
