#![deny(unsafe_code)]

mod accessibility;
mod actions;
mod autosave;
mod clip;
pub mod desk;
mod documents;
mod drag;
mod engine;
mod events;
mod file_state;
mod files;
mod find;
mod format;
mod frame;
mod handshake;
mod ime;
mod keys;
mod media;
mod memory;
mod merge;
mod objects;
mod output;
mod pointer;
mod protection;
mod query;
pub mod recovery;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/robust/rng.rs"]
mod rng;
mod selection;
mod sharing;
mod slides;
pub mod storage;
mod tasks;
mod view;

pub use accessibility::{CellValue, Role, SemanticAction, SemanticId, SemanticNode, Semantics};
pub use actions::{Action, ActionState, DisabledReason, EditCommand, EditOutcome};
pub use autosave::{
    Action as AutosaveAction, Autosave, Error as AutosaveError, PauseReason, RecoveryOutcome,
    Request, RequestId, Running, Status as AutosaveStatus, Task as AutosaveTask, Waiting,
    WriteProgress, Written,
};
pub use clip::{ClipNotes, Copied, MAX_CLIP_BYTES, Pasted, Unpacked};
pub use documents::{Credential, DocumentInfo, OpenOptions, Opened};
pub use drag::DrawingDrag;
pub use engine::{
    Engine, EngineError, EngineInfo, EngineUsage, Feature, FontSource, FontSourceReport,
    FormatSupport, InputLimits, InstructionSet, Instructions, Limits, RenderBackend, Support,
    SupportReason,
};
pub use eoc_model::tasks::{
    Canceller, Queue, Reservation, Subscription, Task, TaskContext, TaskError, TaskId,
    TaskProgress, TaskState, TaskStatus, TaskUsage,
};
pub use eoc_model::{Affinity, EditTarget, TextAnchor};
pub use eoc_text as text;
pub use events::{Event, EventFeed, EventKind};
pub use file_state::{
    Access, FileIdentity, FilePhase, FileState, FileTarget, Fingerprint, InputBuffer, InputKind,
    PendingInput, SaveId, SaveOutcome, SaveReport, SaveStateError,
};
pub use find::{FindError, FindScope};
pub use format::{Mixed, SelectionFormat, format_text};
pub use frame::{
    ColorSpace, Frame, Invalidation, PixelFormat, PixelInfo, ReleaseToken, RenderArea,
    RenderRequest, Rendered, RepaintReason, Tile,
};
pub use ime::CompositionId;
pub use keys::{DeleteDirection, TextActions};
pub use media::{
    CaptionTrack, DecoderOffer, DeviceState, MediaPlayback, MediaReport, MediaResource,
    MediaSupport, MediaToken,
};
pub use merge::{MailMerge, MergeError, MergeFile, RecordSelection};
pub use output::{EncodedOutput, ExportError, OutputJob, OutputPlan, OutputTarget, PdfOutput};
pub use protection::{Protected, protect};
pub use query::{
    Dependencies, LaidOut, PageBounds, PageContent, QueryError, Region, RegionCell, ReviewItem,
    Versioned,
};
mod typeset;
pub use pointer::TextLine;
use selection::Selection;
pub use selection::{DropAction, SelectMode, TextRange};
pub use tasks::{RequestError, ViewTask};
pub use text::search::{Direction, Search, SearchError, SearchOptions};
pub use text::{Boundary, Movement, Position};
pub use typeset::{Typeset, TypesetError};
pub use view::{CompositionState, SelectionGeometry, ViewState};

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::Arc;

pub use eoc_doc as doc;
pub use eoc_export as export;
pub use eoc_io::{
    ChartDetail, CheckProgress, CleanAction, CleanChange, Conformance, Conversion,
    ConversionDifference, ConversionEffect, ConversionSubject, DocumentApp, DocumentContent,
    DocumentDependency, DocumentDependencyKind, DocumentOmission, DocumentPart, DocumentRange,
    DocumentRangeOptions, DocumentSelection, Encryption, Error as FileError, ExternalGrant,
    ExternalKind, ExternalLink, ExternalNotice, FileFormat, FontEntry, ImportFormat, Input,
    LoadBatch, LoadProgress, MacroFreeCopy, MergeData, NotePages, OdfVersion, PartInfo, Probe,
    Progress, Repair, RepairedCopy, SectionPages, SheetDependency, SheetDependencyKind,
    SheetOmission, SheetRange, SheetRangeOptions, ShowConflict, ShowConflictKind, SignatureImpact,
    SlideDependency, SlideDependencyKind, SlideOmission, SlidePasteTarget, SlideRange,
    SlideRangeOptions, SplitCell, StreamPeaks, StreamPhase, StreamProgress, chart, clipboard,
    delimited, hold, math, probe, probe_file, repair_copy,
};
pub use eoc_model as model;
pub use eoc_render as render;
pub use eoc_show as show;
pub use eoc_table as table;
pub use files::{SavePlan, SaveTarget, WorkbookSaveError};
pub use handshake::{Handshake, NegotiationError};
use model::memory::{Account, Ledger};
use model::{Document, DocumentId, Model, ModelError, ObjectId, Snapshot};
pub use render::Layout;
use render::{DevicePoint, DisplayList, Draw, FrameKey, RenderError, Target, Viewport};

pub struct Source<'a> {
    pub file: &'a File,
    pub credential: Option<&'a [u8]>,
}

struct OpenDocument<'a> {
    document: Arc<Document>,
    source: Option<Source<'a>>,
    bound: Option<storage::Bound>,
    package: Option<Arc<eoc_io::Package>>,
    word_chart: Option<Box<eoc_io::chart::WordChart>>,
    account: Account,
    file: file_state::FileRecord,
}

#[derive(Default)]
pub struct Session<'a> {
    documents: HashMap<DocumentId, OpenDocument<'a>>,
    closed: HashSet<DocumentId>,
    settling: HashMap<DocumentId, file_state::Settling>,
    clipboard: Option<(Snapshot, ObjectId)>,
    resources: u64,
    ledger: Ledger,
    scheduler: Option<model::tasks::Scheduler>,
    releases: memory::Releases,
}

pub struct View {
    document: DocumentId,
    layout: Layout,
    viewport: Option<Viewport>,
    selection: Selection,
    navigation: Vec<Selection>,
    typing: model::Typing,
    focused: bool,
    composition: Option<ime::Composition>,
    frame: Option<FrameKey>,
    request: u64,
}

impl View {
    pub fn document(&self) -> DocumentId {
        self.document
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn set_layout(&mut self, layout: Layout) {
        if self.layout != layout {
            self.layout = layout;
            self.frame = None;
        }
    }

    pub fn selection(&self) -> Option<ObjectId> {
        self.selection.active().map(EditTarget::object)
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn set_focused(&mut self, focused: bool) {
        if self.focused != focused {
            self.focused = focused;
            self.typing = model::Typing::default();
            if !focused {
                self.composition = None;
            }
            self.frame = None;
        }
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
        let account = self.ledger.document();
        self.attach(account, Document::new(model)?, source, None)
    }

    fn attach(
        &mut self,
        account: Account,
        document: Document,
        source: Option<Source<'a>>,
        package: Option<eoc_io::Package>,
    ) -> Result<DocumentId, ModelError> {
        let id = document.snapshot()?.version().document;
        document.set_account(&account)?;
        self.documents
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        self.documents.insert(
            id,
            OpenDocument {
                document: Arc::new(document),
                source,
                bound: None,
                package: package.map(Arc::new),
                word_chart: None,
                account,
                file: file_state::FileRecord::default(),
            },
        );
        Ok(id)
    }

    fn lookup(&self, id: DocumentId) -> Result<&OpenDocument<'_>, ModelError> {
        self.documents.get(&id).ok_or(ModelError::WrongDocument)
    }

    pub fn document(&self, id: DocumentId) -> Result<&Document, ModelError> {
        Ok(&self.lookup(id)?.document)
    }

    /// A handle for work that outlives this borrow. Closing the document does not revoke it.
    pub fn shared_document(&self, id: DocumentId) -> Result<Arc<Document>, ModelError> {
        Ok(Arc::clone(&self.lookup(id)?.document))
    }

    pub fn insert_comment(
        &self,
        expected: model::Version,
        comment: model::Comment,
    ) -> Result<Snapshot, ModelError> {
        use model::CommentTarget;

        let opened = self.lookup(expected.document)?;
        if let Some(package) = &opened.package {
            let app = match &comment.target {
                CommentTarget::Text { .. } => DocumentApp::Doc,
                CommentTarget::Cell(_) => DocumentApp::Table,
                CommentTarget::Slide { .. } => DocumentApp::Show,
            };
            if package.input().app() != app {
                return Err(ModelError::InvalidLocation);
            }
        }
        opened
            .document
            .edit(expected, |tx| tx.insert_comment(comment).map(drop))
    }

    pub fn source(&self, id: DocumentId) -> Result<Option<&Source<'_>>, ModelError> {
        Ok(self.lookup(id)?.source.as_ref())
    }

    /// Close a document. The result of a save that is still running is settled as before.
    pub fn close(&mut self, id: DocumentId) -> Result<(), ModelError> {
        self.closed
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        self.settling
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        let settling = self.unsettled(id)?;
        let closed = self
            .documents
            .remove(&id)
            .ok_or(ModelError::WrongDocument)?;
        self.closed.insert(id);
        if let Some(settling) = settling {
            self.settling.insert(id, settling);
        }
        self.release(id, closed);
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
            viewport: None,
            navigation: Vec::new(),
            selection: Selection::Targets {
                fixed: Vec::new(),
                range: Vec::new(),
            },
            focused: false,
            typing: model::Typing::default(),
            composition: None,
            frame: None,
            request: 0,
        })
    }

    pub fn select(&self, view: &mut View, selection: Option<ObjectId>) -> Result<(), ModelError> {
        let snapshot = self.document(view.document)?.snapshot()?;
        let targets: Vec<_> = selection.into_iter().map(EditTarget::Object).collect();
        self.select_targets(view, snapshot.version(), &targets)
    }

    fn checked_snapshot(&self, expected: model::Version) -> Result<Snapshot, ModelError> {
        self.document(expected.document)?.checked_snapshot(expected)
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

    pub fn frame(
        &self,
        view: &mut View,
        viewport: Viewport,
        draws: &[Draw],
    ) -> Result<DisplayList, RenderError> {
        self.frame_with_fonts(view, viewport, draws, &mut text::Fonts::default())
    }

    pub fn frame_with_fonts(
        &self,
        view: &mut View,
        viewport: Viewport,
        draws: &[Draw],
        fonts: &mut text::Fonts,
    ) -> Result<DisplayList, RenderError> {
        let bound = self.bind_view(view)?;
        let list = self.work(view.document, || {
            DisplayList::with_fonts(
                bound.snapshot(),
                bound.resources,
                bound.layout,
                viewport,
                draws,
                fonts,
            )
        })?;
        view.frame = Some(list.key());
        Ok(list)
    }

    pub fn check_frame(&self, view: &View, key: FrameKey) -> Result<(), RenderError> {
        let current = self.document(view.document)?.snapshot()?;
        if view.frame != Some(key)
            || current.version() != key.version
            || view.layout != key.layout
            || self.resources != key.resources
        {
            return Err(RenderError::StaleFrame);
        }
        Ok(())
    }

    pub fn hit_test(
        &self,
        view: &View,
        frame: &DisplayList,
        point: DevicePoint,
    ) -> Result<Option<Target>, RenderError> {
        self.check_frame(view, frame.key())?;
        frame.hit(point)
    }

    pub fn is_current(&self, view: &View, bound: &BoundSnapshot) -> Result<bool, ModelError> {
        let current = self.document(view.document)?.snapshot()?;
        Ok(current.version() == bound.snapshot.version()
            && self.resources == bound.resources
            && view.layout == bound.layout)
    }
}
