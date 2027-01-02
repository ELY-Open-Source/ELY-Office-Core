//! Joins paragraphs of the source whose ends went away, so that everything else is written in place.

use eoc_model::Kept;

use super::*;

/// Markup between two paragraphs that can stand between the runs of one as well.
pub(super) fn may_go_between(node: Node<'_, '_>, w: &str) -> bool {
    node.tag_name().namespace() == Some(w)
        && matches!(
            node.tag_name().name(),
            "bookmarkStart"
                | "bookmarkEnd"
                | "commentRangeStart"
                | "commentRangeEnd"
                | "permStart"
                | "permEnd"
                | "proofErr"
                | "moveFromRangeStart"
                | "moveFromRangeEnd"
                | "moveToRangeStart"
                | "moveToRangeEnd"
        )
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

/// The properties of a paragraph and the markup behind them.
fn halves<'a, 'i>(p: Node<'a, 'i>, w: &str) -> Result<(Option<Node<'a, 'i>>, &'a str)> {
    let pr = child(p, w, "pPr")?;
    let start = match pr {
        Some(pr) => pr.range().end,
        None => match p.first_child() {
            Some(first) => first.range().start,
            None => return Ok((None, "")),
        },
    };
    let end = p.last_child().map_or(start, |last| last.range().end);
    Ok((pr, &p.document().input_text()[start..end]))
}

/// What stands between two paragraphs of the same parent.
fn between<'a>(first: Node<'a, '_>, next: Node<'a, '_>, w: &str) -> Result<&'a str> {
    let mut node = first;
    loop {
        node = node.next_sibling().ok_or(Error::Unrepresentable)?;
        if node == next {
            break;
        }
        if !whitespace(node) && !may_go_between(node, w) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(&first.document().input_text()[first.range().end..next.range().start])
}

/// The source and its model without the paragraph ends and the rows that decisions took away.
pub(crate) fn join_source(
    parts: &Parts,
    before: &Model,
    after: &Model,
) -> Result<Option<(Parts, Model)>> {
    let left = rows::without_cells(parts, before, after)?;
    let (parts, before) = match &left {
        Some((parts, before)) => (parts, before),
        None => (parts, before),
    };
    let mut gone = before.rows_gone_in(after)?;
    let settled = rows::settled(before, after)?;
    let moves = rows::settled_moves(before, after)?;
    if gone.is_empty()
        && settled.is_empty()
        && moves.is_empty()
        && before.with_joins_of(after)?.is_none()
    {
        return Ok(left);
    }
    let book = Opc::open(parts)?;
    let w = book.class.word();
    let source = &rows::without_marks(&book, parts.text(book.main)?, &moves)?;
    let doc = xml::parse(source)?;
    let body = crate::word::body(doc.root_element(), book.class)?;
    let places = crate::word::paragraph_places(body, book.class, before)?;
    let places: BTreeMap<_, _> = places.into_iter().map(|(p, id)| (id, p)).collect();
    let mut edits = Edits::default();
    gone.retain(|(table, rows)| rows::take_out(before, *table, rows, (&places, w), &mut edits));
    let rest = before.without_rows(&gone)?;
    let model = rest.with_joins_of(after)?;
    rows::settle(settled, (&places, w), &mut edits)?;
    for id in after.walk_text() {
        if !matches!(after.object(id)?, Object::Paragraph(_)) || before.object(id).is_err() {
            continue;
        }
        let pieces = after.joined_paragraphs(id)?.iter();
        let mut pieces = pieces
            .filter(|piece| before.object(piece.id).is_ok())
            .peekable();
        if pieces.peek().is_none() {
            continue;
        }
        let p = *places.get(&id).ok_or(Error::Unrepresentable)?;
        let (mut properties, content) = halves(p, w)?;
        let (mut last, mut content) = (p, content.to_owned());
        for piece in pieces {
            let next = *places.get(&piece.id).ok_or(Error::Unrepresentable)?;
            // A declaration on the paragraph would be lost for its runs.
            let declared = next.parent_element().ok_or(Error::Unrepresentable)?;
            if next.namespaces().count() != declared.namespaces().count() {
                return Err(Error::Unrepresentable);
            }
            let (own, more) = halves(next, w)?;
            content.push_str(between(last, next, w)?);
            content.push_str(more);
            if piece.kept == Kept::Nothing {
                properties = own;
            }
            last = next;
        }
        let mut joined = Edits::default();
        joined.set_inner(p, [properties.map_or("", raw), &content].concat())?;
        let range = p.range().start..last.range().end;
        edits.replace(range, joined.apply_node(p)?);
    }
    let text = edits.apply(source)?;
    let mut out = parts.clone();
    out.set(book.main, text)?;
    if !gone.is_empty() {
        let root = doc.root_element();
        comments::Writer::drop_gone(&book, root, before, &mut out)?;
    }
    Ok(Some((out, model.unwrap_or(rest))))
}
