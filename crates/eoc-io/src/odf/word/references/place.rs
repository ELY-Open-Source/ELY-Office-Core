//! Text typed beside a field, a link or a bookmark, which stays out of it as in Word.
use super::*;

fn bookmark(node: Node<'_, '_>) -> bool {
    let name = node.tag_name().name();
    node.tag_name().namespace() == Some(TEXT)
        && (name.starts_with("bookmark") || name.starts_with("reference-mark"))
        && !name.ends_with("-ref")
}

/// The markup of an element around its content.
fn shell(node: Node<'_, '_>) -> Result<(String, String)> {
    let inner = (node.first_child(), node.last_child());
    let (Some(first), Some(last)) = inner else {
        return Err(Error::Unrepresentable);
    };
    let (xml, outer) = (node.document().input_text(), node.range());
    Ok((
        xml[outer.start..first.range().start].to_owned(),
        xml[last.range().end..outer.end].to_owned(),
    ))
}

/// Returns nothing when the change is of another kind or its place is not clear.
pub(super) fn write(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    refs: &[TextReference],
    source: &[Source<'_, '_>],
) -> Result<Option<String>> {
    let marks: Vec<_> = source.iter().map(|s| s.value.clone()).collect();
    let Some(change) = crate::beside::find(old, new, &marks, refs) else {
        return Ok(None);
    };
    let solid = || {
        let pairs = source.iter().zip(refs);
        pairs.filter(|(s, _)| !matches!(s.value.kind, ReferenceKind::Bookmark(_)))
    };
    let mut edits = Edits::default();
    let declared = |node: Node<'_, '_>| node.lookup_namespace_uri(Some("text")) == Some(TEXT);
    if change.front {
        let moved = solid().filter(|(s, r)| s.value.bytes.start != r.bytes.start);
        let Some(first) = moved.map(|(s, _)| s.node).min_by_key(|n| n.range().start) else {
            return Ok(None);
        };
        let at = first.range().start;
        let holder = first.parent_element().unwrap_or(p);
        edits.replace(at..at, text::content(change.added, !declared(holder))?);
        return edits.apply_node(p).map(Some);
    }
    let mut base = None;
    text::decode(p, old.len(), |node, _, _, bytes| {
        if !bytes.is_empty() && bytes.end.min(old.len()) <= change.at {
            base = Some(node);
        }
        Ok(())
    })?;
    let ends = solid().filter(|(s, r)| s.value.bytes.end == change.at && r.bytes.end == change.at);
    let base = (ends.map(|(s, _)| s.node).chain(base)).max_by_key(|n| n.range().end);
    let Some(base) = base else {
        return Ok(None);
    };
    // At the same place the text stands behind every start and end of a bookmark.
    let mut last = base;
    loop {
        last = match (last.next_sibling(), last.parent_element()) {
            (Some(next), _) if bookmark(next) => next,
            (None, Some(span))
                if span != p
                    && span.has_tag_name((TEXT, "span"))
                    && span.next_sibling().is_some_and(bookmark) =>
            {
                span
            }
            _ => break,
        };
    }
    let holder = last.parent_element().unwrap_or(p);
    let mut xml = text::content(change.added, !declared(holder))?;
    // Text behind a link has no format. Otherwise it goes on with the format of what stands before it.
    if !base.has_tag_name((TEXT, "a")) {
        for span in base.ancestors().skip(1).take_while(|n| *n != holder) {
            if !span.has_tag_name((TEXT, "span")) {
                return Ok(None);
            }
            let (start, end) = shell(span)?;
            xml = format!("{start}{xml}{end}");
        }
    }
    let at = last.range().end;
    edits.replace(at..at, xml);
    edits.apply_node(p).map(Some)
}
