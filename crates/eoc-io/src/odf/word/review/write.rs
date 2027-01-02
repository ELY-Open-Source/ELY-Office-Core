mod inject;

use super::*;

pub(super) struct Mark {
    pub(super) bytes: Range<usize>,
    pub(super) start: String,
    pub(super) end: String,
}

pub(super) struct Names {
    used: BTreeSet<String>,
    added: BTreeSet<String>,
    last: usize,
}

impl Names {
    fn new(root: Node<'_, '_>) -> Self {
        let used = root
            .descendants()
            .flat_map(|n| n.attributes())
            .filter(|a| matches!(a.name(), "id" | "name" | "parent-name" | "change-id"))
            .map(|a| a.value().to_owned())
            .collect();
        Self {
            used,
            added: BTreeSet::new(),
            last: 0,
        }
    }
    pub(super) fn next(&mut self, prefix: &str) -> Result<String> {
        loop {
            self.last = self.last.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("{prefix}{}", self.last);
            if self.used.insert(name.clone()) {
                self.added.insert(name.clone());
                return Ok(name);
            }
        }
    }
}

fn removed(node: Node<'_, '_>, keys: &mut BTreeSet<String>) {
    for n in node.descendants().filter(Node::is_element) {
        for a in n.attributes() {
            if matches!(
                (a.namespace(), a.name()),
                (Some(XML | TEXT | odf::DRAW), "id") | (Some(OFFICE | odf::DRAW), "name")
            ) {
                keys.insert(a.value().to_owned());
            }
        }
    }
}

fn check_targets(root: Node<'_, '_>, parts: &Parts, keys: &BTreeSet<String>) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let names = keys.iter().map(String::as_str).collect::<BTreeSet<_>>();
    odf::verify::verify_targets(root, &names, true)?;
    if root
        .descendants()
        .filter_map(|n| n.attribute((LOEXT, "parent-name")))
        .any(|name| names.contains(name))
    {
        return Err(Error::Unrepresentable);
    }
    for path in parts.names().filter(|name| {
        !matches!(*name, odf::INDEX | CONTENT) && (name.ends_with(".xml") || name.ends_with(".rdf"))
    }) {
        let xml = parts.text(path)?;
        if xml.contains("content.xml#") || xml.contains("&#") {
            odf::verify::verify_targets(parse(xml)?.root_element(), &names, false)?;
        }
    }
    Ok(())
}

fn revisions(before: &Model, id: ObjectId) -> Result<&[Revision]> {
    match before.revisions(id) {
        Ok(entries) => Ok(entries),
        Err(ModelError::MissingObject(_)) => Ok(&[]),
        Err(e) => Err(e.into()),
    }
}

fn changed(
    before: &Model,
    after: &Model,
    id: ObjectId,
    left: &[CommentId],
    right: &[CommentId],
) -> Result<bool> {
    let old = revisions(before, id)?;
    if old != after.revisions(id)? || left != right {
        return Ok(true);
    }
    if old.is_empty() && left.is_empty() {
        return Ok(false);
    }
    for &key in left {
        if before.comment(key)? != after.comment(key)?
            || before.comment_thread(key)? != after.comment_thread(key)?
        {
            return Ok(true);
        }
    }
    Ok(before.object(id)? != after.object(id)?
        || before.text_formats(id)? != after.text_formats(id)?
        || before.paragraph_format(id)? != after.paragraph_format(id)?
        || before.paragraph_properties(id)? != after.paragraph_properties(id)?
        || before.object_style(id)? != after.object_style(id)?)
}

fn remove(pair: &Pair<'_, '_>, edits: &mut Edits) {
    edits.replace(pair.open.range(), String::new());
    if let Some(close) = pair.close {
        edits.replace(close.range(), String::new());
    }
}

fn strip(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    mapped: Option<&[runs::Span]>,
    parsed: &Parsed<'_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    if old != new && mapped.is_none() && p.children().all(|n| marker(n) || text::plain(n)) {
        return edits.set_inner(
            p,
            text::content(new, p.lookup_namespace_uri(Some("text")) != Some(TEXT))?,
        );
    }
    for change in &parsed.changes {
        remove(&change.pair, edits);
    }
    for thread in &parsed.discussions {
        for pair in &thread.marks {
            remove(pair, edits);
        }
    }
    if old == new {
        return Ok(());
    }
    if let Some(ranges) = mapped {
        return runs::write(p, old, new, ranges, edits);
    }
    let (removed, inserted) = eoc_model::text_change(old, new);
    let mut ranges = Vec::new();
    let mut cursor = 0;
    text::decode(p, old.len(), |_, _, _, bytes| {
        let bytes = bytes.start.min(old.len())..bytes.end.min(old.len());
        if !bytes.is_empty() {
            let end = if bytes.end >= removed.end {
                bytes.end - removed.len() + inserted.len()
            } else if bytes.end > removed.start {
                removed.start + inserted.len()
            } else {
                bytes.end
            };
            ranges.try_reserve(1).map_err(|_| Error::Limit)?;
            ranges.push((bytes, cursor..end));
            cursor = end;
        }
        Ok(())
    })?;
    if ranges.is_empty() {
        return edits.append(p, text::content(new, true)?);
    }
    runs::write(p, old, new, &ranges, edits)
}

fn deleted(
    value: &str,
    formats: &[TextFormat],
    styles: &mut properties::Styles<'_, '_>,
) -> Result<String> {
    let mut xml = String::from("<text:p>");
    let mut cursor = 0;
    for span in formats {
        xml.push_str(&text::content(
            value
                .get(cursor..span.bytes.start)
                .ok_or(Error::Unrepresentable)?,
            false,
        )?);
        let style = styles.character(&span.format)?;
        let selected = value
            .get(span.bytes.clone())
            .ok_or(Error::Unrepresentable)?;
        xml.push_str(&format!(
            r#"<text:span text:style-name="{}">{}</text:span>"#,
            escape(&style)?,
            text::content(selected, false)?
        ));
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        cursor = span.bytes.end;
    }
    xml.push_str(&text::content(
        value.get(cursor..).ok_or(Error::Unrepresentable)?,
        false,
    )?);
    xml.push_str("</text:p>");
    Ok(xml)
}

fn declare(
    rev: &Revision,
    name: &str,
    styles: &mut properties::Styles<'_, '_>,
) -> Result<(Mark, String)> {
    let time = rev.created_unix_ms.ok_or(Error::Unrepresentable)?;
    let meta = metadata_xml(&rev.author, time)?;
    if rev.end {
        return Err(Error::Unrepresentable);
    }
    let (tag, removed) = match &rev.kind {
        RevisionKind::Insertion => ("insertion", String::new()),
        RevisionKind::Deletion { text, formats } => ("deletion", deleted(text, formats, styles)?),
        RevisionKind::MoveFrom { .. }
        | RevisionKind::MoveTo
        | RevisionKind::Formatting { .. }
        | RevisionKind::Paragraph { .. } => {
            return Err(Error::Unrepresentable);
        }
    };
    let region = format!(
        r#"<text:changed-region xmlns:text="{TEXT}" xmlns:office="{OFFICE}" xml:id="{name}" text:id="{name}"><text:{tag}><office:change-info>{meta}</office:change-info>{removed}</text:{tag}></text:changed-region>"#
    );
    let mark = |suffix: &str| {
        format!(r#"<text:change{suffix} xmlns:text="{TEXT}" text:change-id="{name}"/>"#)
    };
    let (start, end) = if rev.bytes.is_empty() {
        (mark(""), String::new())
    } else {
        (mark("-start"), mark("-end"))
    };
    Ok((
        Mark {
            start,
            end,
            bytes: rev.bytes.clone(),
        },
        region,
    ))
}

fn declarations(body: Node<'_, '_>, xml: String, edits: &mut Edits) -> Result<()> {
    if xml.is_empty() {
        return Ok(());
    }
    let mut groups = body
        .children()
        .filter(|n| n.has_tag_name((TEXT, "tracked-changes")));
    if let Some(group) = groups.next() {
        if groups.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        return edits.append(group, xml);
    }
    let holder =
        format!(r#"<text:tracked-changes xmlns:text="{TEXT}">{xml}</text:tracked-changes>"#);
    let at = body
        .children()
        .find(|n| n.is_element() && !n.has_tag_name((OFFICE, "forms")))
        .ok_or(Error::Unrepresentable)?
        .range()
        .start;
    edits.replace(at..at, holder);
    Ok(())
}

fn prior(
    model: &Model,
    id: ObjectId,
    parsed: &Parsed<'_, '_>,
) -> Result<BTreeMap<RevisionId, usize>> {
    let entries = revisions(model, id)?;
    if entries.len() != parsed.changes.len() {
        return Err(Error::Unrepresentable);
    }
    let mut result = BTreeMap::new();
    for (index, (rev, change)) in entries.iter().zip(&parsed.changes).enumerate() {
        if rev.bytes != change.pair.bytes
            || rev.author != change.author
            || rev.created_unix_ms != Some(change.time)
            || rev.kind != change.kind
        {
            return Err(Error::Unrepresentable);
        }
        result.insert(rev.id, index);
    }
    Ok(result)
}

fn discussions<'r, 'a, 'i>(
    model: &Model,
    ids: &[CommentId],
    parsed: &'r Parsed<'a, 'i>,
) -> Result<BTreeMap<CommentId, &'r Discussion<'a, 'i>>> {
    if ids.len() != parsed.discussions.len() {
        return Err(Error::Unrepresentable);
    }
    let mut ordered = Vec::new();
    ordered
        .try_reserve_exact(ids.len())
        .map_err(|_| Error::Limit)?;
    for &key in ids {
        let root = model.comment(key)?;
        let CommentTarget::Text { bytes, .. } = &root.target else {
            return Err(Error::Unrepresentable);
        };
        ordered.push((bytes.start, key, root, model.comment_thread(key)?));
    }
    ordered.sort_by_key(|item| item.0);
    let mut selected = BTreeMap::new();
    for ((_, key, root, thread), found) in ordered.into_iter().zip(&parsed.discussions) {
        if root != &found.root || thread != &found.thread {
            return Err(Error::Unrepresentable);
        }
        selected.insert(key, found);
    }
    Ok(selected)
}

/// The source without the comments and changes of paragraphs that go. None when there are none.
pub(crate) fn release(parts: &Parts, before: &Model, after: &Model) -> Result<Option<Parts>> {
    let ids: Vec<_> = (before.order().iter().copied())
        .filter(|&id| matches!(before.object(id), Ok(Object::Paragraph(_))))
        .collect();
    let gone: BTreeSet<_> = (ids.iter().copied())
        .filter(|&id| after.object(id).is_err())
        .collect();
    if gone.is_empty() {
        return Ok(None);
    }
    let comments = comments::index(before)?;
    let noted = |id: ObjectId| {
        comments.contains_key(&id) || before.revisions(id).is_ok_and(|all| !all.is_empty())
    };
    if !gone.iter().any(|&id| noted(id)) {
        return Ok(None);
    }
    let xml = parts.text(CONTENT)?;
    let tree = parse(xml)?;
    let body = odf::body(tree.root_element(), DocumentApp::Doc)?;
    let sheet = parts
        .contains(STYLES)
        .then(|| parts.text(STYLES).and_then(parse))
        .transpose()?;
    let reader = Reader::new(body, sheet.as_ref().map(|s| s.root_element()))?;
    let nodes: Vec<_> = units(body)
        .filter(|p| !pictures::frames(*p).any(|frame| pictures::standalone(*p, frame)))
        .collect();
    if nodes.len() != ids.len() {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    let mut keys = BTreeSet::new();
    let mut budget = MAX_EXPANDED_BYTES;
    for (p, id) in nodes.into_iter().zip(ids) {
        if !gone.contains(&id) || !noted(id) {
            continue;
        }
        let parsed = reader.parse(p, id, paragraph(before, id)?, &mut budget, None)?;
        let known = comments.get(&id).map(Vec::as_slice).unwrap_or_default();
        let changes = prior(before, id, &parsed)?.into_values();
        let changes = changes.map(|slot| &parsed.changes[slot]);
        let mut pairs = Vec::new();
        for change in changes {
            removed(change.region, &mut keys);
            edits.replace(change.region.range(), String::new());
            pairs.push(&change.pair);
        }
        let discussions = discussions(before, known, &parsed)?;
        pairs.extend(discussions.values().flat_map(|found| &found.marks));
        for pair in pairs {
            removed(pair.open, &mut keys);
            for mark in std::iter::once(pair.open).chain(pair.close) {
                edits.replace(mark.range(), String::new());
            }
        }
    }
    let value = edits.apply(xml)?;
    check_targets(parse(&value)?.root_element(), parts, &keys)?;
    let mut source = parts.clone();
    source.set(CONTENT, value)?;
    Ok(Some(source))
}

pub(super) fn prepare(
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[(usize, ObjectId)],
) -> Result<Pending> {
    let mut pending = Pending {
        paragraphs: BTreeMap::new(),
        local_extension: None,
        removed: BTreeSet::new(),
    };
    let previous = comments::index(before)?;
    let current = comments::index(after)?;
    for &(index, id) in ids {
        let left = previous.get(&id).map(Vec::as_slice).unwrap_or_default();
        let right = current.get(&id).map(Vec::as_slice).unwrap_or_default();
        if changed(before, after, id, left, right)? {
            pending.paragraphs.insert(index, (id, Vec::new()));
        }
    }
    if pending.paragraphs.is_empty() {
        return Ok(pending);
    }
    let xml = out.text(CONTENT)?;
    let tree = parse(xml)?;
    let root = tree.root_element();
    let body = odf::body(root, DocumentApp::Doc)?;
    let sheet = out
        .contains(STYLES)
        .then(|| out.text(STYLES).and_then(parse))
        .transpose()?;
    let sheet = sheet.as_ref().map(|s| s.root_element());
    let reader = Reader::new(body, sheet)?;
    if let Some(local) = odf::extension(root)
        && root.lookup_namespace_uri(local.name()) != Some(LOEXT)
    {
        pending.local_extension = Some(local.name().unwrap_or("loext").to_owned());
    }
    let mut styles = properties::Styles::new(root, sheet)?;
    let mut edits = Edits::default();
    let mut names = Names::new(root);
    let mut additions = String::new();
    let mut budget = MAX_EXPANDED_BYTES;
    for (index, p) in units(body).enumerate() {
        let Some((id, marks)) = pending.paragraphs.get_mut(&index) else {
            continue;
        };
        let id = *id;
        if protected(p)?
            || after.copy_source(id).is_some()
            || !after.paragraph_properties(id)?.references.is_empty()
        {
            return Err(Error::Unrepresentable);
        }
        let new = paragraph(after, id)?;
        let old = if present(p) {
            paragraph(before, id)?
        } else {
            new
        };
        let parsed = reader.parse(p, id, old, &mut budget, None)?;
        let mut existing = prior(before, id, &parsed)?;
        let left = previous.get(&id).map(Vec::as_slice).unwrap_or_default();
        let discussions = discussions(before, left, &parsed)?;
        if present(p) {
            strip(p, old, new, after.text_edits(id), &parsed, &mut edits)?;
        }
        for rev in after.revisions(id)? {
            let mark = if let Some(slot) = existing.remove(&rev.id) {
                let old = &parsed.changes[slot];
                if old.author != rev.author
                    || Some(old.time) != rev.created_unix_ms
                    || old.kind != rev.kind
                {
                    return Err(Error::Unrepresentable);
                }
                Mark {
                    bytes: rev.bytes.clone(),
                    start: raw(old.pair.open).to_owned(),
                    end: old.pair.close.map(raw).unwrap_or_default().to_owned(),
                }
            } else {
                let name = names.next("eocChange")?;
                let (mark, region) = declare(rev, &name, &mut styles)?;
                charge(&mut budget, region.len())?;
                additions.push_str(&region);
                mark
            };
            marks.push(mark);
        }
        for slot in existing.into_values() {
            let region = parsed.changes[slot].region;
            removed(region, &mut pending.removed);
            edits.replace(region.range(), String::new());
        }
        for (&key, source) in &discussions {
            if matches!(after.comment(key), Err(ModelError::MissingComment(_))) {
                for pair in &source.marks {
                    removed(pair.open, &mut pending.removed);
                }
            }
        }
        for &key in current.get(&id).into_iter().flatten() {
            comments::marks(
                after.comment(key)?,
                after.comment_thread(key)?,
                discussions.get(&key).copied(),
                reader.extended,
                &mut names,
                marks,
            )?;
        }
        for mark in marks {
            charge(
                &mut budget,
                mark.start.len() + mark.end.len() + size_of::<Mark>(),
            )?;
        }
    }
    check_targets(root, out, &names.added)?;
    declarations(body, additions, &mut edits)?;
    styles.finish(&mut edits)?;
    let value = edits.apply(xml)?;
    if value != xml {
        out.set(CONTENT, value)?;
    }
    Ok(pending)
}

pub(super) fn finish(pending: Pending, after: &Model, out: &mut Parts) -> Result<()> {
    if pending.paragraphs.is_empty() {
        return Ok(());
    }
    let xml = out.text(CONTENT)?;
    let tree = parse(xml)?;
    let body = odf::body(tree.root_element(), DocumentApp::Doc)?;
    let mut edits = Edits::default();
    let mut count = 0;
    for (index, p) in units(body).enumerate() {
        let Some((id, marks)) = pending.paragraphs.get(&index) else {
            continue;
        };
        inject::marks(p, paragraph(after, *id)?, marks, &mut edits)?;
        count += 1;
    }
    if count != pending.paragraphs.len() {
        return Err(Error::Unrepresentable);
    }
    let mut content = edits.apply(xml)?;
    if let Some(prefix) = pending.local_extension {
        let fresh = parse(&content)?;
        let root = fresh.root_element();
        if odf::extension(root).is_none() {
            let mut name = prefix;
            let mut index = 0usize;
            while root.lookup_namespace_uri(Some(&name)).is_some() {
                name = format!("loext{index}");
                index += 1;
            }
            let at = root
                .attribute_node((OFFICE, "version"))
                .ok_or(Error::InvalidPackage)?
                .range()
                .start;
            content.insert_str(at, &format!(r#"xmlns:{name}="{LOEXT}" "#));
        }
    }
    let saved = parse(&content)?;
    check_targets(saved.root_element(), out, &pending.removed)?;
    let sheet = out
        .contains(STYLES)
        .then(|| out.text(STYLES).and_then(parse))
        .transpose()?;
    let body = odf::body(saved.root_element(), DocumentApp::Doc)?;
    let reader = Reader::new(body, sheet.as_ref().map(|s| s.root_element()))?;
    let comments = comments::index(after)?;
    let mut budget = MAX_EXPANDED_BYTES;
    for (index, p) in units(body).enumerate() {
        let Some((id, _)) = pending.paragraphs.get(&index) else {
            continue;
        };
        let parsed = reader.parse(p, *id, paragraph(after, *id)?, &mut budget, None)?;
        prior(after, *id, &parsed)?;
        let ids = comments.get(id).map(Vec::as_slice).unwrap_or_default();
        discussions(after, ids, &parsed)?;
    }
    out.set(CONTENT, content)
}
