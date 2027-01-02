use std::fs::File;
use std::sync::Arc;

use eoc_io::{Package, Result};
use zeroize::Zeroizing;

use crate::files::{Hashed, hashed};
use crate::memory::admit;
use crate::model::memory::{Account, Ledger};
use crate::model::{Diagnostic, Document, DocumentId, ModelError, Version};
use crate::{
    ActionState, DocumentApp, Encryption, Engine, EngineError, FileError, Input, LoadProgress,
    Queue, Session, Source, Task, TaskContext, TaskError,
};

/// A credential for work that outlives the caller's buffer. It is cleared on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential(Zeroizing<Vec<u8>>);

impl Credential {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential(..)")
    }
}

#[derive(Default)]
pub struct OpenOptions {
    pub credential: Option<Credential>,
    /// Paragraphs, sheets or slides to read before returning. `None` reads the whole body.
    pub first_units: Option<usize>,
}

impl OpenOptions {
    fn credential(&self) -> Option<&[u8]> {
        self.credential.as_ref().map(|c| c.0.as_slice())
    }
}

/// A parsed document that no session owns yet.
pub struct Opened {
    account: Account,
    parsed: Hashed,
}

impl Opened {
    pub fn input(&self) -> Input {
        self.parsed.0.input()
    }
}

#[derive(Clone, Debug)]
pub struct DocumentInfo {
    pub version: Version,
    /// `None` for a document built from a model instead of a file format.
    pub input: Option<Input>,
    pub saved_revision: u64,
    pub modified: bool,
    pub edit: ActionState,
    /// An original file is bound and can be the save target.
    pub has_source: bool,
    pub encryption: Option<Encryption>,
    pub loading: Option<LoadProgress>,
    pub diagnostics: Vec<Diagnostic>,
}

impl DocumentInfo {
    pub fn app(&self) -> Option<DocumentApp> {
        self.input.map(Input::app)
    }
}

pub(crate) fn file_error(error: FileError) -> TaskError<FileError> {
    match error {
        FileError::Cancelled => TaskError::Cancelled,
        FileError::Memory(error) | FileError::Model(ModelError::Memory(error)) => {
            TaskError::Memory(error)
        }
        error => TaskError::Failed(error),
    }
}

fn opened(
    context: &TaskContext,
    ledger: &Ledger,
    read: impl FnOnce() -> Result<(Package, Document)>,
) -> std::result::Result<Opened, TaskError<FileError>> {
    context.check()?;
    let (account, parsed) = admit(ledger, |account| {
        let parsed = hashed(read()?)?;
        parsed.1.set_account(account)?;
        Ok(parsed)
    })
    .map_err(file_error)?;
    context.check()?;
    let body = parsed.0.load_progress().body;
    context.progress(body.loaded as u64, Some(body.total as u64));
    Ok(Opened { account, parsed })
}

impl Engine {
    /// Parse without borrowing a session. Finish with `Session::attach_opened`.
    pub fn open_bytes(
        &self,
        queue: Queue,
        data: Arc<[u8]>,
        options: OpenOptions,
    ) -> std::result::Result<Task<Opened, FileError>, EngineError> {
        let ledger = self.ledger().clone();
        self.submit(queue, move |context| {
            let _input = context.reserve(data.len() as u64)?;
            opened(context, &ledger, || {
                Package::open_bytes(&data, options.credential(), options.first_units)
            })
        })
    }

    pub fn open_file(
        &self,
        queue: Queue,
        file: File,
        options: OpenOptions,
    ) -> std::result::Result<Task<Opened, FileError>, EngineError> {
        let ledger = self.ledger().clone();
        self.submit(queue, move |context| {
            opened(context, &ledger, || {
                Package::open_source(&file, options.credential(), options.first_units)
            })
        })
    }
}

impl<'a> Session<'a> {
    /// `source` binds the original file. A handle to other content is rejected when saving.
    /// A file that is open already keeps its document, and what was parsed again is dropped.
    pub fn attach_opened(
        &mut self,
        opened: Opened,
        source: Option<Source<'a>>,
    ) -> Result<DocumentId> {
        let Opened { account, parsed } = opened;
        match source {
            Some(source) if let Some(id) = self.find_writer(source.file)? => Ok(id),
            Some(source) => self.attach_source(source, (account, parsed)),
            None => Ok(self.attach(account, parsed.1, None, Some(parsed.0))?),
        }
    }

    pub fn document_ids(&self) -> impl ExactSizeIterator<Item = DocumentId> {
        self.documents.keys().copied()
    }

    pub fn document_info(&self, id: DocumentId) -> Result<DocumentInfo> {
        let opened = self.lookup(id)?;
        let document = &opened.document;
        let snapshot = document.snapshot()?;
        let package = opened.package.as_deref();
        Ok(DocumentInfo {
            version: snapshot.version(),
            input: package.map(Package::input),
            saved_revision: document.saved_revision()?,
            modified: document.is_modified()?,
            edit: if document.is_read_only() {
                ActionState::ReadOnly
            } else {
                ActionState::Available
            },
            has_source: opened.source.is_some() || opened.bound.is_some(),
            encryption: package.and_then(Package::encryption),
            loading: package.map(Package::load_progress),
            diagnostics: snapshot.model().diagnostics().cloned().collect(),
        })
    }
}
