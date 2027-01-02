//! Parts of a text document that its author can protect: sections, tables and generated lists.
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::diagnostics::Output;
use crate::workbook::denied;
use crate::{DiagnosticKind, Location, Model, ModelError, ObjectId, StoredKey, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardKind {
    Section,
    Table,
    /// A generated list. Its protection belongs to the list and is not changed here.
    List,
}

/// One part, known by its place among all of them in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardedPart {
    pub kind: GuardKind,
    pub protected: bool,
    /// The file holds a key, so that only its owner may lift the protection.
    pub keyed: bool,
    /// The key, if it is stored in a way that is known here.
    pub key: Option<StoredKey>,
    /// The blocks that the file has in it, in reading order. A table is its own only member.
    pub members: Vec<ObjectId>,
}

impl Model {
    /// The parts by their place in the file.
    pub fn guarded_parts(&self) -> impl Iterator<Item = (u32, &GuardedPart)> {
        self.guards.iter().map(|(place, part)| (*place, &**part))
    }

    /// Records a part of the file, or more members of one that is known.
    pub fn record_guard(&mut self, place: u32, part: GuardedPart) -> Result<(), ModelError> {
        for &id in &part.members {
            self.entry(id)?;
        }
        let next = match self.guards.get(&place) {
            None => part,
            Some(known) => {
                let mut known = GuardedPart::clone(known);
                let new = part.members.into_iter();
                let new: Vec<_> = new.filter(|id| !known.members.contains(id)).collect();
                known.members.extend(new);
                known
            }
        };
        self.guards.insert(place, Arc::new(next));
        Ok(())
    }

    /// Names an object that the protection of a part closes.
    pub fn report_guarded(&mut self, location: Location) -> Result<(), ModelError> {
        location.object().ok_or(ModelError::InvalidLocation)?;
        self.record_issue(
            DiagnosticKind::ProtectedRegion,
            location,
            Some(Output::Author),
        )
    }

    /// The blocks side by side from the first to the last member, also those that came later.
    fn span(&self, part: &GuardedPart) -> &[ObjectId] {
        let mut here = part.members.iter().filter(|id| self.object(**id).is_ok());
        let Some(&first) = here.next() else {
            return &[];
        };
        let story = self.story_of(first);
        let all = match story {
            Some(story) => self.story(story).unwrap_or_default(),
            None => self.order(),
        };
        let last = here
            .rfind(|id| self.story_of(**id) == story)
            .unwrap_or(&first);
        let at = |wanted: &ObjectId| all.iter().position(|id| id == wanted);
        match (at(&first), at(last)) {
            (Some(from), Some(to)) if from <= to => &all[from..=to],
            _ => &[],
        }
    }

    /// Everything that the parts chosen here close.
    fn closed_by(&self, chosen: impl Fn(u32, &GuardedPart) -> bool) -> BTreeSet<ObjectId> {
        let mut closed = BTreeSet::new();
        for (place, part) in self.guarded_parts() {
            if !chosen(place, part) {
                continue;
            }
            closed.extend(self.walk_blocks(self.span(part)));
            if part.kind == GuardKind::Table {
                // A table around it cannot be copied or removed without it.
                let mut inner = part.members.first().copied();
                while let Some(cell) = inner.and_then(|id| self.cell_of(id)) {
                    closed.insert(cell.table);
                    inner = Some(cell.table);
                }
            }
        }
        if !closed.is_empty() {
            let anchored = self.walk().filter(|&id| {
                let anchor = self.picture_anchor(id).ok().flatten();
                anchor.is_some_and(|(owner, _)| closed.contains(&owner))
            });
            let anchored: Vec<_> = anchored.collect();
            closed.extend(anchored);
        }
        closed
    }

    /// What stays closed for a change that leads to `after`, which may lift a protection as well.
    pub(crate) fn closed_after(&self, after: &Model) -> BTreeSet<ObjectId> {
        self.closed_by(|place, part| {
            part.protected && after.guards.get(&place).is_none_or(|next| next.protected)
        })
    }

    /// The part that lifting or setting a protection at this object means: the innermost one.
    pub fn guard_at(&self, object: ObjectId, protect: bool) -> Option<u32> {
        let found = self.guarded_parts().filter(|(_, part)| {
            let open = protect || part.protected;
            open && match part.kind {
                GuardKind::Table => part.members.first() == Some(&object),
                _ => part.members.contains(&object) || self.span(part).contains(&object),
            }
        });
        found.map(|(place, _)| place).last()
    }

    fn set_guard(&mut self, object: ObjectId, protect: bool) -> Result<(), ModelError> {
        self.entry(object)?;
        self.check_complete()?;
        let Some(place) = self.guard_at(object, protect) else {
            // Nothing to lift is no mistake. Only parts of the file can be protected.
            return if protect {
                Err(ModelError::InvalidLocation)
            } else {
                Ok(())
            };
        };
        let mut part = GuardedPart::clone(&self.guards[&place]);
        if part.protected == protect {
            return Ok(());
        }
        if part.kind == GuardKind::List || part.keyed && part.protected {
            return Err(denied(object));
        }
        let before = self.closed_by(|_, part| part.protected);
        part.protected = protect;
        part.keyed = false;
        part.key = None;
        self.guards.insert(place, Arc::new(part));
        let after = self.closed_by(|_, part| part.protected);
        for id in before.difference(&after) {
            self.open_guarded(*id);
        }
        for &id in after.difference(&before) {
            self.report_guarded(Location::Object(id))?;
        }
        Ok(())
    }
}

impl Transaction<'_> {
    /// Lifts or sets the protection of the table, or of the innermost section that holds this block.
    /// A protection with a key is not lifted before `set_part_key` took the key off.
    pub fn protect_part(&mut self, object: ObjectId, protect: bool) -> Result<(), ModelError> {
        self.0.set_guard(object, protect)
    }

    /// Takes the key off the protection that `protect_part` would lift here, or gives it one. Only
    /// sections have a key. The caller has compared the old one before.
    pub fn set_part_key(
        &mut self,
        object: ObjectId,
        key: Option<StoredKey>,
    ) -> Result<(), ModelError> {
        let place = self.0.guard_at(object, false);
        let place = place.ok_or(ModelError::InvalidLocation)?;
        let mut part = GuardedPart::clone(&self.0.guards[&place]);
        if key.is_some() && part.kind != GuardKind::Section {
            return Err(denied(object));
        }
        part.keyed = key.is_some();
        part.key = key;
        self.0.guards.insert(place, Arc::new(part));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Capability, Document, Object, Snapshot};

    fn part(kind: GuardKind, protected: bool, members: &[ObjectId]) -> GuardedPart {
        GuardedPart {
            kind,
            protected,
            keyed: false,
            key: None,
            members: members.to_vec(),
        }
    }

    /// Five paragraphs: the outer section holds the middle three, the inner one the third.
    fn nested(keyed: bool) -> (Document, Vec<ObjectId>) {
        let mut model = Model::default();
        let ids: Vec<_> = (0..5)
            .map(|n| model.insert(Object::Paragraph(n.to_string())).unwrap())
            .collect();
        let outer = part(GuardKind::Section, true, &ids[1..4]);
        let inner = GuardedPart {
            keyed,
            ..part(GuardKind::Section, true, &ids[2..3])
        };
        model.record_guard(0, outer).unwrap();
        model.record_guard(1, inner).unwrap();
        for &id in &ids[1..4] {
            model.report_guarded(Location::Object(id)).unwrap();
        }
        (Document::new(model).unwrap(), ids)
    }

    fn closed(snapshot: &Snapshot, ids: &[ObjectId]) -> Vec<bool> {
        let model = snapshot.model();
        let state = |&id| model.capability(id).unwrap() == Capability::ReadOnly;
        ids.iter().map(state).collect()
    }

    fn lift(document: &Document, at: ObjectId, protect: bool) -> Result<Snapshot, ModelError> {
        let now = document.snapshot()?;
        document.edit(now.version(), |tx| tx.protect_part(at, protect))
    }

    #[test]
    fn a_lifted_part_stays_closed_where_another_one_holds_it() {
        let (document, ids) = nested(false);
        let start = document.snapshot().unwrap();
        assert_eq!(closed(&start, &ids), [false, true, true, true, false]);
        // The inner one first, which changes nothing that can be seen yet.
        let inner = lift(&document, ids[2], false).unwrap();
        assert_ne!(inner.version(), start.version());
        assert_eq!(closed(&inner, &ids), [false, true, true, true, false]);
        let open = lift(&document, ids[2], false).unwrap();
        assert_eq!(closed(&open, &ids), [false; 5]);
        let edit = |tx: &mut Transaction<'_>| tx.replace(ids[1], Object::Paragraph("x".into()));
        document.edit(open.version(), edit).unwrap();
        document
            .undo(document.snapshot().unwrap().version())
            .unwrap();
        let back = document.undo(document.snapshot().unwrap().version());
        assert_eq!(
            closed(&back.unwrap(), &ids),
            [false, true, true, true, false]
        );
        let again = document.redo(document.snapshot().unwrap().version());
        assert_eq!(closed(&again.unwrap(), &ids), [false; 5]);
    }

    #[test]
    fn one_step_may_lift_and_edit_but_not_edit_what_stays_closed() {
        let (document, ids) = nested(false);
        let start = document.snapshot().unwrap();
        let refused = document.edit(start.version(), |tx| {
            tx.protect_part(ids[2], false)?;
            tx.replace(ids[2], Object::Paragraph("x".into()))
        });
        assert_eq!(refused.err(), Some(denied(ids[2])));
        let done = document.edit(start.version(), |tx| {
            tx.protect_part(ids[1], false)?;
            tx.replace(ids[1], Object::Paragraph("x".into()))?;
            tx.remove(ids[3]).map(drop)
        });
        let left = [ids[0], ids[1], ids[2], ids[4]];
        assert_eq!(closed(&done.unwrap(), &left), [false, false, true, false]);
    }

    #[test]
    fn a_key_and_other_locks_are_not_lifted() {
        let (document, ids) = nested(true);
        assert_eq!(lift(&document, ids[2], false).err(), Some(denied(ids[2])));
        let (document, ids) = nested(false);
        let mut model = document.snapshot().unwrap().model().trial();
        let own = Location::Object(ids[1]);
        model.report(DiagnosticKind::ProtectedRegion, own).unwrap();
        let document = Document::new(model).unwrap();
        let open = lift(&document, ids[1], false).unwrap();
        assert_eq!(closed(&open, &ids), [false, true, true, false, false]);
    }

    #[test]
    fn a_section_opens_when_its_key_is_off_and_takes_another_one() {
        let (document, ids) = nested(true);
        let now = document.snapshot().unwrap();
        let open = document.edit(now.version(), |tx| {
            tx.set_part_key(ids[2], None)?;
            tx.protect_part(ids[2], false)?;
            tx.protect_part(ids[1], false)
        });
        assert_eq!(closed(&open.unwrap(), &ids), [false; 5]);
        let now = document.snapshot().unwrap();
        let shut = document.edit(now.version(), |tx| {
            tx.protect_part(ids[2], true)?;
            tx.set_part_key(ids[2], Some(StoredKey::Short(7)))
        });
        assert!(closed(&shut.unwrap(), &ids)[2]);
        assert_eq!(lift(&document, ids[2], false).err(), Some(denied(ids[2])));
    }

    #[test]
    fn a_set_protection_closes_what_came_between_and_only_parts_of_the_file() {
        let (document, ids) = nested(false);
        lift(&document, ids[1], false).unwrap();
        lift(&document, ids[2], false).unwrap();
        let now = document.snapshot().unwrap();
        let mut new = None;
        let place = crate::ParagraphPlace::Before(ids[2]);
        let edit = |tx: &mut Transaction<'_>| {
            new = Some(tx.insert_paragraph("new".into(), place)?);
            Ok(())
        };
        document.edit(now.version(), edit).unwrap();
        let shut = lift(&document, ids[3], true).unwrap();
        assert_eq!(closed(&shut, &ids), [false, true, true, true, false]);
        assert_eq!(closed(&shut, &[new.unwrap()]), [true]);
        assert_eq!(
            lift(&document, ids[0], true).err(),
            Some(ModelError::InvalidLocation)
        );
        let same = lift(&document, ids[0], false).unwrap();
        assert_eq!(same.content_id(), shut.content_id());
    }
}
