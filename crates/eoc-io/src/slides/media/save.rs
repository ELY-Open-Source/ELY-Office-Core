use super::super::animation;
use super::*;
use eoc_model::SlideId;
use metadata::Track;

pub(crate) mod sound;

struct Files {
    reserved: BTreeSet<String>,
    guids: BTreeSet<String>,
    count: usize,
    types: String,
    remaining: usize,
}

impl Files {
    fn store(&mut self, out: &mut Parts, mime: &str, bytes: &[u8]) -> Result<String> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or(Error::Limit)?;
        let ext = assets::suffix(mime);
        let path = loop {
            self.count = self.count.checked_add(1).ok_or(Error::Limit)?;
            let path = format!("ppt/media/eoc{}.{ext}", self.count);
            if self.reserved.insert(path.to_ascii_lowercase()) {
                break path;
            }
        };
        self.types.push_str(&crate::opc::override_xml(&path, mime)?);
        out.add_bytes(&path, bytes.to_vec())?;
        Ok(path)
    }

    fn guid(&mut self) -> Result<String> {
        let mut value = u64::try_from(self.guids.len()).map_err(|_| Error::Limit)?;
        loop {
            let guid = format!("{{77C45EDA-4152-4862-9A53-{value:012X}}}");
            if self.guids.insert(guid.clone()) {
                return Ok(guid);
            }
            value = value.checked_add(1).ok_or(Error::Limit)?;
        }
    }
}

struct Page<'a> {
    class: Conformance,
    out: &'a mut Parts,
    files: &'a mut Files,
    ids: BTreeSet<String>,
    links: String,
    next: u32,
}

impl Page<'_> {
    fn link(&mut self, kind: &str, target: &str, external: bool) -> Result<String> {
        let id = loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("rId{}", self.next);
            if self.ids.insert(name.clone()) {
                break name;
            }
        };
        let ns = relationship::NS;
        let mode = if external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let target = escape(target)?;
        self.links.push_str(&format!(
            r#"<Relationship xmlns="{ns}" Id="{id}" Type="{kind}" Target="{target}"{mode}/>"#
        ));
        Ok(id)
    }

    fn references(&mut self, media: &SlideMedia, legacy: bool) -> Result<(Option<String>, String)> {
        let (target, external) = match &media.source {
            MediaSource::Embedded { mime, bytes } => (
                format!("/{}", self.files.store(self.out, mime, bytes)?),
                false,
            ),
            source => (assets::link(source)?.to_owned(), true),
        };
        let kind = match media.kind {
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
        };
        let secondary = if legacy {
            Some(self.link(&format!("{}/{kind}", self.class.rel()), &target, external)?)
        } else {
            None
        };
        let id = self.link(MS_MEDIA, &target, external)?;
        Ok((secondary, id))
    }

    fn track(&mut self, caption: &MediaCaption) -> Result<Track> {
        let name = self.files.store(self.out, "text/vtt", &caption.webvtt)?;
        let rid = self.link(MS_TRACK, &format!("/{name}"), false)?;
        Ok(Track {
            rid,
            guid: self.files.guid()?,
        })
    }

    fn tracks(&mut self, media: &SlideMedia) -> Result<Vec<Track>> {
        media
            .captions
            .iter()
            .map(|caption| self.track(caption))
            .collect()
    }

    fn legacy(&self, media: &SlideMedia, key: &str) -> String {
        let tag = match media.kind {
            MediaKind::Video => "videoFile",
            MediaKind::Audio => "audioFile",
        };
        let a = self.class.drawing();
        let r = self.class.rel();
        format!(r#"<a:{tag} xmlns:a="{a}" xmlns:r="{r}" r:link="{key}"/>"#)
    }

    fn patch(
        &mut self,
        shape: Node<'_, '_>,
        old: Option<&SlideMedia>,
        new: Option<&SlideMedia>,
        copy: bool,
        edits: &mut Edits,
    ) -> Result<()> {
        let p = self.class.presentation();
        let a = self.class.drawing();
        let r = self.class.rel();
        let nv = base(shape, self.class)?;
        let file = legacy(nv, self.class)?;
        let node = media_node(nv, self.class)?;
        let list = child(nv, p, "extLst")?;
        let props = art::property(shape, p)?.ok_or(Error::Unrepresentable)?;
        let action = child(props, a, "hlinkClick")?;
        check((file.is_some() || node.is_some()) == old.is_some())?;
        let Some(media) = new else {
            return remove(self.class, file, node, action, edits);
        };
        media.validate()?;
        if old.is_none() && action.is_none() {
            let action = format!(
                r#"<a:hlinkClick xmlns:a="{a}" xmlns:r="{r}" r:id="" action="ppaction://media"/>"#
            );
            if let Some(first) = props.children().find(Node::is_element) {
                edits.replace(first.range().start..first.range().start, action);
            } else {
                edits.append(props, action)?;
            }
        }
        let replaced = old.is_none_or(|m| m.source != media.source || m.kind != media.kind);
        let (compat, key) = if replaced || node.is_none() {
            let (secondary, key) = self.references(media, file.is_some() || old.is_none())?;
            (secondary, Some(key))
        } else {
            (None, None)
        };
        let mut body = String::new();
        if let Some(key) = compat {
            if let Some(previous) = file {
                if matches!(previous.tag_name().name(), "audioFile" | "videoFile")
                    && old.is_some_and(|m| m.kind == media.kind)
                {
                    let link = previous
                        .attribute_node((r, "link"))
                        .ok_or(Error::Unrepresentable)?;
                    edits.replace(link.range_value(), key);
                } else {
                    check(simple_file(previous, r))?;
                    edits.replace(previous.range(), self.legacy(media, &key));
                }
            } else {
                body.push_str(&self.legacy(media, &key));
            }
        }
        if let Some(node) = node {
            let old = old.ok_or(Error::Unrepresentable)?;
            let changed = old.captions != media.captions
                || (old.kind != media.kind || copy) && !media.captions.is_empty();
            let tracks = if changed
                && (copy
                    || !metadata::edit_tracks(node, self.class, old, media, edits, |c| {
                        self.track(c)
                    })?) {
                Some(self.tracks(media)?)
            } else {
                None
            };
            metadata::patch(
                node,
                self.class,
                old,
                media,
                key.as_deref(),
                tracks.as_deref(),
                edits,
            )?;
        } else {
            let tracks = self.tracks(media)?;
            let extra = metadata::create(
                media,
                self.class,
                key.as_deref().ok_or(Error::Unrepresentable)?,
                &tracks,
            )?;
            if let Some(list) = list {
                if !body.is_empty() {
                    edits.replace(
                        list.range().start..list.range().start,
                        std::mem::take(&mut body),
                    );
                }
                edits.append(list, extra)?;
            } else {
                body.push_str(&format!(r#"<p:extLst xmlns:p="{p}">{extra}</p:extLst>"#));
            }
        }
        if !body.is_empty() {
            edits.append(nv, body)?;
        }
        Ok(())
    }
}

fn simple_file(node: Node<'_, '_>, r: &str) -> bool {
    !node.has_children()
        && node
            .attributes()
            .all(|a| a.namespace() == Some(r) && matches!(a.name(), "link" | "embed"))
}

fn remove(
    class: Conformance,
    file: Option<Node<'_, '_>>,
    media: Option<Node<'_, '_>>,
    action: Option<Node<'_, '_>>,
    edits: &mut Edits,
) -> Result<()> {
    let r = class.rel();
    if let Some(n) = file {
        check(simple_file(n, r))?;
        edits.replace(n.range(), String::new());
    }
    if let Some(node) = media {
        let wrapper = node.parent_element().ok_or(Error::Unrepresentable)?;
        check(
            wrapper.has_tag_name((class.presentation(), "ext"))
                && wrapper.children().filter(Node::is_element).count() == 1,
        )?;
        for n in wrapper.descendants() {
            if n.is_text() && n.text().is_none_or(|s| s.trim().is_empty()) {
                continue;
            }
            let allowed = match n.tag_name().namespace() {
                Some(P14) => matches!(
                    n.tag_name().name(),
                    "media" | "trim" | "fade" | "bmkLst" | "bmk" | "extLst"
                ),
                Some(EXT) => n.tag_name().name() == "playback",
                Some(P17) => matches!(n.tag_name().name(), "tracksInfo" | "trackLst" | "track"),
                Some(p) if p == class.presentation() => {
                    n.tag_name().name() == "ext"
                        && matches!(attr(n, "uri"), Some(VIDEO | EXT | TRACKS))
                }
                _ => false,
            };
            check(
                allowed
                    && n.attributes().all(|a| {
                        a.namespace() == Some(r) && matches!(a.name(), "link" | "embed")
                            || a.namespace().is_none()
                                && matches!(
                                    a.name(),
                                    "uri"
                                        | "in"
                                        | "out"
                                        | "st"
                                        | "end"
                                        | "time"
                                        | "name"
                                        | "duration"
                                        | "poster"
                                        | "caption"
                                        | "lang"
                                        | "label"
                                        | "displayLoc"
                                        | "id"
                                )
                    }),
            )?;
        }
        edits.replace(wrapper.range(), String::new());
    }
    if let Some(link) = action.filter(|n| attr(*n, "action") == Some("ppaction://media")) {
        check(
            !link.has_children()
                && link.attributes().all(|v| {
                    (v.namespace() == Some(r) && v.name() == "id" && v.value().is_empty())
                        || v.namespace().is_none() && v.name() == "action"
                }),
        )?;
        edits.replace(link.range(), String::new());
    }
    Ok(())
}

// A copied shape gets its own media parts only after the original links have been verified.
pub(in crate::slides) fn detach_copy(
    shape: Node<'_, '_>,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let nv = base(shape, class)?;
    let props = art::property(shape, class.presentation())?.ok_or(Error::Unrepresentable)?;
    let action = child(props, class.drawing(), "hlinkClick")?;
    let file = legacy(nv, class)?;
    let media = media_node(nv, class)?;
    check(file.is_some() || media.is_some())?;
    remove(class, file, media, action, edits)
}

fn patch_page(
    book: &Opc<'_>,
    path: &str,
    models: (&Model, &Model),
    ids: &[ObjectId],
    changed: &BTreeSet<ObjectId>,
    files: &mut Files,
    out: &mut Parts,
) -> Result<()> {
    let (before, after) = models;
    let class = book.class;
    let p = class.presentation();
    let doc = parse(book.xml(path)?)?;
    let root = doc.root_element();
    let time = timing::Timeline::new(root, class)?;
    if let Some(node) = animation::timing(root, p)?
        && let Some(alt) = node
            .parent_element()
            .and_then(|n| n.parent_element())
            .filter(|n| n.has_tag_name((super::super::MC, "AlternateContent")))
    {
        let backup = required(required(alt, super::super::MC, "Fallback")?, p, "timing")?;
        check(animation::fallback(node, p)? == doc.input_text()[backup.range()])?;
    }
    let refs = shapes(book, path, root, after, ids)?;
    let nodes = shape_nodes(root, class)?;
    let rels = relationship::path(path);
    let reserved = attach::reserved_ids(book.parts, path, class.rel(), &rels, &files.reserved)?;
    let mut page = Page {
        class,
        files,
        out,
        ids: reserved,
        links: String::new(),
        next: 0,
    };
    let mut edits = Edits::default();
    let mut times = Vec::new();
    let mut resources = Resources::new(book.parts);
    for (spid, id) in refs {
        if !changed.contains(&id) {
            continue;
        }
        let node = nodes.get(&spid).copied().ok_or(Error::Unrepresentable)?;
        let old = assets::original(before, after, id)?;
        let media = after.slide_media(id)?;
        let copy = before.object(id).is_err() && old.is_some();
        let original = if copy && !has_media(node, class) {
            None
        } else {
            old
        };
        let from = resources.resolve(original)?;
        let to = resources.resolve(media)?;
        page.patch(node, from.as_deref(), to.as_deref(), copy, &mut edits)
            .inspect_err(|code| {
                eprintln!("stage=media_shape spid={spid} copy={copy} code={code:?}")
            })?;
        let prior = if copy && time.kind(spid).is_none() {
            None
        } else {
            old
        };
        times.push((spid, prior, media));
    }
    time.write(&times, &mut edits)
        .inspect_err(|code| eprintln!("stage=media_timing count={} code={code:?}", times.len()))?;
    if !page.links.is_empty() {
        let content = attach::append_relationships(book.parts, &rels, page.links)?;
        if page.out.contains(&rels) {
            page.out.set(&rels, content)?;
        } else {
            page.out.add(&rels, content)?;
        }
    }
    page.out
        .set(path, animation::sync(edits.apply(doc.input_text())?, p)?)
}

fn verify(parts: &Parts, model: &Model, mut changed: BTreeSet<ObjectId>) -> Result<()> {
    let book = Opc::open(parts)?;
    let types = parse(parts.text(TYPES)?)?;
    let mut reader = Reader {
        book: &book,
        types: types.root_element(),
        files: Resources::new(parts),
    };
    let pages = model.page_objects()?;
    for (slide, path) in model.slides().iter().zip(paths(&book)?) {
        let ids = &pages[slide];
        if !ids.iter().any(|id| changed.contains(id)) {
            continue;
        }
        let doc = parse(book.xml(&path)?)?;
        let root = doc.root_element();
        let nodes = shape_nodes(root, book.class)?;
        let time = timing::Timeline::new(root, book.class)?;
        for (spid, id) in shapes(&book, &path, root, model, ids)? {
            if !changed.remove(&id) {
                continue;
            }
            let node = nodes.get(&spid).copied().ok_or(Error::Unrepresentable)?;
            let mut value = has_media(node, book.class)
                .then(|| reader.decode(&path, node, spid, &time))
                .transpose()?;
            let expected = reader.files.resolve(model.slide_media(id)?)?;
            // The start mode follows from the calls, which are written and checked later.
            if let (Some(value), Some(expected)) = (&mut value, &expected) {
                value.start = expected.start;
            }
            check(value.as_ref() == expected.as_deref())
                .inspect_err(|code| eprintln!("stage=media_values spid={spid} code={code:?}"))?;
        }
    }
    check(changed.is_empty())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let mut changed = BTreeSet::new();
    for &id in after.order() {
        let media = after.slide_media(id)?;
        if assets::original(before, after, id)? != media
            || media.is_some() && before.object(id).is_err()
        {
            changed.insert(id);
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let book = Opc::open(out)?;
    let names = paths(&book)?;
    check(names.len() == after.slides().len())?;
    let types = parse(out.text(TYPES)?)?;
    let reserved = attach::reserved_parts(&book, out, types.root_element());
    let mut files = Files {
        reserved,
        guids: BTreeSet::new(),
        count: 0,
        types: String::new(),
        remaining: crate::MAX_EXPANDED_BYTES,
    };
    for path in &names {
        let source = book.xml(path)?;
        if !source.contains(P17) {
            continue;
        }
        let doc = parse(source)?;
        files.guids.extend(
            doc.descendants()
                .filter(|n| n.has_tag_name((P17, "track")))
                .filter_map(|n| attr(n, "id"))
                .map(str::to_ascii_uppercase),
        );
    }
    let mut staged = out.clone();
    let pages = after.page_objects()?;
    for (&id, path) in after.slides().iter().zip(names) {
        let ids = &pages[&id];
        if ids.iter().any(|id| changed.contains(id)) {
            patch_page(
                &book,
                &path,
                (before, after),
                ids,
                &changed,
                &mut files,
                &mut staged,
            )
            .inspect_err(|code| eprintln!("stage=media_page slide={id:?} code={code:?}"))?;
        }
    }
    if !files.types.is_empty() {
        let mut edits = Edits::default();
        edits.append(types.root_element(), files.types)?;
        staged.set(TYPES, edits.apply(types.input_text())?)?;
    }
    verify(&staged, after, changed)
        .inspect_err(|code| eprintln!("stage=media_verify code={code:?}"))?;
    *out = staged;
    Ok(())
}
