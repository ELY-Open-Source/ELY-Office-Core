use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use perennial::{OrdMap, Vector, ordmap::DiffItem};
use unicode_segmentation::UnicodeSegmentation;

use super::{Snapshot, Transaction};
use crate::{CellAddress, Model, ModelError, Object, ObjectId, Shape, diagnostics, text_change};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum EditTarget {
    Object(ObjectId),
    Cell(CellAddress),
}

impl EditTarget {
    pub fn object(self) -> ObjectId {
        match self {
            Self::Object(id) => id,
            Self::Cell(cell) => cell.table,
        }
    }

    pub fn check(self, model: &Model) -> Result<(), ModelError> {
        let object = model.object(self.object())?;
        if let Self::Cell(cell) = self
            && !matches!(object, Object::Table(t) if t.is_anchor(cell.row,cell.column))
        {
            return Err(ModelError::InvalidCell(cell));
        }
        Ok(())
    }

    pub fn text(self, model: &Model) -> Result<&str, ModelError> {
        let object = model.object(self.object())?;
        match self {
            Self::Object(_) => diagnostics::text(object).ok_or(ModelError::InvalidLocation),
            Self::Cell(cell) => match object {
                // A cell with blocks has no text of its own, so a caller must name the paragraph.
                Object::Table(t)
                    if t.is_anchor(cell.row, cell.column)
                        && t.story(cell.row, cell.column).is_empty() =>
                {
                    Ok(t.cell(cell.row, cell.column)
                        .map_or("", |c| c.text.as_str()))
                }
                _ => Err(ModelError::InvalidCell(cell)),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Before,
    After,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Splice {
    start: usize,
    removed: usize,
    inserted: usize,
}

impl Splice {
    fn transform(&self, byte: usize, affinity: Affinity, reverse: bool) -> usize {
        let (old, new) = if reverse {
            (self.inserted, self.removed)
        } else {
            (self.removed, self.inserted)
        };
        if byte < self.start || (byte == self.start && old != 0) {
            byte
        } else if byte > self.start + old || (old != 0 && byte == self.start + old) {
            byte - old + new
        } else {
            self.start + if affinity == Affinity::After { new } else { 0 }
        }
    }
}

type Path = Vector<Arc<[Splice]>>;
pub(super) type Paths = OrdMap<EditTarget, Path>;
pub(super) type Edits = BTreeMap<EditTarget, Vec<Splice>>;

#[derive(Clone)]
pub struct TextAnchor {
    document: super::DocumentId,
    target: EditTarget,
    path: Path,
    byte: usize,
    affinity: Affinity,
}

impl TextAnchor {
    pub fn target(&self) -> EditTarget {
        self.target
    }

    pub fn affinity(&self) -> Affinity {
        self.affinity
    }
}

/// The characters of a text as its reader counts them, with the place of each.
pub fn clusters(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.grapheme_indices(true)
}

pub(crate) fn boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.grapheme_indices(true)
        .map(|(i, _)| i)
        .chain([text.len()])
}

impl Snapshot {
    pub fn anchor_utf8(
        &self,
        target: EditTarget,
        byte: usize,
        affinity: Affinity,
    ) -> Result<TextAnchor, ModelError> {
        let value = target.text(self.model())?;
        if !boundaries(value).any(|i| i == byte) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(TextAnchor {
            document: self.version.document,
            target,
            path: self.content.paths.get(&target).cloned().unwrap_or_default(),
            byte,
            affinity,
        })
    }

    pub fn resolve_utf8(&self, anchor: &TextAnchor) -> Result<usize, ModelError> {
        if anchor.document != self.version.document {
            return Err(ModelError::WrongDocument);
        }
        let value = anchor.target.text(self.model())?;
        let old = &anchor.path;
        let next = self.content.paths.get(&anchor.target);
        let mut common = 0;
        let mut byte = anchor.byte;
        if let Some(path) = next {
            let mut end = path.len().min(old.len());
            while common < end {
                let mid = common + (end - common) / 2;
                if Arc::ptr_eq(&old[mid], &path[mid]) {
                    common = mid + 1;
                } else {
                    end = mid;
                }
            }
        }
        for i in (common..old.len()).rev() {
            for edit in old[i].iter().rev() {
                byte = edit.transform(byte, anchor.affinity, true);
            }
        }
        if let Some(path) = next {
            for i in common..path.len() {
                for edit in path[i].iter() {
                    byte = edit.transform(byte, anchor.affinity, false);
                }
            }
        }
        if byte > value.len() {
            return Err(ModelError::InvalidLocation);
        }
        let mut before = 0;
        for i in boundaries(value) {
            if i >= byte {
                return Ok(if i == byte || anchor.affinity == Affinity::After {
                    i
                } else {
                    before
                });
            }
            before = i;
        }
        Err(ModelError::InvalidLocation)
    }
}

pub(super) fn paths(base: &Snapshot, model: &Model, edits: Edits) -> Paths {
    let mut result = base.content.paths.clone();
    for (target, group) in edits {
        if !group.is_empty()
            && (target.text(base.model()) != target.text(model)
                || base.model().text_edits(target.object()) != model.text_edits(target.object())
                || base.model().text_formats(target.object())
                    != model.text_formats(target.object()))
        {
            result.entry(target).or_default().push_back(group.into());
        }
    }
    result
}

pub(super) fn changes(id: ObjectId, old: &Object, new: &Object) -> Vec<(EditTarget, Splice)> {
    let mut edits = Vec::new();
    let mut record = |target, before: &str, after: &str| {
        if before != after {
            let (range, inserted) = text_change(before, after);
            edits.push((
                target,
                Splice {
                    start: range.start,
                    removed: range.len(),
                    inserted: inserted.len(),
                },
            ));
        }
    };
    if let (Object::Table(a), Object::Table(b)) = (old, new) {
        for change in a.cells.diff(&b.cells) {
            let (&(row, column), before, after) = match change {
                DiffItem::Add(key, cell) => (key, "", cell.text.as_str()),
                DiffItem::Remove(key, cell) => (key, cell.text.as_str(), ""),
                DiffItem::Update {
                    old: (key, before),
                    new: (_, after),
                } => (key, before.text.as_str(), after.text.as_str()),
            };
            record(
                EditTarget::Cell(CellAddress {
                    table: id,
                    row,
                    column,
                }),
                before,
                after,
            );
        }
    } else if let (Some(before), Some(after)) = (diagnostics::text(old), diagnostics::text(new)) {
        record(EditTarget::Object(id), before, after);
    }
    edits
}

pub(super) fn replacement_size(
    before: &str,
    edits: &[(Range<usize>, &str)],
) -> Result<usize, ModelError> {
    let mut stops = boundaries(before).peekable();
    let mut length = before.len();
    let mut previous: Option<&Range<usize>> = None;
    for (range, inserted) in edits {
        if range.start > range.end
            || previous.is_some_and(|r| r.end > range.start || r.start == range.start)
        {
            return Err(ModelError::InvalidLocation);
        }
        for edge in [range.start, range.end] {
            while stops.next_if(|&i| i < edge).is_some() {}
            if stops.peek() != Some(&edge) {
                return Err(ModelError::InvalidLocation);
            }
        }
        length = (length - range.len())
            .checked_add(inserted.len())
            .ok_or(ModelError::ResourceLimit)?;
        previous = Some(range);
    }
    if edits.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    Ok(length)
}

impl Transaction<'_> {
    pub fn replace_utf8(
        &mut self,
        target: EditTarget,
        edits: &[(Range<usize>, &str)],
    ) -> Result<(), ModelError> {
        let before = target.text(self.model())?;
        self.model().check_edit_target(target)?;
        let length = replacement_size(before, edits)?;
        let mut next = String::new();
        next.try_reserve_exact(length)
            .map_err(|_| ModelError::ResourceLimit)?;
        let mut splices = Vec::new();
        splices
            .try_reserve_exact(edits.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        let mut cursor = 0;
        for (range, inserted) in edits {
            next.push_str(&before[cursor..range.start]);
            next.push_str(inserted);
            cursor = range.end;
            if &before[range.clone()] != *inserted {
                splices.push(Splice {
                    start: range.start,
                    removed: range.len(),
                    inserted: inserted.len(),
                });
            }
        }
        next.push_str(&before[cursor..]);
        let moved = self.0.rebased_pictures(target.object(), before, edits)?;
        let text_changed = before != next;
        if !text_changed
            && moved.is_empty()
            && (splices.is_empty()
                || (self.model().text_edits(target.object()).is_none()
                    && self.model().text_formats(target.object())?.is_empty()
                    && self.model().entry(target.object())?.properties.is_none()
                    && self.model().entry(target.object())?.revisions.is_none()
                    && self.model().comments.by_id.is_empty()))
        {
            return Ok(());
        }
        let id = target.object();
        let mut object = self.model().object(id)?.clone();
        let key = match (&mut object, target) {
            (Object::Paragraph(s), _)
            | (
                Object::Drawing(crate::Drawing {
                    shape: Shape::TextBox(s),
                    ..
                }),
                _,
            ) => {
                *s = next;
                (id, None)
            }
            (Object::Table(t), EditTarget::Cell(cell)) => {
                if text_changed
                    && t.formula_region(cell.row, cell.column)
                        .is_some_and(|g| g.fixed())
                {
                    return Err(ModelError::InvalidCell(cell));
                }
                let mut value = t.cell(cell.row, cell.column).cloned().unwrap_or_default();
                value.text = next;
                t.set(cell.row, cell.column, value)
                    .map_err(|_| ModelError::InvalidCell(cell))?;
                (id, Some((cell.row, cell.column)))
            }
            _ => return Err(ModelError::InvalidLocation),
        };
        let expired = match (&object, self.model().object(id)?) {
            (Object::Table(new), Object::Table(old)) if text_changed => {
                self.model().expired_group_caches(id, old, new)
            }
            _ => Vec::new(),
        };
        let properties = match &object {
            Object::Paragraph(after) => crate::paragraph::rebase(
                id,
                &self.model().entry(id)?.properties,
                before,
                after,
                edits,
            )?,
            _ => None,
        };
        let revisions = if let Object::Paragraph(after) = &object {
            crate::review::rebase(&self.model().entry(id)?.revisions, before, after, edits)?
        } else {
            None
        };
        self.0.rebase_comments(id, &object, |byte, affinity| {
            splices
                .iter()
                .rev()
                .fold(byte, |at, splice| splice.transform(at, affinity, false))
        })?;
        self.0.move_pictures(moved)?;
        if self.0.fonts.contains_key(&key) {
            let old = target.text(self.0)?;
            let mut fonts = self.0.fonts.clone();
            diagnostics::rebase_edits(&mut fonts, key, edits, old, length == 0);
            self.0.fonts = fonts;
        }
        if let EditTarget::Cell(cell) = target
            && length == 0
        {
            self.0.cell_fonts.remove(&cell);
        }
        self.0.retarget_text(id, &object, Some(edits))?;
        let entry = self
            .0
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        if let Object::Paragraph(old) = &*entry.object {
            entry.runs.rebase(edits, old);
            if let Some(divided) = &mut entry.divided {
                Arc::make_mut(divided).rebase(edits, old);
            }
        }
        if let Some(old) = diagnostics::text(&entry.object) {
            let properties = entry.properties.as_ref();
            let plain = properties.map(|p| crate::reference::plain(p, edits));
            crate::formatting::rebase(&mut entry.formats, edits, old, &plain.unwrap_or_default());
            crate::slide::rebase_box(&mut entry.box_design, edits, old);
        }
        entry.properties = properties;
        let before = std::mem::replace(&mut entry.revisions, revisions);
        entry.object = Arc::new(object);
        if let Some(before) = before {
            self.0.leave_moved(&before, id)?;
            self.0.relink_changes(id)?;
        }
        if text_changed && let EditTarget::Cell(at) = target {
            self.0.forget_formula_cache(at);
            for cell in expired {
                self.0.forget_formula_cache(cell);
            }
        }
        self.1
            .entry(target)
            .or_default()
            .extend(splices.into_iter().rev());
        Ok(())
    }
}
