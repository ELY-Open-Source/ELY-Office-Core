#![forbid(unsafe_code)]

mod handshake;

use std::collections::HashMap;
use std::fs::File;
use std::num::NonZeroU64;

pub use eoc_model as model;
pub use handshake::{Handshake, NegotiationError};
use model::{Document, DocumentId, Model, ModelError, ObjectId, Snapshot};

pub struct Source<'a> {
    pub file: &'a File,
    pub credential: Option<&'a [u8]>,
}

struct OpenDocument<'a> {
    document: Document,
    source: Option<Source<'a>>,
}

#[derive(Default)]
pub struct Session<'a> {
    documents: HashMap<DocumentId, OpenDocument<'a>>,
    clipboard: Option<(Snapshot, ObjectId)>,
    resources: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub content_width_emu: NonZeroU64,
    pub content_height_emu: NonZeroU64,
}

pub struct View {
    document: DocumentId,
    layout: Layout,
    selection: Option<ObjectId>,
    focused: bool,
    preedit: Option<String>,
}

impl View {
    pub fn document(&self) -> DocumentId {
        self.document
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
    }

    pub fn selection(&self) -> Option<ObjectId> {
        self.selection
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_deref()
    }

    pub fn set_preedit(&mut self, preedit: Option<String>) {
        self.preedit = preedit;
    }
}

#[derive(Clone)]
pub struct BoundSnapshot {
    snapshot: Snapshot,
    resources: u64,
    layout: Layout,
}

impl BoundSnapshot {
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn resources(&self) -> u64 {
        self.resources
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }
}

impl<'a> Session<'a> {
    pub fn add_document(
        &mut self,
        model: Model,
        source: Option<Source<'a>>,
    ) -> Result<DocumentId, ModelError> {
        let document = Document::new(model)?;
        let id = document.snapshot()?.version().document;
        self.documents
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        self.documents.insert(id, OpenDocument { document, source });
        Ok(id)
    }

    fn lookup(&self, id: DocumentId) -> Result<&OpenDocument<'_>, ModelError> {
        self.documents.get(&id).ok_or(ModelError::WrongDocument)
    }

    pub fn document(&self, id: DocumentId) -> Result<&Document, ModelError> {
        Ok(&self.lookup(id)?.document)
    }

    pub fn source(&self, id: DocumentId) -> Result<Option<&Source<'_>>, ModelError> {
        Ok(self.lookup(id)?.source.as_ref())
    }

    pub fn close(&mut self, id: DocumentId) -> Result<(), ModelError> {
        self.documents
            .remove(&id)
            .ok_or(ModelError::WrongDocument)?;
        if let Some((snapshot, _)) = &self.clipboard
            && snapshot.version().document == id
        {
            self.clipboard = None;
        }
        Ok(())
    }

    pub fn set_clipboard_source(
        &mut self,
        id: DocumentId,
        object: ObjectId,
    ) -> Result<(), ModelError> {
        let snapshot = self.document(id)?.snapshot()?;
        snapshot.model().object(object)?;
        self.clipboard = Some((snapshot, object));
        Ok(())
    }

    pub fn clipboard_source(&self) -> Option<(&Snapshot, ObjectId)> {
        self.clipboard
            .as_ref()
            .map(|(snapshot, id)| (snapshot, *id))
    }

    pub fn attach_view(&self, id: DocumentId, layout: Layout) -> Result<View, ModelError> {
        self.lookup(id)?;
        Ok(View {
            document: id,
            layout,
            selection: None,
            focused: false,
            preedit: None,
        })
    }

    pub fn select(&self, view: &mut View, selection: Option<ObjectId>) -> Result<(), ModelError> {
        let document = self.document(view.document)?;
        if let Some(id) = selection {
            document.snapshot()?.model().object(id)?;
        }
        view.selection = selection;
        Ok(())
    }

    pub fn resources_changed(&mut self) -> Result<u64, ModelError> {
        self.resources = self
            .resources
            .checked_add(1)
            .ok_or(ModelError::VersionExhausted)?;
        Ok(self.resources)
    }

    pub fn bind(&self, id: DocumentId, layout: Layout) -> Result<BoundSnapshot, ModelError> {
        Ok(BoundSnapshot {
            snapshot: self.document(id)?.snapshot()?,
            resources: self.resources,
            layout,
        })
    }

    pub fn bind_view(&self, view: &View) -> Result<BoundSnapshot, ModelError> {
        self.bind(view.document, view.layout)
    }

    pub fn is_current(&self, view: &View, bound: &BoundSnapshot) -> Result<bool, ModelError> {
        let current = self.document(view.document)?.snapshot()?;
        Ok(current.version() == bound.snapshot.version()
            && self.resources == bound.resources
            && view.layout == bound.layout)
    }
}
