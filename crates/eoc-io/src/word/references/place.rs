//! Text typed beside a field, a link, a bookmark or kept markup, which gets a run of its own as in Word.
use super::*;
use crate::beside::find;
use crate::word::{Paragraph, content, prefix};

/// Whether an edit put text beside a mark, so that the text needs a run of its own.
pub(super) fn applies(before: (&Model, ObjectId), after: (&Model, ObjectId)) -> Result<bool> {
    let old = &before.0.paragraph_properties(before.1)?.references;
    let new = &after.0.paragraph_properties(after.1)?.references;
    let (from, to) = (
        model_text(before.0, before.1)?,
        model_text(after.0, after.1)?,
    );
    Ok(find(from, to, old, new).is_some())
}

fn is(node: Node<'_, '_>, w: &str, name: &str) -> bool {
    node.has_tag_name((w, name))
}

fn properties<'a>(run: Node<'a, '_>, w: &str) -> &'a str {
    run.first_element_child()
        .filter(|n| is(*n, w, "rPr"))
        .map_or("", |pr| &run.document().input_text()[pr.range()])
}

/// Returns false when the change is of another kind or its place is not clear.
pub(super) fn write(
    p: Node<'_, '_>,
    w: &str,
    parsed: &Paragraph<'_, '_>,
    text: &str,
    sources: &[Range<usize>],
    (old, after): (&[TextReference], &eoc_model::ParagraphProperties),
    edits: &mut Edits,
) -> Result<bool> {
    let new = after.references.as_slice();
    let Some(change) = find(&parsed.text, text, old, new) else {
        return Ok(false);
    };
    let items = || {
        let marks = old.iter().zip(new).zip(sources);
        marks.filter(|((left, _), _)| !matches!(left.kind, ReferenceKind::Bookmark(_)))
    };
    // The markup that the new run stands behind, or before.
    let edge = if change.front {
        let starts = items().filter(|((left, right), _)| left.bytes.start != right.bytes.start);
        starts.map(|(_, source)| source.start).min()
    } else {
        let ends = items().filter(|((_, right), _)| right.bytes.end == change.at);
        let ends = ends.map(|(_, source)| source.end);
        let letters = parsed
            .segments
            .iter()
            .take_while(|s| s.bytes.end <= change.at);
        ends.chain(letters.map(|s| s.node.range().end)).max()
    };
    let Some(edge) = edge else {
        return Ok(false);
    };
    let mark = p.descendants().filter(Node::is_element).find(|n| {
        let range = n.range();
        *n != p && edge == if change.front { range.start } else { range.end }
    });
    let Some(mut anchor) = mark else {
        return Ok(false);
    };
    let filled = |n: &Node<'_, '_>| !whitespace(*n) && !is(*n, w, "rPr") && !is(*n, w, "pPr");
    let last = |n: Node<'_, '_>| {
        if change.front {
            !n.prev_siblings().skip(1).any(|n| filled(&n))
        } else {
            !n.next_siblings().skip(1).any(|n| filled(&n))
        }
    };
    let place = |node: Node<'_, '_>| {
        let range = node.range();
        if change.front { range.start } else { range.end }
    };
    if let Some(run) = anchor.parent_element().filter(|n| is(*n, w, "r")) {
        if !last(anchor) {
            let at = place(anchor);
            edits.replace(at..at, content(&prefix(run, w)?, change.added)?);
            return Ok(true);
        }
        anchor = run;
    }
    // Markup that goes on behind the new text takes it in, as a control of the model does. Everything else
    // is left behind it.
    let held = (after.controls.iter().map(|control| &control.bytes))
        .any(|bytes| bytes.start <= change.at && bytes.end >= change.at + change.added.len());
    let goes_on = |node: Node<'_, '_>| {
        is(node, w, "sdtContent") && held
            || items().any(|((_, right), source)| {
                source.start == node.range().start
                    && right.bytes.start <= change.at
                    && right.bytes.end > change.at
            })
    };
    while let Some(parent) = anchor.parent_element().filter(|n| *n != p) {
        if goes_on(parent) || is(parent, w, "sdtContent") && !last(anchor) {
            break;
        }
        if !last(anchor) {
            return Ok(false);
        }
        anchor = parent;
    }
    let name = prefix(p, w)?;
    // Word gives the text the format of the field it follows, and that of the text in front of a note mark.
    let run = if anchor.descendants().any(|n| note_kind(n, w).is_some()) {
        let before = parsed.segments.iter().rev();
        before
            .filter(|s| s.node.range().end <= anchor.range().start)
            .find_map(|s| s.node.parent_element())
    } else if is(anchor, w, "fldSimple") {
        anchor.descendants().rfind(|n| is(*n, w, "r"))
    } else {
        Some(anchor).filter(|n| is(*n, w, "r"))
    };
    let format = run.map_or("", |run| properties(run, w));
    let inner = content(&name, change.added)?;
    if !change.front {
        // At the same place Word puts the text behind every start and end of a bookmark.
        let skipped = |n: &Node<'_, '_>| {
            let name = n.tag_name().name();
            n.tag_name().namespace() == Some(w)
                && matches!(name, "bookmarkStart" | "bookmarkEnd" | "proofErr")
        };
        let following = anchor.next_siblings().skip(1).filter(|n| !whitespace(*n));
        anchor = following.take_while(skipped).last().unwrap_or(anchor);
    }
    let at = place(anchor);
    edits.replace(at..at, format!("<{name}r>{format}{inner}</{name}r>"));
    Ok(true)
}
