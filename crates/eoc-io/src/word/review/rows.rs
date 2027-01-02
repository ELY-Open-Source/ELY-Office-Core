//! Rows of the source that decisions took away, and the marks of those that stayed.

use super::*;

/// The row around a paragraph that stands directly in one of its cells.
fn row_of<'a, 'i>(p: Option<Node<'a, 'i>>, w: &str) -> Result<Node<'a, 'i>> {
    let row = p.and_then(|p| p.ancestors().find(|n| n.has_tag_name((w, "tr"))));
    row.ok_or(Error::Unrepresentable)
}

fn mark<'a, 'i>(pr: Option<Node<'a, 'i>>, w: &str, tag: &str) -> Option<Node<'a, 'i>> {
    pr.and_then(|pr| pr.children().find(|n| n.has_tag_name((w, tag))))
}

/// Whether every cell of a changed row holds only text and ends with a paragraph end that were changed
/// in the same way.
pub(in crate::word) fn ends_marked(change: Node<'_, '_>, w: &str) -> bool {
    let Some(row) = change.ancestors().find(|n| n.has_tag_name((w, "tr"))) else {
        return false;
    };
    let mut cells = row
        .children()
        .filter(|n| n.has_tag_name((w, "tc")))
        .peekable();
    let tag = change.tag_name().name();
    let plain = |run: Node<'_, '_>| {
        let content = |n: Node<'_, '_>| {
            n.is_element()
                && !n.has_tag_name((w, "rPr"))
                && !n.has_tag_name((w, "commentReference"))
        };
        run.has_tag_name((w, "r"))
            && run.children().any(content)
            && !run
                .ancestors()
                .take_while(|n| *n != row)
                .any(|n| n.has_tag_name((w, tag)))
    };
    let marked = |cell: Node<'_, '_>| {
        if cell.descendants().any(plain) {
            return false;
        }
        let last = cell.last_element_child();
        let pr = mark(last.filter(|p| p.has_tag_name((w, "p"))), w, "pPr");
        mark(mark(pr, w, "rPr"), w, tag).is_some()
    };
    cells.peek().is_some() && cells.all(marked)
}

/// Whether this paragraph ends a cell of a changed row whose cells do not all have that change. In
/// Word the mark of the row decides alone.
pub(super) fn half_marked(p: Node<'_, '_>, w: &str) -> bool {
    let Ok(cell) = around(p, w, "tc") else {
        return false;
    };
    let pr = cell
        .parent_element()
        .and_then(|row| mark(Some(row), w, "trPr"));
    let mut changes = ["ins", "del"]
        .into_iter()
        .filter_map(|tag| mark(pr, w, tag));
    cell.last_element_child() == Some(p) && changes.any(|change| !ends_marked(change, w))
}

/// Whether nothing outside of these nodes depends on what is in them.
pub(in crate::word) fn closed(nodes: &[Node<'_, '_>], w: &str) -> bool {
    let mut open = BTreeSet::new();
    let mut fields = 0usize;
    for node in nodes.iter().flat_map(Node::descendants) {
        if node.tag_name().namespace() != Some(w) {
            continue;
        }
        let name = node.tag_name().name();
        let key = |kind| (kind, node.attribute((w, "id")).unwrap_or_default());
        let whole = match (name.strip_suffix("Start"), name.strip_suffix("End")) {
            (Some(kind), _) => open.insert(key(kind)),
            (_, Some(kind)) => open.remove(&key(kind)),
            _ if name == "fldChar" => match node.attribute((w, "fldCharType")) {
                Some("begin") => {
                    fields += 1;
                    true
                }
                Some("end") => {
                    let inside = fields > 0;
                    fields = fields.saturating_sub(1);
                    inside
                }
                _ => fields > 0,
            },
            _ => true,
        };
        if !whole {
            return false;
        }
    }
    open.is_empty() && fields == 0
}

/// Takes rows out of a table of the source. Returns whether that is possible here.
pub(super) fn take_out(
    before: &Model,
    table: ObjectId,
    rows: &[u32],
    (places, w): (&BTreeMap<ObjectId, Node<'_, '_>>, &str),
    edits: &mut Edits,
) -> bool {
    let Ok(Object::Table(grid)) = before.object(table) else {
        return false;
    };
    let find = |&row: &u32| {
        let mut stories = grid.stories().filter(|((at, _), _)| *at == row);
        let first = stories.next().and_then(|(_, story)| story.first());
        let node = row_of(first.and_then(|id| places.get(id)).copied(), w).ok()?;
        around(node, w, "tbl").is_ok().then_some(node)
    };
    let gone = (table, rows.to_vec());
    let Some(nodes) = rows.iter().map(find).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let Some(node) = nodes.first().and_then(Node::parent_element) else {
        return false;
    };
    if !closed(&nodes, w) || before.without_rows(&[gone]).is_err() {
        return false;
    }
    if nodes.len() == grid.rows() as usize {
        let plain = around(node, w, "body").is_ok() || around(node, w, "tc").is_ok();
        if plain {
            edits.replace(node.range(), String::new());
        }
        return plain;
    }
    // Word counts the places of the cells in the table style again.
    let places = node.children().filter(|row| !nodes.contains(row));
    let places = places.flat_map(|row| {
        let cells = row.children().filter(|n| n.has_tag_name((w, "tc")));
        let owners = std::iter::once((row, "trPr")).chain(cells.map(|cell| (cell, "tcPr")));
        owners.filter_map(|(owner, pr)| mark(mark(Some(owner), w, pr), w, "cnfStyle"))
    });
    for range in nodes
        .iter()
        .chain(&places.collect::<Vec<_>>())
        .map(Node::range)
    {
        edits.replace(range, String::new());
    }
    true
}

/// Last paragraphs of cells that are still there, but whose end is not changed any more.
pub(super) fn settled(before: &Model, after: &Model) -> Result<Vec<ObjectId>> {
    let mut found = Vec::new();
    for id in before.walk_text() {
        if before.cell_of(id).is_none() {
            continue;
        }
        let old = review_end(before.revisions(id)?);
        if old != ReviewEnd::default()
            && after.object(id).is_ok()
            && review_end(after.revisions(id)?) != old
        {
            found.push(id);
        }
    }
    Ok(found)
}

/// Takes the marks off the rows of these paragraphs, because they say what was decided already.
pub(super) fn settle(
    ids: Vec<ObjectId>,
    (places, w): (&BTreeMap<ObjectId, Node<'_, '_>>, &str),
    edits: &mut Edits,
) -> Result<()> {
    let mut done = BTreeSet::new();
    for id in ids {
        let row = row_of(places.get(&id).copied(), w)?;
        if !done.insert(row.range().start) {
            continue;
        }
        let pr = mark(Some(row), w, "trPr");
        for change in ["ins", "del"]
            .into_iter()
            .filter_map(|tag| mark(pr, w, tag))
        {
            edits.replace(change.range(), String::new());
        }
    }
    Ok(())
}

/// The source and its model with the blocks of each cell that went in front of what follows it.
pub(super) fn without_cells(
    parts: &Parts,
    before: &Model,
    after: &Model,
) -> Result<Option<(Parts, Model)>> {
    let mut result: Option<(Parts, Model)> = None;
    for (last, next) in before.cells_left_in(after)? {
        let (parts, before) = match &result {
            Some((parts, before)) => (parts, before),
            None => (parts, before),
        };
        let cell = before.cell_of(last).ok_or(Error::Unrepresentable)?;
        let model = before.without_cell_of(last)?;
        let book = Opc::open(parts)?;
        let source = parts.text(book.main)?;
        let doc = xml::parse(source)?;
        let body = crate::word::body(doc.root_element(), book.class)?;
        let places = crate::word::paragraph_places(body, book.class, before)?;
        let place = |id| {
            let found = places.iter().find(|(_, other)| *other == id);
            found.map(|(p, _)| *p).ok_or(Error::Unrepresentable)
        };
        let mut edits = Edits::default();
        let table = match model.object(cell.table) {
            Ok(Object::Table(table)) => Some(table),
            _ => None,
        };
        leave(
            place(last)?,
            place(next)?,
            table,
            book.class.word(),
            &mut edits,
        )?;
        let text = edits.apply(source)?;
        let mut out = parts.clone();
        out.set(book.main, text)?;
        result = Some((out, model));
    }
    Ok(result)
}

/// The element directly around a node, if it has this name.
fn around<'a, 'i>(node: Node<'a, 'i>, w: &str, tag: &str) -> Result<Node<'a, 'i>> {
    let parent = node.parent_element();
    let parent = parent.filter(|n| n.has_tag_name((w, tag)));
    parent.ok_or(Error::Unrepresentable)
}

/// Moves the content of a cell in front of a paragraph and takes the cell out of the table, which
/// has this grid then.
fn leave(
    last: Node<'_, '_>,
    next: Node<'_, '_>,
    table: Option<&eoc_model::Table>,
    w: &'static str,
    edits: &mut Edits,
) -> Result<()> {
    let holder = |node: Node<'_, '_>, tag: &str| node.has_tag_name((w, tag));
    // Only plain tables without controls around their parts.
    let cell = around(last, w, "tc")?;
    let row = around(cell, w, "tr")?;
    let node = around(row, w, "tbl")?;
    let source = last.document().input_text();
    let content = cell.children().filter(|n| !holder(*n, "tcPr"));
    let content: String = content.map(|n| &source[n.range()]).collect();
    let at = next.range().start;
    edits.replace(at..at, content);
    let others =
        |parent: Node<'_, '_>, tag: &str| parent.children().filter(|n| holder(*n, tag)).count();
    if others(row, "tc") > 1 {
        edits.replace(cell.range(), String::new());
        let table = table.ok_or(Error::Unrepresentable)?;
        return crate::word::table::regrid(node, table, cell, w, edits);
    }
    let gone = if others(node, "tr") > 1 { row } else { node };
    edits.replace(gone.range(), String::new());
    Ok(())
}

/// Moves that were decided since then.
pub(super) fn settled_moves(before: &Model, after: &Model) -> Result<BTreeSet<RevisionId>> {
    let moves = |model: &Model| -> Result<BTreeSet<RevisionId>> {
        let mut ids = BTreeSet::new();
        for id in model.walk_text() {
            let moved = |r: &&Revision| ReviewMark::of(r).moved;
            ids.extend(model.revisions(id)?.iter().filter(moved).map(|r| r.id));
        }
        Ok(ids)
    };
    let old = moves(before)?;
    if old.is_empty() {
        return Ok(old);
    }
    let new = moves(after)?;
    Ok(old.difference(&new).copied().collect())
}

/// The source without the marks around the text of these moves. They can stand between paragraphs.
pub(super) fn without_marks(
    book: &Opc<'_>,
    source: &str,
    moves: &BTreeSet<RevisionId>,
) -> Result<String> {
    if moves.is_empty() {
        return Ok(source.to_owned());
    }
    let w = book.class.word();
    let doc = xml::parse(source)?;
    let mut edits = Edits::default();
    let mut open = BTreeSet::new();
    for node in doc.root_element().descendants() {
        let tag = node.tag_name().name();
        let Some((side, end)) = tag
            .split_once("Range")
            .filter(|_| changes::tracked(node, w))
        else {
            continue;
        };
        let key = (side, number(node, w).ok());
        let gone = match node.attribute((w, "name")) {
            Some(name) if end == "Start" => {
                let gone = moves.contains(&book.move_revision(name)?);
                if gone {
                    open.insert(key);
                }
                gone
            }
            _ => end == "End" && open.remove(&key),
        };
        if gone {
            edits.replace(node.range(), String::new());
        }
    }
    edits.apply(source)
}
