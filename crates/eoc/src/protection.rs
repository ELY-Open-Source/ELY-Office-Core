//! Protected parts of a document, and the keys that open them.
use eoc_io::keys;

use crate::model::{Capability, DiagnosticKind, ModelError, ObjectId, StoredKey, Transaction};
use crate::table::workbook;
use crate::{Credential, FileError, FileFormat, Input};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Protected {
    Sheet(ObjectId),
    /// The list of worksheets of a workbook.
    Structure,
    /// A table in a text document, or the innermost section that holds this block.
    Part(ObjectId),
}

impl Protected {
    fn object(self) -> Option<ObjectId> {
        match self {
            Self::Sheet(id) | Self::Part(id) => Some(id),
            Self::Structure => None,
        }
    }

    fn denied(self) -> FileError {
        FileError::Model(ModelError::Restricted {
            object: self.object(),
            level: Capability::ReadOnly,
            reason: match self {
                Self::Structure => DiagnosticKind::ProtectedStructure,
                _ => DiagnosticKind::ProtectedRegion,
            },
        })
    }

    /// The key that closes it now. One that is stored in an unknown way opens with nothing.
    fn stored(self, tx: &Transaction<'_>) -> Result<Option<StoredKey>, FileError> {
        let model = tx.model();
        let Self::Part(id) = self else {
            return Ok(model.protection_key(self.object()).cloned());
        };
        let place = model.guard_at(id, false);
        let mut parts = model.guarded_parts();
        match parts.find(|(at, _)| Some(*at) == place) {
            Some((_, part)) if part.keyed => part.key.clone().map(Some).ok_or(self.denied()),
            _ => Ok(None),
        }
    }

    fn set_key(self, tx: &mut Transaction<'_>, key: Option<StoredKey>) -> Result<(), ModelError> {
        match self {
            Self::Part(id) => tx.set_part_key(id, key),
            _ => tx.set_protection_key(self.object(), key),
        }
    }
}

fn text(key: &Credential) -> Result<&str, FileError> {
    std::str::from_utf8(key.as_bytes()).map_err(|_| FileError::InvalidCredential)
}

/// Lifts or sets a protection. One with a key is lifted with that key only. A key for a new one is
/// kept as Excel or LibreOffice keep it in files of this kind, and never as it was typed.
pub fn protect(
    tx: &mut Transaction<'_>,
    input: Option<Input>,
    part: Protected,
    protect: bool,
    key: Option<&Credential>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), FileError> {
    let inner = match part {
        // A section that is free may lie in one with a key, which closes it in its own right.
        Protected::Part(id) if protect => {
            tx.model().guard_at(id, true) == tx.model().guard_at(id, false)
        }
        _ => true,
    };
    let stored = if inner { part.stored(tx)? } else { None };
    if let Some(stored) = stored {
        if protect {
            return Err(part.denied());
        }
        let key = key.ok_or(FileError::CredentialRequired)?;
        if !keys::opens(&stored, text(key)?, cancelled)? {
            return Err(FileError::InvalidCredential);
        }
        part.set_key(tx, None)?;
    }
    match part {
        Protected::Sheet(id) => workbook::protect_sheet(tx, id, protect)?,
        Protected::Structure => tx.protect_structure(protect)?,
        Protected::Part(id) => tx.protect_part(id, protect)?,
    }
    if let Some(key) = key.filter(|_| protect) {
        // A document without a file becomes one of Office. Sections are only in files of ODF.
        let odf = matches!(
            input,
            Some(
                Input::Document(FileFormat::Ods(_) | FileFormat::Odt(_))
                    | Input::Template(FileFormat::Ods(_) | FileFormat::Odt(_))
            )
        );
        let stored = if odf {
            keys::new_digest(text(key)?)?
        } else {
            keys::new_key(text(key)?, cancelled)?
        };
        part.set_key(tx, Some(stored))?;
    }
    Ok(())
}
