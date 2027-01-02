#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    ChangeSet, CommentTarget, HeaderRun, Model, ModelError, NoteParagraph, Object, ObjectId, Page,
    ParagraphProperties, ReferenceKind, RevisionKind, Section, SectionBreak, Snapshot, StyleId,
    TextReference,
};

use super::{PaginationError, PrintOptions, Result, runs::Content};
use crate::{
    Shown, list_labels,
    pages::{Value, value},
};

type Objects = BTreeSet<ObjectId>;

pub(super) fn changed(
    (previous, left): (&Snapshot, &Shown),
    (next, right): (&Snapshot, &Shown),
) -> Result<Objects> {
    if previous.origin() != next.origin() {
        return Err(ModelError::WrongDocument.into());
    }
    let places = [left, right];
    let earlier = (
        super::earlier(&left.snapshot, &left.options)?,
        super::earlier(&right.snapshot, &right.options)?,
    );
    let before = earlier.0.as_ref().unwrap_or(left.snapshot.model());
    let after = earlier.1.as_ref().unwrap_or(right.snapshot.model());
    let combined;
    let changes =
        if previous.version() != next.version() && previous.version() == next.previous_version() {
            next.changes()
        } else {
            combined = ChangeSet::between(before, after);
            &combined
        };
    let mut affected = changes.invalidated.clone();
    affected.extend(&changes.updated);
    affected.extend(&changes.inserted);
    affected.extend(&changes.removed);
    affected.extend(&changes.reordered);
    affected.extend(changes.cells.iter().map(|cell| cell.table));
    // Text that is joined with a changed paragraph changes with it.
    for place in places.iter().flat_map(|shown| shown.joined()) {
        if affected.contains(&place.id) {
            affected.insert(place.shown);
        }
    }
    if left.joined() != right.joined() {
        let all = places.iter().flat_map(|shown| shown.joined());
        affected.extend(all.flat_map(|place| [place.id, place.shown]));
    }
    let left = Story {
        model: before,
        options: &left.options,
    };
    let right = Story {
        model: after,
        options: &right.options,
    };
    if !changes.styles.is_empty() && after.has_word_settings() {
        character_styles(left, right, &changes.styles, &mut affected)?;
    }
    if !changes.styles.is_empty() && earlier.1.is_some() {
        // The style that a paragraph had before its change is not among the ones it uses now.
        for id in after.walk_text() {
            let mut open = after.revisions(id)?.iter();
            if open.any(|r| matches!(r.kind, RevisionKind::Paragraph { .. })) {
                affected.insert(id);
                let mut block = id;
                while let Some(cell) = after.cell_of(block) {
                    block = cell.table;
                    affected.insert(block);
                }
            }
        }
    }
    let mut lists = false;
    let mut links = Links::default();
    let mut anchors = Objects::new();
    for &id in &affected {
        let a = left.inspect(id, &mut anchors)?;
        let b = right.inspect(id, &mut anchors)?;
        if a.is_none() && b.is_none() {
            continue;
        }
        let moved = changes.reordered.contains(&id);
        if !lists {
            let previous = a
                .map(|_| before.resolved_paragraph(id))
                .transpose()?
                .and_then(|(_, f)| f.numbering);
            let current = b
                .map(|_| after.resolved_paragraph(id))
                .transpose()?
                .and_then(|(_, f)| f.numbering);
            lists = previous != current || moved && current.is_some();
        }
        links.inspect(id, a, b, moved);
    }
    if lists {
        let mut labels: BTreeMap<_, _> = list_labels(before)?
            .into_iter()
            .map(|label| (label.paragraph, label))
            .collect();
        for label in list_labels(after)? {
            if labels.remove(&label.paragraph).as_ref() != Some(&label) {
                affected.insert(label.paragraph);
            }
        }
        affected.extend(labels.into_keys());
    }
    links.invalidate(left, right, &mut affected)?;
    for story in [left, right] {
        boxed_neighbours(story.model, &mut affected)?;
    }
    affected.extend(anchors);
    for (story, other) in [(left, right.options), (right, left.options)] {
        story.comments(changes, &mut affected)?;
        for (&id, points) in &story.options.hyphens {
            if other.hyphens.get(&id) != Some(points) {
                affected.insert(id);
            }
        }
    }
    // A block in a cell is laid out with the tables around it.
    let mut owners = Objects::new();
    for model in [before, after] {
        for &id in &affected {
            let mut cell = model.cell_of(id);
            while let Some(outer) = cell {
                owners.insert(outer.table);
                cell = model.cell_of(outer.table);
            }
        }
    }
    affected.extend(owners);
    Ok(affected)
}

/// Paragraphs with borders or shading can share a box with the one before or behind them.
fn boxed_neighbours(model: &Model, affected: &mut Objects) -> Result<()> {
    let mut found = Objects::new();
    let mut before: Option<ObjectId> = None;
    for &id in model.order() {
        // Anchored pictures stand between paragraphs in the order only.
        if model.picture_anchor(id)?.is_some() {
            continue;
        }
        if let Some(before) = before.replace(id) {
            for (changed, near) in [(before, id), (id, before)] {
                if affected.contains(&changed)
                    && !affected.contains(&near)
                    && matches!(model.object(near)?, Object::Paragraph(_))
                {
                    let flow = model.resolved_paragraph(near)?.1;
                    if flow.borders.is_some() || flow.shading.is_some() || flow.frame.is_some() {
                        found.insert(near);
                    }
                }
            }
        }
    }
    affected.append(&mut found);
    Ok(())
}

#[derive(Clone, Copy)]
struct Story<'a> {
    model: &'a Model,
    options: &'a PrintOptions,
}

impl<'a> Story<'a> {
    fn inspect(
        self,
        id: ObjectId,
        anchors: &mut Objects,
    ) -> Result<Option<&'a ParagraphProperties>> {
        match self.model.object(id) {
            Ok(Object::Paragraph(_)) => Ok(Some(self.model.paragraph_properties(id)?)),
            Ok(Object::Drawing(_) | Object::Equation(_)) => {
                if let Some((owner, _)) = self.model.picture_anchor(id)? {
                    anchors.insert(owner);
                }
                Ok(None)
            }
            Ok(_) | Err(ModelError::MissingObject(_)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn project(self, id: ObjectId) -> Result<Content> {
        Content::paragraph(self.model, id, self.options, None, None)
    }

    fn comments(self, changes: &ChangeSet, affected: &mut Objects) -> Result<()> {
        if !self.options.comments {
            return Ok(());
        }
        for &id in &changes.comments {
            let comment = match self.model.comment(id) {
                Ok(comment) => comment,
                Err(ModelError::MissingComment(_)) => continue,
                Err(error) => return Err(error.into()),
            };
            affected.insert(match &comment.target {
                CommentTarget::Text { paragraph, .. } => *paragraph,
                CommentTarget::Cell(address) => address.table,
                CommentTarget::Slide { .. } => return Err(PaginationError::InvalidGeometry),
            });
        }
        Ok(())
    }
}

fn descends(
    model: &Model,
    mut style: Option<StyleId>,
    changes: &BTreeSet<StyleId>,
    touched: &mut BTreeMap<StyleId, bool>,
) -> Result<bool> {
    let mut path = Vec::new();
    let mut changed = false;
    while let Some(key) = style {
        if let Some(&known) = touched.get(&key) {
            changed = known;
            break;
        }
        path.push(key);
        if changes.contains(&key) {
            changed = true;
            break;
        }
        style = model.style(key)?.parent;
    }
    touched.extend(path.into_iter().map(|s| (s, changed)));
    Ok(changed)
}

// A character declaration equal to the document default can still override a paragraph style.
fn character_styles(
    left: Story<'_>,
    right: Story<'_>,
    changes: &BTreeSet<StyleId>,
    affected: &mut Objects,
) -> Result<()> {
    let mut touched = BTreeMap::new();
    for id in right.model.walk_text() {
        if affected.contains(&id) {
            continue;
        }
        match right.model.object(id)? {
            Object::Paragraph(_) => {}
            Object::Table(_) => {
                // Cells without a style of their own follow the normal style.
                let normal = right.model.normal_style();
                if descends(right.model, normal, changes, &mut touched)? {
                    affected.insert(id);
                }
                continue;
            }
            _ => continue,
        }
        let props = right.model.paragraph_properties(id)?;
        for reference in &props.references {
            let (ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note)) = &reference.kind
            else {
                continue;
            };
            let normal = note
                .format
                .paragraphs
                .is_empty()
                .then(NoteParagraph::default);
            for paragraph in note.format.paragraphs.iter().chain(&normal) {
                let before = left.model.note_style(paragraph);
                let after = right.model.note_style(paragraph);
                if before != after || descends(right.model, after, changes, &mut touched)? {
                    affected.insert(id);
                }
            }
        }
        for span in &props.characters {
            if descends(right.model, Some(span.style), changes, &mut touched)? {
                let a = left.project(id)?;
                let b = right.project(id)?;
                if a.text != b.text || a.formats != b.formats {
                    affected.insert(id);
                }
                break;
            }
        }
    }
    Ok(())
}

/// How the section after each one begins, which decides whether its columns end level.
fn followers(model: &Model) -> Result<BTreeMap<ObjectId, Option<(SectionBreak, Page)>>> {
    let mut found = BTreeMap::new();
    let mut open = None;
    for &id in model.order() {
        let section = match model.object(id)? {
            Object::Paragraph(_) => model.paragraph_properties(id)?.section.as_deref(),
            _ => None,
        };
        if open.is_some() && section.is_none() {
            continue;
        }
        if let (Some(before), Some(section)) = (open, section) {
            found.insert(before, Some((section.start, section.page)));
        }
        open = Some(id);
        found.insert(id, None);
    }
    Ok(found)
}

fn slots(section: &Section) -> [Option<&[HeaderRun]>; 6] {
    [
        section.header.odd.as_deref(),
        section.header.even.as_deref(),
        section.header.first.as_deref(),
        section.footer.odd.as_deref(),
        section.footer.even.as_deref(),
        section.footer.first.as_deref(),
    ]
}

#[derive(Default, PartialEq, Eq)]
struct Sources {
    runs: [Option<ObjectId>; 6],
    restart: Option<(ObjectId, u32)>,
}

#[derive(Default)]
struct Links<'a> {
    sections: bool,
    edited: BTreeSet<(ObjectId, usize)>,
    targets: BTreeMap<ObjectId, (&'a [TextReference], &'a [TextReference])>,
}

impl<'a> Links<'a> {
    fn inspect(
        &mut self,
        id: ObjectId,
        before: Option<&'a ParagraphProperties>,
        after: Option<&'a ParagraphProperties>,
        moved: bool,
    ) {
        let old = before.map_or(&[][..], |p| p.references.as_slice());
        let new = after.map_or(&[][..], |p| p.references.as_slice());
        if old
            .iter()
            .chain(new)
            .any(|r| matches!(r.kind, ReferenceKind::Bookmark(_)))
        {
            self.targets.insert(id, (old, new));
        }
        let old = before.and_then(|p| p.section.as_deref());
        let new = after.and_then(|p| p.section.as_deref());
        if old != new || moved && new.is_some() {
            self.sections = true;
            let old = old.map(slots).unwrap_or_default();
            let new = new.map(slots).unwrap_or_default();
            for (index, (a, b)) in old.into_iter().zip(new).enumerate() {
                if a != b {
                    self.edited.insert((id, index));
                }
            }
        }
    }

    fn invalidate(self, before: Story<'_>, after: Story<'_>, affected: &mut Objects) -> Result<()> {
        if !self.sections && self.targets.is_empty() {
            return Ok(());
        }
        let mut old = BTreeMap::new();
        if self.sections {
            let earlier = followers(before.model)?;
            let now = followers(after.model)?;
            let changed = now
                .iter()
                .filter(|(id, next)| earlier.get(id) != Some(next));
            affected.extend(changed.map(|(&id, _)| id));
            scan(
                before.model,
                |id, state, _| {
                    old.insert(id, state);
                },
                &BTreeSet::new(),
            )?;
        }
        let mut names = BTreeSet::new();
        let mut references = BTreeMap::<&str, Vec<(ObjectId, usize)>>::new();
        if !self.targets.is_empty() {
            for &id in after.model.order() {
                if !matches!(after.model.object(id)?, Object::Paragraph(_)) {
                    continue;
                }
                let Some(section) = after.model.paragraph_properties(id)?.section.as_deref() else {
                    continue;
                };
                for (index, part) in slots(section).into_iter().enumerate() {
                    for run in part.into_iter().flatten() {
                        if let Value::Reference(name) = value(run)? {
                            references.entry(name).or_default().push((id, index));
                        }
                    }
                }
            }
        }
        let mut edited = self.edited;
        if !references.is_empty() {
            for (id, (a, b)) in self.targets {
                let select = |r: &'a TextReference| match &r.kind {
                    ReferenceKind::Bookmark(name) if references.contains_key(name.as_str()) => {
                        Some((name.as_str(), &r.bytes))
                    }
                    _ => None,
                };
                let mut previous: BTreeMap<_, _> = a.iter().filter_map(select).collect();
                let mut projected = None;
                for (name, bytes) in b.iter().filter_map(select) {
                    if let Some(old) = previous.remove(name) {
                        if projected.is_none() {
                            projected = Some((before.project(id)?, after.project(id)?));
                        }
                        let (left, right) =
                            projected.as_ref().ok_or(PaginationError::InvalidGeometry)?;
                        if left.bookmark(old) == right.bookmark(bytes) {
                            continue;
                        }
                    }
                    names.insert(name);
                }
                names.extend(previous.into_keys());
            }
            for name in names {
                edited.extend(&references[name]);
            }
        }
        if !self.sections && edited.is_empty() {
            return Ok(());
        }
        scan(
            after.model,
            |id, state, dirty| {
                if dirty || self.sections && old.get(&id) != Some(&state) {
                    affected.insert(id);
                }
            },
            &edited,
        )
    }
}

// An absent slot inherits its last definition, even through sections not showing that variant.
fn scan(
    model: &Model,
    mut visit: impl FnMut(ObjectId, Sources, bool),
    edited: &BTreeSet<(ObjectId, usize)>,
) -> Result<()> {
    let mut owners = [None; 6];
    let mut restart = None;
    for &id in model.order() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let Some(section) = model.paragraph_properties(id)?.section.as_deref() else {
            continue;
        };
        if let Some(n) = section.number_start {
            restart = Some((id, n));
        }
        let mut state = Sources {
            restart,
            ..Sources::default()
        };
        let mut dirty = false;
        for (index, runs) in slots(section).into_iter().enumerate() {
            if runs.is_some() {
                owners[index] = Some(id);
            }
            if index % 3 == 1 && !section.different_even
                || index % 3 == 2 && !section.different_first
            {
                continue;
            }
            state.runs[index] = owners[index];
            dirty |= owners[index].is_some_and(|owner| edited.contains(&(owner, index)));
        }
        visit(id, state, dirty);
    }
    Ok(())
}
