use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Model, Object, ObjectId, Shape};
use roxmltree::Node;

use crate::xml::Edits;
use crate::{Error, Result, textbox};

#[cfg(test)]
mod tests;

pub(crate) fn by_source<'a>(
    before: &Model,
    after: &'a Model,
) -> Result<(std::borrow::Cow<'a, [ObjectId]>, BTreeSet<usize>)> {
    if before.slides() == after.slides() {
        return Ok((std::borrow::Cow::Borrowed(after.order()), BTreeSet::new()));
    }
    if after.slides().is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut grouped = BTreeMap::new();
    for (index, &id) in after.slides().iter().enumerate() {
        grouped.insert(id, (index, Vec::new()));
    }
    let mut previous = 0;
    for &id in after.order() {
        let owner = after.slide_of(id)?.ok_or(Error::Unrepresentable)?;
        let (index, values) = grouped.get_mut(&owner).ok_or(Error::InvalidSlideIndex)?;
        if *index < previous {
            return Err(Error::Unrepresentable);
        }
        previous = *index;
        values.push(id);
    }
    let mut ordered = Vec::with_capacity(after.order().len());
    let mut removed = BTreeSet::new();
    for (index, id) in before.slides().iter().enumerate() {
        if let Some((_, mut values)) = grouped.remove(id) {
            ordered.append(&mut values);
        } else {
            removed.insert(index);
        }
    }
    if !grouped.is_empty() {
        return Err(Error::InvalidSlideIndex);
    }
    Ok((std::borrow::Cow::Owned(ordered), removed))
}

pub(crate) struct Layer {
    pub id: ObjectId,
    pub source: Option<usize>,
    pub copy: bool,
}

pub(crate) struct Layers {
    original: Vec<Vec<ObjectId>>,
    current: Vec<Vec<Layer>>,
}

impl Layers {
    pub(crate) fn new(before: &Model, after: &Model) -> Result<Self> {
        let mut old = before.page_objects().map_err(|_| Error::Unrepresentable)?;
        let mut new = after.page_objects().map_err(|_| Error::Unrepresentable)?;
        let mut original = Vec::with_capacity(old.len());
        let mut current = Vec::with_capacity(old.len());
        for page in before.slides() {
            let ids = old.remove(page).ok_or(Error::InvalidSlideIndex)?;
            let positions: BTreeMap<_, _> = ids.iter().copied().zip(0..).collect();
            let mut layers = Vec::new();
            for id in new.remove(page).into_iter().flatten() {
                let origin = after.copy_source(id).unwrap_or(id);
                let source = positions.get(&origin).copied();
                let Object::Drawing(drawing) = after.object(id)? else {
                    return Err(Error::Unrepresentable);
                };
                if after.object_style(id)?.is_some() {
                    return Err(Error::Unrepresentable);
                }
                if source.is_some() {
                    let Object::Drawing(was) = before.object(origin)? else {
                        return Err(Error::Unrepresentable);
                    };
                    if !matches!(
                        (&was.shape, &drawing.shape),
                        (Shape::TextBox(_), Shape::TextBox(_))
                            | (Shape::Picture(_), Shape::Picture(_))
                    ) {
                        return Err(Error::Unrepresentable);
                    }
                } else if !matches!(&drawing.shape, Shape::Picture(_) | Shape::TextBox(_))
                    || before.object(origin).is_ok()
                {
                    return Err(Error::Unrepresentable);
                }
                layers.push(Layer {
                    id,
                    source,
                    copy: source.is_some() && origin != id,
                });
            }
            original.push(ids);
            current.push(layers);
        }
        if !new.is_empty() {
            return Err(Error::InvalidSlideIndex);
        }
        Ok(Self { original, current })
    }

    pub(crate) fn entries(&self, index: usize) -> Result<&[ObjectId]> {
        self.original
            .get(index)
            .map(Vec::as_slice)
            .ok_or(Error::InvalidSlideIndex)
    }

    pub(crate) fn layers(&self, index: usize) -> Result<&[Layer]> {
        self.current
            .get(index)
            .map(Vec::as_slice)
            .ok_or(Error::InvalidSlideIndex)
    }
}

pub(crate) struct Placement<'a> {
    pub source: usize,
    pub copy: bool,
    pub old: &'a str,
    pub value: &'a str,
}

pub(crate) struct Page<'a> {
    pub entries: Vec<Placement<'a>>,
    pub deleted: BTreeSet<usize>,
    pub structural: bool,
}

pub(crate) fn page<'a>(
    count: usize,
    ids: &mut &[ObjectId],
    pending: &mut &[ObjectId],
    before: &'a Model,
    after: &'a Model,
) -> Result<Page<'a>> {
    let (current, rest) = ids.split_at_checked(count).ok_or(Error::Unrepresentable)?;
    *ids = rest;
    let positions: BTreeMap<_, _> = current.iter().copied().zip(0..).collect();
    let mut deleted = (0..count).collect::<BTreeSet<_>>();
    let mut entries = Vec::new();
    let mut structural = false;
    while let Some((&id, rest)) = pending.split_first() {
        let original = after.copy_source(id).unwrap_or(id);
        let Some(&source) = positions.get(&original) else {
            break;
        };
        let (bounds, old) = textbox(before, original)?;
        let (new_bounds, value) = textbox(after, id)?;
        if bounds != new_bounds {
            return Err(Error::Unrepresentable);
        }
        let copy = id != original;
        if !copy {
            deleted.remove(&source);
        }
        structural |= copy || entries.len() != source;
        entries.push(Placement {
            source,
            copy,
            old,
            value,
        });
        *pending = rest;
    }
    structural |= !deleted.is_empty();
    Ok(Page {
        entries,
        deleted,
        structural,
    })
}

impl Page<'_> {
    pub(crate) fn write(
        &self,
        slots: &[(Node<'_, '_>, Node<'_, '_>)],
        edits: &mut Edits,
        remaining: &mut usize,
        mut edit: impl FnMut(usize, &Placement<'_>, &mut Edits) -> Result<()>,
    ) -> Result<()> {
        if !self.structural {
            for (i, entry) in self.entries.iter().enumerate() {
                if entry.value != entry.old {
                    edit(i, entry, edits)?;
                }
            }
            return Ok(());
        }
        for &index in &self.deleted {
            edits.replace(slots[index].0.range(), String::new());
        }
        let mut destinations = slots
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.deleted.contains(i))
            .map(|(_, (shape, _))| shape.range())
            .peekable();
        for (i, entry) in self.entries.iter().enumerate() {
            let mut local = Edits::default();
            edit(i, entry, &mut local)?;
            let shape = slots[entry.source].0;
            let target = if entry.copy {
                let at = match destinations.peek() {
                    Some(next) => next.start,
                    None => slots.last().ok_or(Error::Unrepresentable)?.0.range().end,
                };
                at..at
            } else {
                destinations.next().ok_or(Error::Unrepresentable)?
            };
            let fragment = local.apply_node(shape)?;
            *remaining = remaining.checked_sub(fragment.len()).ok_or(Error::Limit)?;
            if fragment != shape.document().input_text()[target.clone()] {
                edits.replace(target, fragment);
            }
        }
        Ok(())
    }
}
