use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Model, ObjectId};
use roxmltree::Node;

use crate::xml::Edits;
use crate::{Error, Result, textbox};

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
