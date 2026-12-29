use eoc_io::{FileFormat, Input, Package, Result};
use eoc_model::{DocumentId, Snapshot};

use crate::{FileError, Session, Source};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveTarget {
    Original,
    NewFile,
}

impl<'a> Session<'a> {
    pub fn create(&mut self, format: FileFormat) -> Result<DocumentId> {
        let (package, document) = Package::create(format)?;
        Ok(self.attach(document, None, Some(package))?)
    }

    pub fn open_bytes(&mut self, data: &[u8]) -> Result<DocumentId> {
        let (package, document) = Package::open(data)?;
        Ok(self.attach(document, None, Some(package))?)
    }

    pub fn open(&mut self, source: Source<'a>) -> Result<DocumentId> {
        let (package, document) = Package::open_file(source.file)?;
        let owner = (!matches!(package.input(), Input::Template(_))).then_some(source);
        Ok(self.attach(document, owner, Some(package))?)
    }

    pub fn input(&self, id: DocumentId) -> Result<Input> {
        let doc = self.lookup(id)?;
        Ok(doc.package.as_ref().ok_or(FileError::Unsupported)?.input())
    }

    pub fn encode(&self, snapshot: &Snapshot, target: SaveTarget) -> Result<Vec<u8>> {
        let doc = self.lookup(snapshot.version().document)?;
        let package = doc.package.as_ref().ok_or(FileError::Unsupported)?;
        if doc.document.is_read_only() {
            return Err(FileError::ReadOnly);
        }
        if target == SaveTarget::Original && doc.source.is_none() {
            return Err(FileError::NeedsNewFile);
        }
        package.encode(snapshot)
    }
}
