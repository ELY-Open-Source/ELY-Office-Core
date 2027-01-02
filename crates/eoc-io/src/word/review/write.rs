use eoc_model::ReviewDecision;

use super::*;

fn changes_across_mark(
    before: &Model,
    after: &Model,
    id: ObjectId,
    p: Node<'_, '_>,
    w: &str,
) -> Result<bool> {
    let Some(ranges) = after.text_edits(id) else {
        return Ok(false);
    };
    let mut marks = p.children().filter(|n| comments::mark(*n, w)).peekable();
    if marks.peek().is_none() || before.object(id)? == after.object(id)? {
        return Ok(false);
    }
    let old = collect(p, w)?;
    if old.text != model_text(before, id)? {
        return Err(Error::InvalidPackage);
    }
    let new = model_text(after, id)?;
    let changed = |i: usize| -> Result<bool> {
        let (source, target) = &ranges[i];
        Ok(old.text.get(source.clone()).ok_or(Error::Unrepresentable)?
            != new.get(target.clone()).ok_or(Error::Unrepresentable)?)
    };
    let mut previous = None;
    for mark in marks {
        let at = edge(&old.segments, mark.range().start);
        if previous.replace(at) == Some(at) {
            continue;
        }
        let i = ranges.partition_point(|(source, _)| source.end <= at);
        if i > 0 && i < ranges.len() && changed(i - 1)? && changed(i)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the review writer writes the text of this paragraph. It tells then whether the paragraph
/// has another style or format, which is written like any other.
pub(in crate::word) fn defer(
    before: &Model,
    source: ObjectId,
    after: &Model,
    id: ObjectId,
    p: Node<'_, '_>,
    w: &str,
) -> Result<Option<bool>> {
    let old = before.revisions(source)?;
    let new = after.revisions(id)?;
    if old.is_empty()
        && new.is_empty()
        && (source != id || !changes_across_mark(before, after, id, p, w)?)
    {
        return Ok(None);
    }
    let rejected = |key| {
        after
            .decided_revisions(id)
            .is_ok_and(|all| all.contains(&(key, ReviewDecision::Reject)))
    };
    let restored = old.iter().find_map(|r| match &r.kind {
        RevisionKind::Paragraph { previous } if rejected(r.id) => Some(previous),
        _ => None,
    });
    if source != id {
        return Err(Error::Unrepresentable);
    }
    let found = (after.object_style(id)?, after.paragraph_format(id)?);
    let settled = old.iter().any(|r| {
        rejected(r.id) && matches!(r.kind, RevisionKind::Formatting { mark: Some(_), .. })
    });
    let mark = |model: &Model| Ok::<_, Error>(model.paragraph_properties(id)?.mark.clone());
    let remarked = !settled && mark(before)? != mark(after)?;
    if let Some(previous) = restored {
        return if (previous.style, previous.format) == found && !remarked {
            Ok(Some(false))
        } else {
            Err(Error::Unrepresentable)
        };
    }
    let old = (before.object_style(id)?, before.paragraph_format(id)?);
    Ok(Some(old != found || remarked))
}

fn changed(before: &Model, after: &Model, id: ObjectId) -> Result<bool> {
    let new = after.revisions(id)?;
    let old = match before.revisions(id) {
        Ok(old) => old,
        Err(ModelError::MissingObject(_)) => return Ok(!new.is_empty()),
        Err(e) => return Err(e.into()),
    };
    Ok(old != new
        || !new.is_empty()
            && (before.object(id)? != after.object(id)?
                || before.text_formats(id)? != after.text_formats(id)?))
}

/// Writes the changes of the paragraphs that were read from the file and takes them off the list.
fn in_place(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
    revisions: &mut BTreeSet<ObjectId>,
) -> Result<()> {
    if revisions.is_empty() {
        return Ok(());
    }
    let w = book.class.word();
    let source = out.text(book.main)?;
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let body = crate::word::body(root, book.class)?;
    let ids: BTreeMap<_, _> = crate::word::paragraph_ids(book, out, after)?
        .into_iter()
        .filter(|(_, id)| revisions.contains(id))
        .collect();
    let mut batch = render::Batch::new(book, root)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let mut edits = Edits::default();
    for (index, p) in crate::word::paragraphs(body, w).enumerate() {
        let Some(&id) = ids.get(&index) else { continue };
        let parsed = collect(p, w)?;
        let read = before
            .object(id)
            .is_ok_and(|object| *object == Object::Paragraph(parsed.text.clone()));
        // The links of a paragraph are written together with its text, before the changes.
        // Text that was removed in between is not in the file any more, and neither is its run.
        let taken = |r: &Revision| r.kind.removed_text().is_some_and(|text| !text.is_empty());
        let written = !read
            && !after.revisions(id)?.iter().any(taken)
            && before.object(id).is_ok()
            && before.revisions(id)?.is_empty()
            && model_text(after, id)? == parsed.text;
        if !read && !written {
            continue;
        }
        let models = if written {
            let runs = parsed.segments.iter().map(|s| s.bytes.clone());
            let runs: Vec<_> = runs.filter(|bytes| !bytes.is_empty()).collect();
            Some((
                after.read_with(id, &runs, false)?,
                after.read_with(id, &runs, true)?,
            ))
        } else {
            None
        };
        let models = models.as_ref().map(|(before, after)| (before, after));
        match weave::paragraph(
            p,
            w,
            &parsed.segments,
            models.unwrap_or((before, after)),
            id,
            &mut batch,
            &mut budget,
        ) {
            Ok(value) => {
                edits.set_inner(p, value)?;
                revisions.remove(&id);
            }
            Err(Error::Unrepresentable) => {}
            Err(error) => return Err(error),
        }
    }
    let updated = edits.apply(source)?;
    if updated != source {
        out.set(book.main, updated)?;
    }
    Ok(())
}

pub(in crate::word) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    after.validate_revisions()?;
    let mut revisions = BTreeSet::new();
    for id in after.walk() {
        if matches!(after.object(id)?, Object::Paragraph(_)) && changed(before, after, id)? {
            revisions.insert(id);
        }
    }
    if revisions.is_empty()
        && before.comments().next().is_none()
        && after.comments().next().is_none()
    {
        return Ok(());
    }
    in_place(book, before, after, out, &mut revisions)?;
    let w = book.class.word();
    let source = out.text(book.main)?;
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let body = crate::word::body(root, book.class)?;
    let mut comments = comments::Writer::new(book, root, before, after)?;
    if comments.touched().is_empty() && revisions.is_empty() {
        return Ok(());
    }
    let ids: BTreeMap<_, _> = crate::word::paragraph_ids(book, out, after)?
        .into_iter()
        .filter(|(_, id)| comments.touched().contains(id) || revisions.contains(id))
        .collect();
    let mut edits = Edits::default();
    let mut batch = render::Batch::new(book, root)?;
    let mut budget = MAX_EXPANDED_BYTES;
    for (index, p) in crate::word::paragraphs(body, w).enumerate() {
        let Some(&id) = ids.get(&index) else { continue };
        let parsed = collect(p, w)?;
        let found =
            comments::anchors(p, w, &parsed.segments).map_err(|_| Error::Unrepresentable)?;
        let mut found = comments.group(found)?;
        let next = comments.apply(before, after, id, &found, &mut budget)?;
        for anchor in &mut found {
            let Some(goal) = next.iter().find(|goal| goal.key == anchor.key) else {
                continue;
            };
            let held = |spot: CommentSpot| CommentSpot { held: true, ..spot };
            if goal.spot.is_some_and(|spot| spot.held)
                && anchor.bytes == goal.bytes
                && anchor.spot != goal.spot
                && anchor.spot.map(held) == goal.spot
            {
                for key in anchor.keys() {
                    place::hold(p, w, key, &mut edits)?;
                }
                anchor.spot = goal.spot;
            }
        }
        let written = !revisions.remove(&id) && parsed.text == model_text(after, id)?;
        if written && found == next {
            continue;
        }
        // Only the source knows where marks stand among removed text.
        let drawn = match next.iter().any(|anchor| anchor.spot.is_some()) {
            true => Err(Error::Unrepresentable),
            false => render::paragraph(p, w, after, id, &next, &mut batch, &mut budget),
        };
        match drawn {
            Ok(value) => edits.set_inner(p, value)?,
            // Runs that carry notes, links or fields stay as they are and only the marks move.
            Err(Error::Unrepresentable) if written => {
                place::anchors(p, w, &parsed.segments, &found, &next, &mut edits)?;
            }
            Err(error) => return Err(error),
        }
    }
    if !revisions.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let updated = edits.apply(source)?;
    if updated != source {
        out.set(book.main, updated)?;
    }
    comments.save(book, out)
}
