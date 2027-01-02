mod boxes;
mod legacy;
pub(super) mod messages;

use eoc_model::{CommentId, ModelError};

use super::*;
use crate::opc::picture::set_attribute;
use crate::xml::blocks::{Blocks, List};

fn item(model: &Model, id: CommentId) -> Result<Item<'_>> {
    let data = model.comment(id)?;
    let CommentTarget::Cell(cell) = data.target else {
        return Err(Error::Unrepresentable);
    };
    Ok(Item {
        cell: (cell.row, cell.column),
        data,
        thread: model.comment_thread(id)?,
        visible: model.cell_note_visible(id)?,
        place: model.cell_note_box(id)?,
        ids: [id, model.comment_source(id)?.unwrap_or(id)],
    })
}

impl<'a> Plan<'a> {
    fn make(
        before: &'a Model,
        after: &'a Model,
        source: ObjectId,
        table: ObjectId,
    ) -> Result<Self> {
        // A copied sheet already has the notes of its source in parts of its own.
        let copy = source != table;
        let mut plan = Self::default();
        let mut handled = BTreeSet::new();
        for (from, id) in before.cell_comments(source) {
            let previous = item(before, id)?;
            let mut transfer = false;
            let dest = if copy {
                after.cell_comment(CellAddress { table, ..from })
            } else {
                match after.comment(id) {
                    Ok(comment) => match comment.target {
                        CommentTarget::Cell(at) if at.table == table => Some(id),
                        CommentTarget::Cell(_) => {
                            transfer = true;
                            None
                        }
                        _ => return Err(Error::Unrepresentable),
                    },
                    Err(ModelError::MissingComment(_)) => None,
                    Err(err) => return Err(err.into()),
                }
            };
            let next = if let Some(dest) = dest {
                let next = item(after, dest)?;
                let old = previous.data;
                let new = next.data;
                if old.author != new.author
                    || old.created_unix_ms != new.created_unix_ms
                    || previous.visible.is_some() != next.visible.is_some()
                    || !next.thread.replies.starts_with(&previous.thread.replies)
                {
                    return Err(Error::Unrepresentable);
                }
                handled.insert(dest);
                if previous.cell == next.cell
                    && previous.visible == next.visible
                    && old.text == new.text
                    && previous.thread == next.thread
                {
                    continue;
                }
                Some(next)
            } else {
                None
            };
            plan.changes.insert(
                previous.cell,
                Change {
                    previous,
                    next,
                    transfer,
                },
            );
        }
        for (_, id) in after.cell_comments(table) {
            if !handled.contains(&id) {
                let note = item(after, id)?;
                if plan.added.insert(note.cell, note).is_some() {
                    return Err(Error::Unrepresentable);
                }
            }
        }
        Ok(plan)
    }

    /// Finds the added notes that the source file already has somewhere.
    fn carry(&mut self, origin: Option<&Opc<'_>>, before: &'a Model) -> Result<()> {
        let Some(origin) = origin else {
            return Ok(());
        };
        let mut wanted: BTreeMap<ObjectId, Vec<(Cell, Item<'a>)>> = BTreeMap::new();
        for (&at, note) in &self.added {
            let known = |id: &CommentId| before.comment(*id).is_ok();
            let Some(id) = note.ids.into_iter().find(known) else {
                continue;
            };
            let CommentTarget::Cell(cell) = before.comment(id)?.target else {
                return Err(Error::Unrepresentable);
            };
            let previous = item(before, id)?;
            if note.visible.is_some() && previous.visible.is_some() {
                wanted.entry(cell.table).or_default().push((at, previous));
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let (_, paths) = super::super::worksheets(origin)?;
        for (table, notes) in wanted {
            let index = before.order().iter().position(|&id| id == table);
            let path = index
                .and_then(|index| paths.get(index))
                .ok_or(Error::Unrepresentable)?;
            let frame = Blocks::split(origin.xml(path)?, List::Rows)?.frame();
            let doc = xml::parse(&frame)?;
            let ns = origin.class.sheet();
            let input = Sources::find(origin, path, root(&doc, ns, "worksheet")?)?;
            let source = input.comments.as_deref().ok_or(Error::InvalidPackage)?;
            let comments = part(origin, source, COMMENTS)?;
            let comments = Legacy::parse(&comments, ns)?;
            let shapes = input
                .shapes
                .as_deref()
                .map(|path| part(origin, path, VML))
                .transpose()?;
            let shapes = shapes.as_ref().map(vml::shapes).transpose()?;
            for (at, previous) in notes {
                let node = comments
                    .entries
                    .get(&previous.cell)
                    .ok_or(Error::Unrepresentable)?;
                let shape = shapes
                    .as_ref()
                    .and_then(|shapes| shapes.get(&previous.cell))
                    .cloned();
                let carried = Carried {
                    previous,
                    comment: standalone(*node)?,
                    shape: shape.transpose()?,
                };
                self.carried.insert(at, carried);
            }
        }
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.added.is_empty()
    }
}

pub(in crate::sheet) fn write(
    origin: Option<&Opc<'_>>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    if before.comments().next().is_none() && after.comments().next().is_none() {
        return Ok(());
    }
    let source = out.clone();
    let book = Opc::open(&source)?;
    let (_, paths) = super::super::worksheets(&book)?;
    if paths.len() != after.order().len() {
        return Err(Error::Unrepresentable);
    }
    let mut shared = BTreeSet::new();
    let mut used = BTreeSet::new();
    for (from, links) in &book.links {
        for rel in links.values().filter(|rel| !rel.external) {
            if let Ok(mut path) =
                relationship::resolve(from, rel.target.split('#').next().unwrap_or_default())
            {
                path.make_ascii_lowercase();
                if !used.insert(path.clone()) {
                    shared.insert(path);
                }
            }
        }
    }
    let threads = [before, after].into_iter().any(|model| {
        model
            .comments()
            .any(|(id, _)| matches!(model.cell_note_visible(id), Ok(None)))
    });
    let mut ids = threads.then(|| messages::Ids::read(&book)).transpose()?;
    for (&id, path) in after.order().iter().zip(&paths) {
        let source = if before.sheet(id).is_none() {
            after
                .copy_source(id)
                .filter(|&s| before.sheet(s).is_some())
                .unwrap_or(id)
        } else {
            id
        };
        let mut plan = Plan::make(before, after, source, id)?;
        if plan.is_empty() {
            continue;
        }
        plan.carry(origin, before)?;
        let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        let sheet = root(&doc, book.class.sheet(), "worksheet")?;
        let input = Sources::find(&book, path, sheet)?;
        // A new drawing would bring back notes that are not shown, and nobody asked for them.
        let hidden = |comments: &String| !book.parts.absent(comments);
        if input.shapeless(&book) && input.comments.as_ref().is_some_and(hidden) {
            return Err(Error::Unrepresentable);
        }
        for target in [&input.comments, &input.shapes, &input.threads]
            .into_iter()
            .flatten()
        {
            if shared.contains(&target.to_ascii_lowercase()) {
                return Err(Error::Unrepresentable);
            }
        }
        write_sheet(&book, out, path, &input, &plan, ids.as_mut())?;
    }
    if let Some(ids) = ids {
        ids.write(&book, out)?;
    }
    Ok(())
}

fn write_sheet(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    input: &Sources,
    plan: &Plan<'_>,
    ids: Option<&mut messages::Ids>,
) -> Result<()> {
    let ns = book.class.sheet();
    let blank;
    let doc = if let Some(source) = &input.comments {
        part(book, source, COMMENTS)?
    } else {
        blank = format!(r#"<comments xmlns="{ns}"><authors/><commentList/></comments>"#);
        xml::parse(&blank)?
    };
    let comments = Legacy::parse(&doc, ns)?;
    let (seen, roots) = match ids {
        Some(ids) => messages::write(book, out, path, input, &comments, plan, ids)?,
        None => Default::default(),
    };
    for (&at, change) in &plan.changes {
        if change.previous.visible.is_none() != seen.contains(&at)
            || change.previous.visible.is_some() && !comments.entries.contains_key(&at)
        {
            return Err(Error::Unrepresentable);
        }
    }
    let empty = !comments.entries.is_empty()
        && plan.added.is_empty()
        && comments.entries.keys().all(|at| {
            plan.changes
                .get(at)
                .is_some_and(|change| change.next.is_none())
        });
    let numbers = if book.class == Conformance::Strict {
        boxes::write(book, out, path, &comments, plan)?
    } else {
        BTreeMap::new()
    };
    if !plan.added.is_empty() || input.comments.is_some() {
        let changed = legacy::apply(&comments, plan, book.class, &roots, &numbers)?;
        if let Some(source) = &input.comments {
            if empty {
                if book.links.contains_key(source) || !legacy::sole_content(&comments) {
                    return Err(Error::Unrepresentable);
                }
                detach(book, out, path, source, COMMENTS)?;
            } else if changed != doc.input_text() {
                out.set(source, changed)?;
            }
        } else {
            opc::attach_part(
                book,
                out,
                path,
                "comments",
                "xml",
                COMMENTS,
                changed.into_bytes(),
            )?;
        }
    }
    let existing = input
        .shapes
        .as_ref()
        .map(|s| part(book, s, VML))
        .transpose()?;
    if let Some(changed) = vml::apply(existing.as_ref(), plan, book.class)? {
        if let Some(source) = &input.shapes {
            if empty && !book.links.contains_key(source) && vml::empty(&xml::parse(&changed)?) {
                detach(book, out, path, source, VML)?;
                let xml = super::detach_drawing(out.text(path)?.to_owned(), ns, "legacyDrawing")?;
                out.set(path, xml)?;
            } else {
                out.set(source, changed)?;
            }
        } else {
            let id = opc::attach_part(
                book,
                out,
                path,
                "vmlDrawing",
                "vml",
                VML,
                changed.into_bytes(),
            )?;
            let xml = crate::xml::blocks::in_frame(out.text(path)?.to_owned(), |xml| {
                link(&xml, book.class, &id)
            })?;
            out.set(path, xml)?;
        }
    }
    Ok(())
}

fn detach(book: &Opc<'_>, out: &mut Parts, path: &str, target: &str, ty: &str) -> Result<()> {
    let (id, _) = book
        .links
        .get(path)
        .ok_or(Error::InvalidPackage)?
        .iter()
        .find(|(_, link)| {
            !link.external && relationship::resolve(path, &link.target).is_ok_and(|s| s == target)
        })
        .ok_or(Error::InvalidPackage)?;
    let frame = Blocks::split(out.text(path)?, List::Rows)?.frame();
    let doc = xml::parse(&frame)?;
    let mut references = doc
        .descendants()
        .flat_map(|n| n.attributes())
        .filter(|a| a.namespace() == Some(book.class.rel()) && a.value() == id);
    let linked = ty == VML || ty == boxes::DRAWING;
    if references.next().is_some() != linked || references.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let rels = xml::parse(out.text(&relationship::path(path))?)?;
    let relation = rels
        .root_element()
        .children()
        .find(|n| n.attribute("Id") == Some(id.as_str()))
        .ok_or(Error::InvalidPackage)?;
    if relation.has_children()
        || relation.attributes().any(|a| {
            a.namespace().is_some() || !matches!(a.name(), "Type" | "Id" | "Target" | "TargetMode")
        })
    {
        return Err(Error::Unrepresentable);
    }
    discard(out, path, id, target, ty)
}

/// Removes a part, its relationship and its content type. Nothing else may refer to it.
pub(in crate::sheet) fn discard(
    out: &mut Parts,
    path: &str,
    id: &str,
    target: &str,
    ty: &str,
) -> Result<()> {
    opc::unlink_part(out, path, id)?;
    let types = xml::parse(out.text(opc::TYPES)?)?;
    let node = opc::declaration(types.root_element(), target)?;
    if node.attribute("ContentType") != Some(ty) {
        return Err(Error::InvalidPackage);
    }
    if node.has_tag_name((opc::NS, "Override")) {
        if node.attributes().len() != 2 || node.has_children() {
            return Err(Error::Unrepresentable);
        }
        let mut edits = Edits::default();
        edits.replace(node.range(), String::new());
        out.set(opc::TYPES, edits.apply(types.input_text())?)?;
    }
    out.remove(target)
}

pub(in crate::sheet) fn link(source: &str, class: Conformance, id: &str) -> Result<String> {
    let doc = xml::parse(source)?;
    let ns = class.sheet();
    let sheet = root(&doc, ns, "worksheet")?;
    if legacy_drawing(sheet)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    let rel = class.rel();
    let tag = format!(r#"<legacyDrawing xmlns="{ns}" xmlns:r="{rel}" r:id="{id}"/>"#);
    let next = xml::children(sheet).find(|n| {
        n.tag_name().namespace() == Some(ns)
            && matches!(
                n.tag_name().name(),
                "legacyDrawingHF"
                    | "drawingHF"
                    | "picture"
                    | "oleObjects"
                    | "controls"
                    | "webPublishItems"
                    | "tableParts"
                    | "extLst"
            )
    });
    if let Some(node) = next {
        if node.parent() != Some(sheet) {
            return Err(Error::Unrepresentable);
        }
        let at = node.range().start;
        edits.replace(at..at, tag);
    } else {
        edits.append(sheet, tag)?;
    }
    edits.apply(source)
}
