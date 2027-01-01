mod legacy;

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
        visible: model.cell_note_visible(id)?,
    })
}

impl<'a> Plan<'a> {
    fn make(
        before: &'a Model,
        after: &'a Model,
        source: ObjectId,
        table: ObjectId,
    ) -> Result<Self> {
        let mut plan = Self {
            copy: source != table,
            ..Self::default()
        };
        let mut handled = BTreeSet::new();
        for (from, id) in before.cell_comments(source) {
            let previous = item(before, id)?;
            let mut transfer = false;
            let dest = if plan.copy {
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
                    || before.comment_thread(id)? != after.comment_thread(dest)?
                    || previous.visible.is_none() && (plan.copy || old.text != new.text)
                {
                    return Err(Error::Unrepresentable);
                }
                handled.insert(dest);
                if previous.cell == next.cell
                    && previous.visible == next.visible
                    && old.text == new.text
                {
                    continue;
                }
                Some(next)
            } else if previous.visible.is_some() {
                None
            } else {
                return Err(Error::Unrepresentable);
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
                if note.visible.is_none() || plan.added.insert(note.cell, note).is_some() {
                    return Err(Error::Unrepresentable);
                }
            }
        }
        Ok(plan)
    }

    fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.added.is_empty()
    }
}

pub(in crate::sheet) fn write(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    if before.comments().next().is_none() && after.comments().next().is_none() {
        return Ok(());
    }
    let source = out.clone();
    let book = Opc::open(&source)?;
    let (_, paths) = super::super::worksheets(&book)?;
    if paths.len() != after.order().len() {
        return Err(Error::Unrepresentable);
    }
    let index: BTreeMap<_, _> = after.order().iter().copied().zip(&paths).collect();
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
    for (&id, path) in after.order().iter().zip(&paths) {
        let source = if before.sheet(id).is_none() {
            after
                .copy_source(id)
                .filter(|&s| before.sheet(s).is_some())
                .unwrap_or(id)
        } else {
            id
        };
        let plan = Plan::make(before, after, source, id)?;
        if plan.copy && after.cell_comments(id).next().is_none() || !plan.copy && plan.is_empty() {
            continue;
        }
        let from = index.get(&source).ok_or(Error::Unrepresentable)?;
        let frame = Blocks::split(book.xml(from)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        let sheet = root(&doc, book.class.sheet(), "worksheet")?;
        let input = Sources::find(&book, from, sheet)?;
        for target in [&input.comments, &input.shapes, &input.threads]
            .into_iter()
            .flatten()
        {
            if shared.contains(&target.to_ascii_lowercase())
                || plan.copy && book.links.contains_key(target)
            {
                return Err(Error::Unrepresentable);
            }
        }
        write_sheet(&book, out, path, &input, &plan)?;
    }
    Ok(())
}

fn write_sheet(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    input: &Sources,
    plan: &Plan<'_>,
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
    let threaded: BTreeSet<_> = comments.placeholders.values().copied().collect();
    let mut seen = BTreeSet::new();
    if let Some(source) = &input.threads {
        if plan.copy {
            return Err(Error::Unrepresentable);
        }
        let doc = part(book, source, THREADS)?;
        let groups = threads::index(&doc, &comments.placeholders, &mut BTreeSet::new())?;
        let mut edits = Edits::default();
        for (at, entries) in groups {
            seen.insert(at);
            let Some(change) = plan.changes.get(&at) else {
                continue;
            };
            let next = change.next.ok_or(Error::Unrepresentable)?;
            if next.visible.is_some() {
                return Err(Error::Unrepresentable);
            }
            let key = reference(next.cell.0, next.cell.1);
            for entry in entries {
                if entry.node.parent() != Some(doc.root_element()) {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(entry.node, "ref", &key, &mut edits)?;
            }
        }
        if !threaded.is_subset(&seen) {
            return Err(Error::Unrepresentable);
        }
        let changed = edits.apply(doc.input_text())?;
        if changed != doc.input_text() {
            out.set(source, changed)?;
        }
    }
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
    if !plan.added.is_empty() || input.comments.is_some() {
        let changed = legacy::apply(&comments, plan, book.class)?;
        if let Some(source) = &input.comments
            && !plan.copy
        {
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
        if let Some(source) = &input.shapes
            && !plan.copy
        {
            if empty && !book.links.contains_key(source) && vml::empty(&xml::parse(&changed)?) {
                detach(book, out, path, source, VML)?;
                let xml = super::detach_drawing(out.text(path)?.to_owned(), ns)?;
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
    if references.next().is_some() != (ty == VML) || references.next().is_some() {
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

fn link(source: &str, class: Conformance, id: &str) -> Result<String> {
    let doc = xml::parse(source)?;
    let ns = class.sheet();
    let sheet = root(&doc, ns, "worksheet")?;
    if child(sheet, "legacyDrawing")?.is_some() {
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
