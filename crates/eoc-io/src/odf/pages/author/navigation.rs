use super::*;
use std::fmt::Write;

const SCRIPT: &str = "urn:oasis:names:tc:opendocument:xmlns:script:1.0";

pub(super) fn fragment(value: &str) -> Result<Option<String>> {
    let Some(("" | CONTENT | "./content.xml", name)) = value.split_once('#') else {
        return Ok(None);
    };
    let mut decoded = Vec::new();
    decode_uri(name, &mut decoded)?;
    Ok(Some(
        String::from_utf8(decoded).map_err(|_| Error::InvalidXml)?,
    ))
}

pub(super) fn uri(name: &str) -> Result<String> {
    let mut out = String::from("#");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").map_err(|_| Error::Limit)?;
        }
    }
    Ok(out)
}

fn frames<'a, 'i>(
    page: Node<'a, 'i>,
    count: usize,
    pictures: &mut picture::Reader<'_, '_>,
) -> Result<Vec<Node<'a, 'i>>> {
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let items = slides::objects::Items::collect(page, pictures.parts, |f| {
        pictures.read(f, &mut remaining)
    })?;
    require(items.entries.len() == count)?;
    let mut frames = items
        .entries
        .into_iter()
        .map(|item| item.frame)
        .collect::<Vec<_>>();
    // The shared navigation model visits a group after its children.
    frames.sort_by_key(|frame| frame.range().end);
    Ok(frames)
}

fn action<'a, 'i>(frame: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let wrapper = frame
        .parent_element()
        .filter(|node| node.has_tag_name((DRAW, "a")));
    let mut link = wrapper;
    for listener in frame
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "event-listeners")))
        .flat_map(|n| n.children())
        .filter(|n| n.has_tag_name((PRESENTATION, "event-listener")))
    {
        if listener.attribute((PRESENTATION, "action")) == Some("show")
            && listener
                .attribute((SCRIPT, "event-name"))
                .is_none_or(|name| name.rsplit(':').next() == Some("click"))
            && link.replace(listener).is_some()
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(link)
}

fn internal(node: Node<'_, '_>) -> Result<Option<String>> {
    if node.ancestors().any(|n| n.has_attribute((XML, "base")))
        || node
            .attribute((XLINK, "type"))
            .is_some_and(|s| s != "simple")
    {
        return Ok(None);
    }
    fragment(node.attribute((XLINK, "href")).unwrap_or(""))
}

pub(crate) fn read_navigation(
    parts: &Parts,
    ids: &[(SlideId, Vec<ObjectId>)],
) -> Result<SlideNavigation> {
    let content = parse(parts.text(CONTENT)?)?;
    let root = content.root_element();
    let presentation = body(root, DocumentApp::Show)?;
    let pages = units(presentation, DocumentApp::Show).collect::<Vec<_>>();
    if ids.len() != pages.len() {
        return Err(Error::InvalidSlideIndex);
    }
    let mut targets = BTreeMap::new();
    let mut page_names = BTreeMap::new();
    for (page, (id, _)) in pages.iter().zip(ids) {
        if let Some(name) = page.attribute((DRAW, "name")).filter(|s| !s.is_empty()) {
            page_names
                .entry(name)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(*id));
        }
        for name in [
            page.attribute((DRAW, "name")),
            page.attribute((XML, "id")),
            page.attribute((DRAW, "id")),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        {
            let slot = targets.entry(name).or_insert(Some(*id));
            if *slot != Some(*id) {
                *slot = None;
            }
        }
    }
    let mut result = SlideNavigation::default();
    if let Some(settings) = unique(presentation, PRESENTATION, "settings")? {
        for show in settings
            .children()
            .filter(|n| n.has_tag_name((PRESENTATION, "show")))
        {
            let name = show
                .attribute((PRESENTATION, "name"))
                .ok_or(Error::InvalidPackage)?
                .to_owned();
            let sequence = show
                .attribute((PRESENTATION, "pages"))
                .ok_or(Error::InvalidPackage)?;
            let slides = sequence
                .split(',')
                .map(|key| {
                    page_names
                        .get(key.trim())
                        .copied()
                        .flatten()
                        .ok_or(Error::InvalidSlideIndex)
                })
                .collect::<Result<Vec<_>>>()?;
            result.shows.push(CustomShow { name, slides });
        }
    }
    if !pages.iter().any(|page| {
        page.descendants().any(|n| {
            n.has_tag_name((DRAW, "a")) || n.has_tag_name((PRESENTATION, "event-listener"))
        })
    }) {
        return Ok(result);
    }
    let styles = parse(parts.text(STYLES)?)?;
    let mut pictures = picture::Reader::new(parts, root, Some(styles.root_element()))?;
    for (&page, (_, objects)) in pages.iter().zip(ids) {
        if !page.descendants().any(|n| {
            n.has_tag_name((DRAW, "a")) || n.has_tag_name((PRESENTATION, "event-listener"))
        }) {
            continue;
        }
        for (frame, &id) in frames(page, objects.len(), &mut pictures)?
            .into_iter()
            .zip(objects)
        {
            if let Some(node) = action(frame)?
                && let Some(key) = internal(node)?
                && let Some(&Some(to)) = targets.get(key.as_str())
            {
                result.links.insert(id, to);
            }
        }
    }
    Ok(result)
}

pub(super) fn shows(
    presentation: Node<'_, '_>,
    shows: &[CustomShow],
    pages: &BTreeMap<SlideId, String>,
    edits: &mut Edits,
) -> Result<()> {
    let settings = unique(presentation, PRESENTATION, "settings")?;
    let previous = settings
        .into_iter()
        .flat_map(|s| s.children())
        .filter(|n| n.has_tag_name((PRESENTATION, "show")))
        .collect::<Vec<_>>();
    let mut existing = BTreeMap::new();
    for &node in &previous {
        let name = node
            .attribute((PRESENTATION, "name"))
            .ok_or(Error::InvalidPackage)?;
        require(existing.insert(name, node).is_none())?;
    }
    if let Some(selected) = settings.and_then(|s| s.attribute_node((PRESENTATION, "show")))
        && !shows.iter().any(|show| show.name == selected.value())
    {
        edits.replace(selected.range(), String::new());
    }
    let mut extra = String::new();
    for (index, show) in shows.iter().enumerate() {
        let mut sequence = String::new();
        for id in &show.slides {
            let name = pages.get(id).ok_or(Error::InvalidSlideIndex)?;
            require(!name.contains(',') && name.trim() == name && !name.is_empty())?;
            if !sequence.is_empty() {
                sequence.push(',');
            }
            sequence.push_str(name);
            if sequence.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        let xml = if let Some(&node) = existing.get(show.name.as_str()) {
            let mut patch = Edits::default();
            attribute(node, PRESENTATION, "pages", &sequence, &mut patch)?;
            patch.apply_node(node)?
        } else {
            format!(
                r#"<p:show xmlns:p="{PRESENTATION}" p:name="{}" p:pages="{}"/>"#,
                escape(&show.name)?,
                escape(&sequence)?
            )
        };
        if let Some(old) = previous.get(index) {
            edits.replace(old.range(), xml);
        } else {
            extra.push_str(&xml);
        }
    }
    for old in previous.iter().skip(shows.len()) {
        edits.replace(old.range(), String::new());
    }
    if extra.is_empty() {
        return Ok(());
    }
    if let Some(settings) = settings {
        edits.append(settings, extra)
    } else {
        let xml = format!(r#"<p:settings xmlns:p="{PRESENTATION}">{extra}</p:settings>"#);
        let last = units(presentation, DocumentApp::Show)
            .last()
            .ok_or(Error::InvalidSlideIndex)?;
        let at = last.range().end;
        edits.replace(at..at, xml);
        Ok(())
    }
}

fn unlink(node: Node<'_, '_>, frame: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    if node.has_tag_name((DRAW, "a")) {
        require(node.attributes().all(|a| {
            a.namespace() == Some(XLINK) && matches!(a.name(), "href" | "type" | "show" | "actuate")
        }))?;
        require(
            node.children()
                .all(|n| n == frame || n.is_text() && n.text().is_none_or(|s| s.trim().is_empty())),
        )?;
        let parent = node.parent_element().ok_or(Error::InvalidPackage)?;
        let raw = &frame.document().input_text()[frame.range()];
        for binding in node.namespaces() {
            if parent.lookup_namespace_uri(binding.name()) != Some(binding.uri()) {
                require(
                    binding
                        .name()
                        .is_some_and(|p| !raw.contains(&format!("{p}:"))),
                )?;
            }
        }
        edits.replace(node.range(), raw.to_owned());
    } else {
        require(
            !node.has_children()
                && node.attributes().all(|attr| {
                    matches!(
                        (attr.namespace(), attr.name()),
                        (Some(PRESENTATION), "action")
                            | (Some(SCRIPT), "event-name")
                            | (Some(XLINK), "href" | "type" | "show" | "actuate")
                    )
                }),
        )?;
        let parent = node.parent_element().ok_or(Error::InvalidPackage)?;
        if parent.attributes().next().is_none() && parent.children().all(|n| n == node) {
            edits.replace(parent.range(), String::new());
        } else {
            edits.replace(node.range(), String::new());
        }
    }
    Ok(())
}

pub(super) fn links(
    page: Node<'_, '_>,
    objects: &[ObjectId],
    changes: &BTreeMap<ObjectId, Option<SlideId>>,
    pages: &BTreeMap<SlideId, String>,
    reader: &mut picture::Reader<'_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    if !objects.iter().any(|id| changes.contains_key(id)) {
        return Ok(());
    }
    for (frame, id) in frames(page, objects.len(), reader)?
        .into_iter()
        .zip(objects)
    {
        let Some(&target) = changes.get(id) else {
            continue;
        };
        let node = action(frame)?;
        let current = node.map(internal).transpose()?.flatten();
        if let Some(id) = target {
            let name = pages.get(&id).ok_or(Error::InvalidSlideIndex)?;
            if current.as_deref() == Some(name.as_str()) {
                continue;
            }
            let href = uri(name)?;
            if let Some(node) = node {
                require(current.is_some())?;
                attribute(node, XLINK, "href", &href, edits)?;
            } else {
                require(
                    !frame
                        .children()
                        .any(|n| n.has_tag_name((OFFICE, "event-listeners"))),
                )?;
                require(!frame.ancestors().any(|n| n.has_attribute((XML, "base"))))?;
                let start = frame.range().start;
                let end = frame.range().end;
                edits.replace(start..start, format!(r#"<eocd:a xmlns:eocd="{DRAW}" xmlns:eocx="{XLINK}" eocx:type="simple" eocx:href="{href}">"#));
                edits.replace(end..end, "</eocd:a>".into());
            }
        } else if let Some(node) = node {
            require(current.is_some())?;
            unlink(node, frame, edits)?;
        }
    }
    Ok(())
}
