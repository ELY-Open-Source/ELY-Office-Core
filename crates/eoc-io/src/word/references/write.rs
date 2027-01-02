use super::*;
use crate::word::{self, Paragraph, body, paragraph_ids};

fn previous(model: &Model, id: ObjectId) -> Result<&[TextReference]> {
    match model.object(id) {
        Ok(eoc_model::Object::Paragraph(_)) => Ok(&model.paragraph_properties(id)?.references),
        Err(eoc_model::ModelError::MissingObject(_)) => Ok(&[]),
        _ => Err(Error::Unrepresentable),
    }
}

/// Whether tracked text was typed at the end of a bookmark. It is placed first and marked then.
fn behind_bookmark(
    (before, old): (&Model, ObjectId),
    (after, new): (&Model, ObjectId),
) -> Result<bool> {
    if !before.revisions(old)?.is_empty() {
        return Ok(false);
    }
    let marks = &before.paragraph_properties(old)?.references;
    let (from, to) = (model_text(before, old)?, model_text(after, new)?);
    let moved = &after.paragraph_properties(new)?.references;
    let change = crate::beside::find(from, to, marks, moved).filter(|change| !change.front);
    Ok(change.is_some_and(|change| {
        let mut ends = marks.iter().filter(|mark| mark.bytes.end == change.at);
        ends.any(|mark| matches!(mark.kind, ReferenceKind::Bookmark(_)))
    }))
}

fn changed(before: &Model, after: &Model) -> Result<(BTreeSet<ObjectId>, BTreeSet<String>)> {
    let mut changed = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut budget = MAX_EXPANDED_BYTES;
    for id in after.walk_text() {
        if !matches!(after.object(id)?, eoc_model::Object::Paragraph(_)) {
            continue;
        }
        let old = previous(before, id)?;
        let properties = after.paragraph_properties(id)?;
        let new = &properties.references;
        let listed = properties.continues_contents && before.object(id).is_ok();
        if old == new
            && (old.is_empty() && !listed || model_text(before, id)? == model_text(after, id)?)
        {
            continue;
        }
        if !old.is_empty()
            && old.len() == new.len()
            && old.iter().zip(new).all(|(l, r)| {
                matches!(
                    l.kind,
                    ReferenceKind::Bookmark(_)
                        | ReferenceKind::Footnote(_)
                        | ReferenceKind::Endnote(_)
                ) && l.kind == r.kind
            })
            && (!before.revisions(id)?.is_empty() || !after.revisions(id)?.is_empty())
            && !behind_bookmark((before, id), (after, id))?
        {
            continue;
        }
        // The text of decided changes is written with them.
        let kinds =
            |refs: &[TextReference]| refs.iter().map(|r| r.kind.clone()).collect::<Vec<_>>();
        if !old.is_empty()
            && kinds(old) == kinds(new)
            && !before.revisions(id)?.is_empty()
            && !after.decided_revisions(id)?.is_empty()
        {
            continue;
        }
        changed.insert(id);
        for item in new {
            if let ReferenceKind::Hyperlink(target) = &item.kind
                && !target.starts_with('#')
                && !targets.contains(target)
            {
                charge(&mut budget, target.len())?;
                targets.insert(target.clone());
            }
        }
    }
    Ok((changed, targets))
}

struct Bookmarks<'a> {
    ids: BTreeSet<i64>,
    names: BTreeSet<&'a str>,
    next: i64,
}

impl<'a> Bookmarks<'a> {
    fn new(root: Node<'a, '_>, w: &str, changed: &BTreeSet<usize>) -> Self {
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for node in root
            .descendants()
            .filter(|n| n.has_tag_name((w, "bookmarkStart")) || n.has_tag_name((w, "bookmarkEnd")))
        {
            if let Ok(id) = notes::id(node, w) {
                ids.insert(id);
            }
            if let Some(name) = node.attribute((w, "name"))
                && !changed.contains(&node.range().start)
            {
                names.insert(name);
            }
        }
        Self {
            ids,
            names,
            next: 0,
        }
    }

    fn bind(
        &mut self,
        p: Node<'_, '_>,
        w: &str,
        refs: &'a [TextReference],
    ) -> Result<BTreeMap<usize, i64>> {
        let original: BTreeMap<_, _> = p
            .descendants()
            .filter(|n| n.has_tag_name((w, "bookmarkStart")))
            .filter_map(|n| Some((n.attribute((w, "name"))?, notes::id(n, w).ok()?)))
            .collect();
        let mut result = BTreeMap::new();
        for (i, entry) in refs.iter().enumerate() {
            let ReferenceKind::Bookmark(name) = &entry.kind else {
                continue;
            };
            if !self.names.insert(name.as_str()) {
                return Err(Error::Unrepresentable);
            }
            let id = if let Some(old) = original.get(name.as_str()) {
                *old
            } else {
                while !self.ids.insert(self.next) {
                    self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
                }
                self.next
            };
            result.insert(i, id);
        }
        Ok(result)
    }
}

fn editable_kinds(
    old: &[TextReference],
    new: &[TextReference],
    p: Node<'_, '_>,
    w: &str,
    bindings: &emit::Bindings<'_>,
) -> bool {
    if old.len() != new.len() {
        return false;
    }
    let mut notes = p.descendants().filter(|n| note_kind(*n, w).is_some());
    for (index, (left, right)) in old.iter().zip(new).enumerate() {
        if let Some((kind, note)) = notes::Kind::from_ref(&left.kind) {
            let Some((other, replacement)) = notes::Kind::from_ref(&right.kind) else {
                return false;
            };
            if kind != other
                || note.citation != replacement.citation
                || notes.next().and_then(|n| notes::id(n, w).ok())
                    != bindings.notes.get(&index).copied()
            {
                return false;
            }
        } else if left.kind != right.kind
            && !match (&left.kind, &right.kind) {
                (ReferenceKind::Field(_), ReferenceKind::Field(_)) => true,
                (ReferenceKind::Hyperlink(a), ReferenceKind::Hyperlink(b)) => {
                    a.starts_with('#') && b.starts_with('#')
                }
                _ => false,
            }
        {
            return false;
        }
    }
    true
}

// Equal reference boundaries allow in-place updates of field results without rebuilding their runs.
fn local(
    p: Node<'_, '_>,
    w: &str,
    parsed: &Paragraph<'_, '_>,
    text: &str,
    sources: &[Range<usize>],
    (old, new): (&[TextReference], &[TextReference]),
    edits: &mut Edits,
) -> Result<bool> {
    let mut edges = BTreeMap::from([(0, 0), (parsed.text.len(), text.len())]);
    if parsed.text.is_empty() && !text.is_empty() {
        return Ok(false);
    }
    for (left, right) in old.iter().zip(new) {
        for (a, b) in [
            (left.bytes.start, right.bytes.start),
            (left.bytes.end, right.bytes.end),
        ] {
            if edges.insert(a, b).is_some_and(|v| v != b) {
                return Ok(false);
            }
        }
    }
    let mut previous = (0, 0);
    let mut changes = Vec::new();
    for (a, b) in edges {
        let Some(current) = parsed.text.get(previous.0..a) else {
            return Ok(false);
        };
        let Some(next) = text.get(previous.1..b) else {
            return Ok(false);
        };
        let start = previous.0;
        previous = (a, b);
        if current == next {
            continue;
        }
        let (range, inserted) = eoc_model::text_change(current, next);
        let index = parsed.segments.partition_point(|s| s.bytes.end <= start);
        let count = changes.len();
        for s in parsed.segments[index..]
            .iter()
            .take_while(|s| s.bytes.start < a)
        {
            if s.bytes.start < start || s.bytes.end > a {
                return Ok(false);
            }
            let span = s.bytes.start - start..s.bytes.end - start;
            let Some(value) = fields::splice(current, span, &range, inserted) else {
                continue;
            };
            for n in s.node.ancestors().skip(1).take_while(|n| *n != p) {
                let passes = n.tag_name().namespace() == Some(w)
                    && match n.tag_name().name() {
                        "r" | "fldSimple" | "hyperlink" | "sdt" => true,
                        "sdtContent" => crate::word::controls::editable(n, p, w)?,
                        _ => false,
                    };
                if !passes {
                    return Ok(false);
                }
            }
            changes.push((s, value));
        }
        if changes.len() == count {
            return Ok(false);
        }
    }
    for (s, value) in changes {
        crate::word::runs::replace(s.node, w, &parsed.text[s.bytes.clone()], &value, edits)?;
    }
    fields::patch(p, w, sources, (old, new), edits)?;
    let mut links = p
        .descendants()
        .filter(|n| n.has_tag_name((w, "hyperlink")) && xml::selected(*n));
    for (left, right) in old.iter().zip(new) {
        let (ReferenceKind::Hyperlink(before), ReferenceKind::Hyperlink(after)) =
            (&left.kind, &right.kind)
        else {
            continue;
        };
        let node = links.next().ok_or(Error::Unrepresentable)?;
        if before != after {
            let anchor = node
                .attribute_node((w, "anchor"))
                .ok_or(Error::Unrepresentable)?;
            let name = after.strip_prefix('#').ok_or(Error::Unrepresentable)?;
            edits.replace(anchor.range_value(), attribute(name)?);
        }
    }
    Ok(true)
}

fn paragraphs<'a, 'i>(
    doc: &'a roxmltree::Document<'i>,
    book: &Opc<'_>,
    ids: &BTreeMap<usize, ObjectId>,
) -> Result<Vec<(Node<'a, 'i>, ObjectId)>> {
    let w = book.class.word();
    let root = body(doc.root_element(), book.class)?;
    let paragraphs: Vec<_> = word::paragraphs(root, w)
        .enumerate()
        .filter_map(|(i, p)| Some((p, *ids.get(&i)?)))
        .collect();
    if paragraphs.len() != ids.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(paragraphs)
}

fn verify(
    out: &Parts,
    ids: &BTreeMap<usize, ObjectId>,
    (before, model): (&Model, &Model),
    late: &BTreeSet<ObjectId>,
) -> Result<()> {
    let book = Opc::open(out)?;
    let doc = xml::parse(book.xml(book.main)?)?;
    let mut reader = Reader::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    let lists = Lists::new(body(doc.root_element(), book.class)?, book.class.word())?;
    let wanted = lists::wanted(model)?;
    for (p, id) in paragraphs(&doc, &book, ids)? {
        let actual = collect(p, book.class.word())?;
        let role = lists.role(p);
        let refs = reader.scan(&book, p, &actual.segments, role, &mut remaining)?;
        let member = |role| matches!(role, Some(Role::Middle | Role::Last));
        if actual.text != model_text(model, id)?
            || member(role) != member(wanted.get(&id).copied())
            || refs.references != model.paragraph_properties(id)?.references
        {
            return Err(Error::Unrepresentable);
        }
        // Formats that are still to be written cannot be there yet.
        if !late.contains(&id)
            && previous(before, id)?
                .iter()
                .any(|r| matches!(r.kind, ReferenceKind::Field(_)))
        {
            merge::verify(&actual.segments, book.class.word(), model, id)?;
        }
    }
    Ok(())
}

pub(in crate::word) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    late: &BTreeSet<ObjectId>,
    out: &mut Parts,
) -> Result<()> {
    let (mut changed, targets) = changed(before, after)?;
    let wanted = lists::wanted(after)?;
    if changed.is_empty() && wanted.is_empty() {
        return Ok(());
    }
    // A list that is new to this document gets both ends of its field.
    let mut created = BTreeSet::new();
    let mut fresh = false;
    for id in after.walk_text() {
        let Some(role) = wanted.get(&id) else {
            continue;
        };
        if *role == Role::First {
            let known = |model: &Model| -> Result<bool> {
                Ok(model.object(id).is_ok()
                    && lists::head(model, id)?.is_some()
                    && model.contents_paragraphs(id)?.len() > 1)
            };
            fresh = !known(before)?;
        }
        if fresh && *role != Role::Middle {
            created.insert(id);
            changed.insert(id);
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let ids: BTreeMap<_, _> = paragraph_ids(book, out, after)?
        .into_iter()
        .filter(|(_, id)| changed.contains(id))
        .collect();
    if ids.len() != changed.len() {
        return Err(Error::Unrepresentable);
    }
    let links = crate::opc::attach_word_hyperlinks(book, out, &targets)?;
    let w = book.class.word();
    let source = out.text(book.main)?;
    let document = xml::parse(source)?;
    let paragraphs = paragraphs(&document, book, &ids)?;
    let lists = Lists::new(body(document.root_element(), book.class)?, w)?;
    let marks = paragraphs
        .iter()
        .flat_map(|(p, _)| p.descendants())
        .filter(|n| n.has_tag_name((w, "bookmarkStart")))
        .map(|n| n.range().start)
        .collect();
    let mut names = Bookmarks::new(document.root_element(), w, &marks);
    let mut notes = notes::Writer::default();
    let mut edits = Edits::default();
    let mut reader = Reader::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut budget = MAX_EXPANDED_BYTES;
    for (p, id) in paragraphs {
        let parsed = collect(p, w)?;
        let old = previous(before, id)?;
        let new = &after.paragraph_properties(id)?.references;
        let text = model_text(after, id)?;
        let role = lists.role(p);
        let found = reader
            .scan(book, p, &parsed.segments, role, &mut remaining)
            .map_err(|e| {
                if e == Error::Unsupported {
                    Error::Unrepresentable
                } else {
                    e
                }
            })?;
        let (sources, current) = (found.sources, found.references);
        if old.is_empty() && !current.is_empty() {
            return Err(Error::Unrepresentable);
        }
        let bindings = emit::Bindings {
            links: &links,
            marks: names.bind(p, w, new)?,
            notes: notes.bind(book, p, old, new, &mut budget)?,
            comments: match before.object(id) {
                Ok(_) => crate::word::review::carried(book, (before, after), id, p, w)?,
                Err(_) => Vec::new(),
            },
        };
        let same = !created.contains(&id) && editable_kinds(&current, new, p, w, &bindings);
        if same
            && place::write(
                p,
                w,
                &parsed,
                text,
                &sources,
                (&current, after.paragraph_properties(id)?),
                &mut edits,
            )?
        {
            continue;
        }
        if current.iter().any(merge::field)
            && merge::write(p, w, &parsed, &current, after, id, &mut edits)?
        {
            continue;
        }
        if same && local(p, w, &parsed, text, &sources, (&current, new), &mut edits)? {
            continue;
        }
        // Rebuilding drops what it does not know, so such a paragraph is changed in place.
        if !created.contains(&id)
            && text == parsed.text
            && !emit::ordinary(p, w, Some(book.class.rel()))
            && insert::write(p, w, &parsed, (&current, new), &bindings, &mut edits)?
        {
            continue;
        }
        // Only the file knows what kept markup is, so it cannot be built again.
        if (current.iter().chain(new)).any(|r| matches!(r.kind, ReferenceKind::Kept(_))) {
            return Err(Error::Unrepresentable);
        }
        let role = if created.contains(&id) {
            wanted.get(&id).copied()
        } else {
            role
        };
        let entry = role.is_some() || lists::head(after, id)?.is_some();
        let listed = emit::Listed {
            open: if role == Some(Role::First) {
                lists::head(after, id)?
            } else {
                None
            },
            close: role == Some(Role::Last),
            styles: (entry && text != parsed.text)
                .then(|| emit::entry_styles(after, id, w))
                .transpose()?,
        };
        let content = emit::render(
            book,
            p,
            text,
            (&current, new),
            &bindings,
            &listed,
            &mut budget,
        )?;
        edits.set_inner(p, content)?;
    }
    let result = edits.apply(source)?;
    if result != source {
        out.set(book.main, result)?;
    }
    notes.save(book, out)?;
    verify(out, &ids, (before, after), late)
}
