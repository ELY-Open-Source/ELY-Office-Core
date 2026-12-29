#![forbid(unsafe_code)]

mod object;
mod style;
mod table;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

pub use object::{CellRange, Chart, ChartKind, Drawing, Equation, Object, Relation, Series, Shape};
pub use style::{Format, Style};
pub use table::{Cell, Table, TableError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StyleId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    IdExhausted,
    MissingObject(ObjectId),
    MissingStyle(StyleId),
    StyleCycle(StyleId),
    StyleInUse(StyleId),
    SelfReference(ObjectId),
    WrongTarget(Relation),
    InvalidRange(CellRange),
    ObjectInUse { target: ObjectId, source: ObjectId },
    InvalidPosition { index: usize, len: usize },
}

// IDs must not alias across documents or after a removal.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn allocate(counter: &AtomicU64) -> Result<u64, ModelError> {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| ModelError::IdExhausted)
}

struct Entry {
    object: Object,
    style: Option<StyleId>,
}

#[derive(Default)]
pub struct Model {
    objects: BTreeMap<ObjectId, Entry>,
    order: Vec<ObjectId>,
    incoming: BTreeSet<(ObjectId, ObjectId)>,
    styles: BTreeMap<StyleId, Style>,
}

impl Model {
    pub fn order(&self) -> &[ObjectId] {
        &self.order
    }

    pub fn move_to(&mut self, id: ObjectId, index: usize) -> Result<(), ModelError> {
        let old = self
            .order
            .iter()
            .position(|item| *item == id)
            .ok_or(ModelError::MissingObject(id))?;
        if index >= self.order.len() {
            return Err(ModelError::InvalidPosition {
                index,
                len: self.order.len(),
            });
        }
        self.order.remove(old);
        self.order.insert(index, id);
        Ok(())
    }

    fn entry(&self, id: ObjectId) -> Result<&Entry, ModelError> {
        self.objects.get(&id).ok_or(ModelError::MissingObject(id))
    }

    pub fn object(&self, id: ObjectId) -> Result<&Object, ModelError> {
        Ok(&self.entry(id)?.object)
    }

    pub fn dependents(
        &self,
        id: ObjectId,
    ) -> Result<impl Iterator<Item = ObjectId> + '_, ModelError> {
        self.entry(id)?;
        Ok(self
            .incoming
            .range((id, ObjectId(0))..=(id, ObjectId(u64::MAX)))
            .map(|&(_, source)| source))
    }

    fn validate(&self, id: Option<ObjectId>, object: &Object) -> Result<(), ModelError> {
        if let Object::Table(table) = object {
            for style in table.cells().filter_map(|(_, cell)| cell.style) {
                self.style(style)?;
            }
        }
        for link in object.relations() {
            if Some(link.target()) == id {
                return Err(ModelError::SelfReference(link.target()));
            }
            link.check(self.object(link.target())?)?;
        }
        if let Some(id) = id {
            for source in self.dependents(id)? {
                for link in self
                    .object(source)?
                    .relations()
                    .filter(|link| link.target() == id)
                {
                    link.check(object)?;
                }
            }
        }
        Ok(())
    }

    fn attach(&mut self, id: ObjectId, entry: Entry) {
        self.incoming
            .extend(entry.object.relations().map(|link| (link.target(), id)));
        self.objects.insert(id, entry);
    }

    fn detach(&mut self, id: ObjectId) -> Result<Entry, ModelError> {
        let entry = self
            .objects
            .remove(&id)
            .ok_or(ModelError::MissingObject(id))?;
        for link in entry.object.relations() {
            self.incoming.remove(&(link.target(), id));
        }
        Ok(entry)
    }

    pub fn insert(&mut self, object: Object) -> Result<ObjectId, ModelError> {
        self.validate(None, &object)?;
        let id = ObjectId(allocate(&NEXT_ID)?);
        self.attach(
            id,
            Entry {
                object,
                style: None,
            },
        );
        self.order.push(id);
        Ok(id)
    }

    pub fn replace(&mut self, id: ObjectId, object: Object) -> Result<(), ModelError> {
        self.entry(id)?;
        self.validate(Some(id), &object)?;
        let style = self.detach(id)?.style;
        self.attach(id, Entry { object, style });
        Ok(())
    }

    pub fn remove(&mut self, id: ObjectId) -> Result<Object, ModelError> {
        if let Some(source) = self.dependents(id)?.next() {
            return Err(ModelError::ObjectInUse { target: id, source });
        }
        let entry = self.detach(id)?;
        self.order.retain(|other| *other != id);
        Ok(entry.object)
    }

    pub fn set_style(&mut self, id: ObjectId, style: Option<StyleId>) -> Result<(), ModelError> {
        if let Some(style) = style {
            self.style(style)?;
        }
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .style = style;
        Ok(())
    }

    pub fn object_style(&self, id: ObjectId) -> Result<Option<StyleId>, ModelError> {
        Ok(self.entry(id)?.style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_exhaustion_does_not_wrap_or_reuse() {
        let counter = AtomicU64::new(u64::MAX - 1);
        assert_eq!(allocate(&counter), Ok(u64::MAX - 1));
        for _ in 0..2 {
            assert_eq!(allocate(&counter), Err(ModelError::IdExhausted));
        }
    }
}
