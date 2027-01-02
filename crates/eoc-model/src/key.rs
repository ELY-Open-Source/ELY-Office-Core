//! What a file keeps of the key that opens a protected worksheet or the structure of a workbook.
use std::fmt;
use std::sync::Arc;

use crate::workbook::denied;
use crate::{DiagnosticKind, Location, Model, ModelError, ObjectId, SheetProtection, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMethod {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

/// It does not hold the key, and the file layer compares it with one.
#[derive(Clone, PartialEq, Eq)]
pub enum StoredKey {
    Salted {
        method: KeyMethod,
        hash: Arc<[u8]>,
        salt: Arc<[u8]>,
        rounds: u32,
    },
    /// A digest of the key alone, as ODF files keep it.
    Digest { method: KeyMethod, hash: Arc<[u8]> },
    /// Sixteen bits from the letters. Many other keys open it too.
    Short(u16),
}

impl fmt::Debug for StoredKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredKey(..)")
    }
}

fn structure_denied() -> ModelError {
    ModelError::Restricted {
        object: None,
        level: crate::Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedStructure,
    }
}

impl Model {
    /// The key of a worksheet, or of the structure of the workbook without one.
    pub fn protection_key(&self, sheet: Option<ObjectId>) -> Option<&StoredKey> {
        self.workbook.keys.get(&sheet)
    }

    /// Whether worksheets can be added, removed, moved and renamed.
    pub fn structure_protection(&self) -> SheetProtection {
        self.workbook.structure
    }

    /// Only a protection that is described here can have a key.
    pub fn set_protection_key(
        &mut self,
        sheet: Option<ObjectId>,
        key: Option<StoredKey>,
    ) -> Result<(), ModelError> {
        let protection = match sheet {
            Some(id) => {
                self.sheet(id)
                    .ok_or(ModelError::MissingObject(id))?
                    .protection
            }
            None => self.structure_protection(),
        };
        match key {
            Some(_) if protection != SheetProtection::Locked => {
                return Err(ModelError::InvalidLocation);
            }
            Some(key) => self.workbook.keys.insert(sheet, key),
            None => self.workbook.keys.remove(&sheet),
        };
        Ok(())
    }

    pub fn set_structure_protection(
        &mut self,
        protection: SheetProtection,
    ) -> Result<(), ModelError> {
        let before = std::mem::replace(&mut self.workbook.structure, protection);
        if protection != SheetProtection::Locked {
            self.workbook.keys.remove(&None);
        }
        match (before, protection) {
            (SheetProtection::None, SheetProtection::None) => {}
            (SheetProtection::None, _) => {
                self.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
            }
            (_, SheetProtection::None) => self.open_structure(),
            _ => {}
        }
        Ok(())
    }
}

impl Transaction<'_> {
    /// Takes the key off a protection or gives it one. The caller has compared the old key before.
    pub fn set_protection_key(
        &mut self,
        sheet: Option<ObjectId>,
        key: Option<StoredKey>,
    ) -> Result<(), ModelError> {
        self.0.set_protection_key(sheet, key)
    }

    /// Lifts or sets the protection of the structure of a workbook. One with a key stays.
    pub fn protect_structure(&mut self, protect: bool) -> Result<(), ModelError> {
        let model = self.model();
        if model.order().iter().all(|id| model.sheet(*id).is_none()) {
            return Err(ModelError::InvalidLocation);
        }
        model.check_complete()?;
        if model.structure_protection() == SheetProtection::Source
            || model.protection_key(None).is_some()
        {
            return Err(structure_denied());
        }
        self.0.set_structure_protection(if protect {
            SheetProtection::Locked
        } else {
            SheetProtection::None
        })
    }

    /// A protection with a key does not change before the key is off.
    pub(crate) fn check_key(&self, sheet: ObjectId) -> Result<(), ModelError> {
        match self.model().protection_key(Some(sheet)) {
            Some(_) => Err(denied(sheet)),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, Object, SheetVisibility, Snapshot, Table, Worksheet};

    fn sheet(name: &str, protection: SheetProtection) -> Worksheet {
        Worksheet {
            name: name.into(),
            visibility: SheetVisibility::Visible,
            protection,
        }
    }

    fn book() -> (Document, ObjectId) {
        let mut model = Model::default();
        let id = model
            .insert(Object::Table(Table::new(4, 4).unwrap()))
            .unwrap();
        model
            .set_sheet(id, sheet("One", SheetProtection::Locked))
            .unwrap();
        for part in [Some(id), None] {
            let early = model.set_protection_key(part, Some(StoredKey::Short(1)));
            assert_eq!(early.is_err(), part.is_none());
        }
        let lock = SheetProtection::Locked;
        model.set_structure_protection(lock).unwrap();
        let key = Some(StoredKey::Short(2));
        model.set_protection_key(None, key).unwrap();
        (Document::new(model).unwrap(), id)
    }

    fn step(
        document: &Document,
        change: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Snapshot, ModelError> {
        document.edit(document.snapshot()?.version(), change)
    }

    #[test]
    fn a_protection_stays_until_its_key_is_off() {
        let (document, id) = book();
        let open = sheet("One", SheetProtection::None);
        let refused = step(&document, |tx| tx.set_sheet(id, open.clone()));
        assert_eq!(refused.err(), Some(denied(id)));
        let refused = step(&document, |tx| {
            tx.set_sheet_permissions(id, Default::default())
        });
        assert_eq!(refused.err(), Some(denied(id)));
        let refused = step(&document, |tx| tx.protect_structure(false));
        assert_eq!(refused.err(), Some(structure_denied()));

        let lifted = step(&document, |tx| {
            tx.set_protection_key(Some(id), None)?;
            tx.set_sheet(id, open.clone())
        });
        let lifted = lifted.unwrap();
        assert_eq!(lifted.model().protection_key(Some(id)), None);
        assert!(lifted.model().protection_key(None).is_some());
    }

    #[test]
    fn one_step_may_open_a_sheet_and_write_but_not_shut_it_again() {
        let (document, id) = book();
        let write = |tx: &mut Transaction<'_>, last| {
            tx.set_protection_key(Some(id), None)?;
            tx.set_sheet(id, sheet("One", SheetProtection::None))?;
            let mut table = Table::new(4, 4).unwrap();
            let text = crate::CellValue::Text("x".into());
            table.set_value(1, 1, text).unwrap();
            tx.replace(id, Object::Table(table))?;
            tx.set_sheet(id, sheet("One", last))
        };
        let refused = step(&document, |tx| write(tx, SheetProtection::Locked));
        assert_eq!(refused.err(), Some(denied(id)));
        assert!(step(&document, |tx| write(tx, SheetProtection::None)).is_ok());
    }

    #[test]
    fn the_structure_opens_and_closes_and_a_step_back_closes_it_again() {
        let (document, id) = book();
        let rename = |tx: &mut Transaction<'_>| {
            tx.set_protection_key(Some(id), None)?;
            tx.set_sheet(id, sheet("Two", SheetProtection::Locked))
        };
        let refused = step(&document, rename);
        assert_eq!(refused.err(), Some(structure_denied()));
        let open = step(&document, |tx| {
            tx.set_protection_key(None, None)?;
            tx.protect_structure(false)?;
            rename(tx)
        });
        let open = open.unwrap();
        let locks = |state: &Snapshot| {
            let all = state.model().reported();
            all.filter(|d| d.kind == DiagnosticKind::ProtectedStructure)
                .count()
        };
        assert_eq!(locks(&open), 0);
        let back = document.undo(open.version()).unwrap();
        assert_eq!(locks(&back), 1);
        assert_eq!(
            back.model().protection_key(None),
            Some(&StoredKey::Short(2))
        );
        let refused = step(&document, |tx| tx.protect_structure(false));
        assert_eq!(refused.err(), Some(structure_denied()));
    }
}
