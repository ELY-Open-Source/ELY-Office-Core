use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use eoc_io::recovery::{RecoveryContent, RecoverySecret, Vault};

use super::blocks::{ENTRY, Index, PackWriter, RAW_LIMIT, WRITE_BUFFER, numbered, split};
use super::format::{self, BlockId, CursorRange, Manifest, SaveIntent, Saves, Table};
use super::retention::{self, Limits, Retention};
use super::transfer::{Block, Received};
use super::{
    BRANCH, Branch, BranchId, Error, Fault, OWNER, Origin, PACKS, POINT, POINTS, PointRef, READERS,
    SAVES, Store, Unavailable, close_branch, files, remove_closed, try_lock,
};
use crate::model::memory::{Category, Charge, Priority, Scope};
use crate::model::tasks::{self, Scheduler, TaskSpec};
use crate::model::{DocumentId, ModelError, Snapshot, Version};
use crate::show::session::Checkpoint;
use crate::storage::{CommitError, Held, OperationId, Receipt, Resolution, Write, durable};
use crate::tasks::{disk, on_disk, within};
use crate::{
    Autosave, EditTarget, Engine, EngineError, Queue, Running, Session, Task, TaskError, View,
    WriteProgress,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Create,
    Blocks,
    Point,
    Saves,
    Retain,
    Close,
}

/// When the request for one point arose, on the caller's monotonic clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Schedule {
    /// The oldest edit that no save and no valid point covers.
    pub first_edit_ms: u64,
    pub due_ms: u64,
    pub queued_ms: u64,
}

impl Schedule {
    /// The times the scheduler already keeps for the request it started.
    pub fn of(running: &Running) -> Self {
        let due_ms = running.request.deadline_ms;
        Self {
            first_edit_ms: due_ms.saturating_sub(Autosave::RECOVERY_INTERVAL_MS),
            due_ms,
            queued_ms: running.requested_at_ms,
        }
    }
}

/// Supplied by the caller. None of these may call the log, which is locked while it writes.
#[derive(Clone, Copy)]
pub struct Hooks<'a> {
    /// The clock of `Schedule`.
    pub monotonic_ms: &'a dyn Fn() -> u64,
    /// Milliseconds since the Unix epoch, shown to the user and used for retention.
    pub wall_ms: &'a dyn Fn() -> u64,
    /// Bytes of the document examined so far. The point is durable only when `write` returns.
    pub progress: &'a dyn Fn(WriteProgress),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PointKind {
    /// The first point of a branch, which writes the independent base data.
    Base,
    Increment,
}

/// Proof that one point is complete on disk, with the measurements of section 9.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Written {
    pub point: PointRef,
    pub version: Version,
    pub kind: PointKind,
    pub schedule: Schedule,
    pub started_ms: u64,
    pub durable_ms: u64,
    /// Bytes this point added, including its manifest.
    pub new_bytes: u64,
    pub new_blocks: usize,
    pub reused_blocks: usize,
    /// Largest size of the branch while this point was written.
    pub peak_bytes: u64,
    pub stored_bytes: u64,
    /// False when the platform offers no flush for directory entries.
    pub names_synced: bool,
    pub retention: Retention,
}

impl Written {
    pub fn lateness_ms(&self) -> u64 {
        self.durable_ms.saturating_sub(self.schedule.due_ms)
    }

    pub fn exposure_ms(&self) -> u64 {
        self.durable_ms.saturating_sub(self.schedule.first_edit_ms)
    }
}

pub(super) enum Content {
    Own(Box<RecoveryContent>),
    Received(Received),
}

/// Where the blocks of one stream come from.
enum Piece<'a> {
    /// It is the same as in the last point.
    Same,
    Raw(&'a [u8]),
    Blocks(&'a [u8], &'a [Block]),
}

impl Piece<'_> {
    fn len(&self) -> u64 {
        match self {
            Self::Same => 0,
            Self::Raw(bytes) => bytes.len() as u64,
            Self::Blocks(_, blocks) => blocks.iter().map(Block::len).sum(),
        }
    }
}

impl Content {
    fn pieces(&self, last: Option<&Last>) -> Result<Vec<(String, Piece<'_>)>, Error> {
        match self {
            Self::Own(content) => {
                let earlier = last.and_then(|last| last.content.as_deref()?.own());
                Ok(content
                    .streams()?
                    .into_iter()
                    .map(|stream| {
                        let same = earlier.is_some_and(|e| content.shares(e, &stream.name));
                        let piece = if same {
                            Piece::Same
                        } else {
                            Piece::Raw(stream.bytes)
                        };
                        (stream.name, piece)
                    })
                    .collect())
            }
            Self::Received(received) => {
                if let Some(base) = received.base
                    && last.is_none_or(|last| last.sequence != base)
                {
                    return Err(Fault::Missing.into());
                }
                Ok(received
                    .streams
                    .iter()
                    .map(|(name, blocks)| {
                        let piece = blocks
                            .as_deref()
                            .map_or(Piece::Same, |blocks| Piece::Blocks(&received.data, blocks));
                        (name.clone(), piece)
                    })
                    .collect())
            }
        }
    }

    pub(super) fn own(&self) -> Option<&RecoveryContent> {
        match self {
            Self::Own(content) => Some(content),
            Self::Received(_) => None,
        }
    }

    fn converted(&self) -> bool {
        match self {
            Self::Own(content) => !content.conversion().is_empty(),
            Self::Received(received) => received.converted,
        }
    }

    /// The bytes of one stream, if this process has them.
    fn bytes(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(content) = self.own() else {
            return Ok(None);
        };
        let found = content.streams()?.into_iter().find(|s| s.name == name);
        Ok(found.map(|stream| stream.bytes.to_vec()))
    }
}

/// One version ready to be written, detached from the session that produced it.
pub struct Capture {
    /// `None` when it was captured for whichever log its document has in the host.
    pub(super) branch: Option<BranchId>,
    pub(super) version: Version,
    pub(super) saved_revision: u64,
    pub(super) had_history: bool,
    pub(super) typing: bool,
    pub(super) content: Arc<Content>,
    pub(super) objects: u32,
    pub(super) cursor: Vec<CursorRange>,
    pub(super) show: Vec<u8>,
}

impl Capture {
    /// Keep the progress of a running show with this version. It holds no document text.
    pub fn with_show(mut self, show: &Checkpoint) -> Self {
        self.show = show.encode();
        self
    }

    pub fn version(&self) -> Version {
        self.version
    }
}

struct Disk {
    room: Charge,
    _owner: Held,
    vault: Vault,
    index: Index,
}

struct Last {
    sequence: u64,
    version: Version,
    streams: HashMap<String, Vec<BlockId>>,
    /// Kept only for comparing content of this process. What another one sent is on disk now.
    content: Option<Arc<Content>>,
}

struct State {
    disk: Option<Disk>,
    next: u64,
    points: Vec<(u64, u64)>,
    last: Option<Last>,
    saves: Saves,
    closed: bool,
}

/// Writes the recovery points of one open document. Nothing is created before the first point.
pub struct RecoveryLog {
    store: Store,
    document: DocumentId,
    branch: BranchId,
    app: crate::DocumentApp,
    origin: Option<Origin>,
    parent: Option<PointRef>,
    limits: Limits,
    secret: RecoverySecret,
    scope: Scope,
    scheduler: Option<Scheduler>,
    closing: AtomicBool,
    state: Mutex<State>,
}

fn at(step: Step) -> impl Fn(io::Error) -> Error {
    move |error| {
        eprintln!("stage=recovery step={step:?} code={error:?}");
        Error::Io {
            step,
            kind: error.kind(),
        }
    }
}

fn disk_step<T>(
    step: &impl Fn(io::Error) -> Error,
    work: impl FnOnce() -> io::Result<T>,
) -> Result<T, Error> {
    disk(work).map_err(step)
}

fn cursor(
    session: &Session<'_>,
    view: &View,
    snapshot: &Snapshot,
) -> Result<Vec<CursorRange>, ModelError> {
    let order = snapshot.model().order();
    let locate = |target: EditTarget, text| {
        let index = order.iter().position(|&id| id == target.object());
        index
            .and_then(|index| u32::try_from(index).ok())
            .map(|object| CursorRange {
                object,
                cell: match target {
                    EditTarget::Cell(at) => Some((at.row, at.column)),
                    EditTarget::Object(_) => None,
                },
                text,
            })
    };
    let ranges = session.text_ranges(view)?;
    let found: Option<Vec<_>> = if ranges.is_empty() {
        view.selected_targets()
            .into_iter()
            .map(|target| locate(target, None))
            .collect()
    } else {
        ranges
            .into_iter()
            .map(|r| locate(r.target, Some((r.anchor.utf8 as u64, r.focus.utf8 as u64))))
            .collect()
    };
    Ok(found.unwrap_or_default())
}

impl Engine {
    /// Write one point in a task that goes on without its handle and after its document is closed.
    /// The clocks are those of `Hooks`. Task progress counts document bytes.
    pub fn write_recovery(
        &self,
        queue: Queue,
        log: Arc<RecoveryLog>,
        capture: Capture,
        schedule: Schedule,
        (monotonic_ms, wall_ms): (
            impl Fn() -> u64 + Send + 'static,
            impl Fn() -> u64 + Send + 'static,
        ),
    ) -> Result<Task<Written, Error>, EngineError> {
        let spec = TaskSpec::new(queue).document(log.document).detached();
        self.start(spec, move |context| {
            let hooks = Hooks {
                monotonic_ms: &monotonic_ms,
                wall_ms: &wall_ms,
                progress: &|done| context.progress(done.written, Some(done.total)),
            };
            log.write(&capture, schedule, hooks, context.cancel_flag())
                .map_err(|error| match error {
                    Error::Cancelled => TaskError::Cancelled,
                    error => TaskError::Failed(error),
                })
        })
    }
}

impl Session<'_> {
    /// Open the recovery branch of a document. Pass `parent` for a document that was itself recovered.
    pub fn start_recovery(
        &self,
        id: DocumentId,
        store: &Store,
        origin: Option<Origin>,
        parent: Option<PointRef>,
        limits: Limits,
    ) -> Result<RecoveryLog, Error> {
        let package = self.package(id)?;
        RecoveryLog::new(
            store,
            (id, package.input().app()),
            (origin, parent),
            limits,
            package.recovery_secret(),
            self.lookup(id)?.account.scope(Priority::Essential),
            self.scheduler().cloned(),
        )
    }

    /// `None` when a save already holds this content.
    pub fn capture_recovery(
        &self,
        log: &RecoveryLog,
        snapshot: &Snapshot,
        view: Option<&View>,
    ) -> Result<Option<Capture>, Error> {
        if snapshot.version().document != log.document {
            return Err(Error::WrongDocument);
        }
        let earlier = log.earlier()?;
        let earlier = earlier.as_deref().and_then(Content::own);
        self.capture(Some(log.branch), snapshot, view, earlier)
    }

    pub(super) fn capture(
        &self,
        branch: Option<BranchId>,
        snapshot: &Snapshot,
        view: Option<&View>,
        earlier: Option<&RecoveryContent>,
    ) -> Result<Option<Capture>, Error> {
        self.on_slot(Some(snapshot.version().document), || {
            self.capture_on_slot(branch, snapshot, view, earlier)
        })?
    }

    fn capture_on_slot(
        &self,
        branch: Option<BranchId>,
        snapshot: &Snapshot,
        view: Option<&View>,
        earlier: Option<&RecoveryContent>,
    ) -> Result<Option<Capture>, Error> {
        let version = snapshot.version();
        let id = version.document;
        if view.is_some_and(|view| view.document() != id) {
            return Err(Error::WrongDocument);
        }
        let document = self.document(id)?;
        match document.needs_write(snapshot) {
            Ok(true) => {}
            Ok(false)
            | Err(ModelError::StaleRevision { .. } | ModelError::StaleCalculation { .. }) => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        }
        let package = self.package(id)?;
        let content = self.commit(id, || package.capture_recovery(snapshot, earlier))?;
        let current = document.snapshot()?.version() == version;
        let (cursor, had_history) = if current {
            let cursor = view
                .map(|view| cursor(self, view, snapshot))
                .transpose()?
                .unwrap_or_default();
            (
                cursor,
                document.can_undo(version)? || document.can_redo(version)?,
            )
        } else {
            (Vec::new(), version.revision > 0)
        };
        Ok(Some(Capture {
            branch,
            version,
            saved_revision: document.saved_revision()?,
            had_history,
            typing: !self.file_state(id)?.inputs.is_empty(),
            content: Arc::new(Content::Own(Box::new(content))),
            objects: u32::try_from(snapshot.model().order().len())
                .map_err(|_| Error::InternalError)?,
            cursor,
            show: Vec::new(),
        }))
    }

    /// End the branch of a document whose content is in its file. Refused while anything is unsaved.
    pub fn finish_recovery(&self, log: &RecoveryLog) -> Result<(), Error> {
        let document = self.document(log.document)?;
        let revision = document.snapshot()?.version().revision;
        log.finish(revision, document.is_modified()?)
    }
}

fn age(version: Version) -> (u64, u64, u64) {
    (version.revision, version.calculation, version.external)
}

struct Stored {
    room: Charge,
    blocks: Vec<BlockId>,
    streams: HashMap<String, Vec<BlockId>>,
    table: Vec<(String, Vec<u32>)>,
    pack: Option<PackWriter>,
    new_blocks: usize,
    reused_blocks: usize,
}

impl RecoveryLog {
    fn new(
        store: &Store,
        (document, app): (DocumentId, crate::DocumentApp),
        (origin, parent): (Option<Origin>, Option<PointRef>),
        limits: Limits,
        secret: RecoverySecret,
        scope: Scope,
        scheduler: Option<Scheduler>,
    ) -> Result<Self, Error> {
        Ok(Self {
            store: store.clone(),
            document,
            branch: BranchId::new()?,
            app,
            origin,
            parent,
            limits,
            secret,
            scope,
            scheduler,
            closing: AtomicBool::new(false),
            state: Mutex::new(State {
                disk: None,
                next: 1,
                points: Vec::new(),
                last: None,
                saves: Saves::default(),
                closed: false,
            }),
        })
    }

    /// Open the branch of a document that lives in another process. `secret` protects its points,
    /// which are written on the slot of the caller.
    pub fn for_worker(
        store: &Store,
        document: (DocumentId, crate::DocumentApp),
        history: (Option<Origin>, Option<PointRef>),
        limits: Limits,
        secret: RecoverySecret,
        scope: Scope,
    ) -> Result<Self, Error> {
        Self::new(store, document, history, limits, secret, scope, None)
    }

    /// Take in what `Capture::encode` produced for this document.
    pub fn receive(&self, data: Vec<u8>) -> Result<Capture, Error> {
        let (capture, protected) = Capture::decode(data, self.document, &self.scope)?;
        if protected && !self.secret.is_protected() {
            // Without the document's credential this content would reach the disk in the clear.
            return Err(Error::Unavailable(Unavailable::Protection));
        }
        Ok(capture)
    }

    /// End the branch of a document whose content is in its file.
    pub fn finish(&self, revision: u64, modified: bool) -> Result<(), Error> {
        self.end(
            |state| {
                if modified || !state.saves.open.is_empty() {
                    Err(Error::Unsaved { revision })
                } else {
                    Ok(())
                }
            },
            true,
        )
    }

    pub fn branch(&self) -> BranchId {
        self.branch
    }

    pub fn document(&self) -> DocumentId {
        self.document
    }

    pub fn parent(&self) -> Option<PointRef> {
        self.parent
    }

    // A write keeps this lock while it waits for the disk, so waiting here gives up the slot.
    fn state(&self) -> Result<MutexGuard<'_, State>, Error> {
        let state = tasks::lock(&self.state)
            .map_err(ModelError::from)?
            .map_err(|_| Error::InternalError)?;
        if state.closed {
            return Err(Error::Closed);
        }
        Ok(state)
    }

    fn earlier(&self) -> Result<Option<Arc<Content>>, Error> {
        Ok(self.state()?.last.as_ref().and_then(|l| l.content.clone()))
    }

    /// The last version that is complete on disk.
    pub fn last_point(&self) -> Result<Option<(PointRef, Version)>, Error> {
        Ok(self.state()?.last.as_ref().map(|last| {
            let point = PointRef {
                branch: self.branch,
                sequence: last.sequence,
            };
            (point, last.version)
        }))
    }

    fn directory(&self) -> PathBuf {
        self.store.directory(self.branch)
    }

    fn check(&self, cancel: &AtomicBool) -> Result<(), Error> {
        if self.closing.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        Ok(tasks::checkpoint()?)
    }

    fn create(&self, saves: &Saves, wall_ms: u64) -> Result<Disk, Error> {
        let (vault, wrap) = self.secret.create()?;
        let header = Branch {
            id: self.branch,
            created_ms: wall_ms,
            app: self.app,
            origin: self.origin.clone(),
            parent: self.parent,
            protected: wrap.is_some(),
        };
        let header = format::encode_branch(&header, wrap.as_ref());
        on_disk(|| self.create_files(saves, &header, vault))?
    }

    fn create_files(&self, saves: &Saves, header: &[u8], vault: Vault) -> Result<Disk, Error> {
        let step = at(Step::Create);
        let directory = self.directory();
        if !directory.try_exists().map_err(&step)? {
            files::create_directory(&directory).map_err(&step)?;
        }
        let owner = try_lock(&directory.join(OWNER))
            .map_err(&step)?
            .ok_or(Error::InUse)?;
        drop(try_lock(&directory.join(READERS)).map_err(&step)?);
        for part in [POINTS, PACKS] {
            let path = directory.join(part);
            if !path.try_exists().map_err(&step)? {
                files::create_directory(&path).map_err(&step)?;
            }
        }
        if *saves != Saves::default() {
            files::replace(&directory.join(SAVES), &saves.encode()).map_err(&step)?;
        }
        files::replace(&directory.join(BRANCH), header).map_err(&step)?;
        durable::directory(&self.store.root).map_err(&step)?;
        Ok(Disk {
            room: self.scope.record(Category::TemporaryDisk, 0),
            _owner: owner,
            vault,
            index: Index::default(),
        })
    }

    fn store_blocks(
        &self,
        disk: &Disk,
        last: Option<&Last>,
        capture: &Capture,
        progress: &dyn Fn(WriteProgress),
        cancel: &AtomicBool,
    ) -> Result<Stored, Error> {
        let mut out = Stored {
            room: self.scope.record(Category::TemporaryDisk, 0),
            blocks: Vec::new(),
            streams: HashMap::new(),
            table: Vec::new(),
            pack: None,
            new_blocks: 0,
            reused_blocks: 0,
        };
        let result = self.fill(disk, last, capture, (progress, cancel), &mut out);
        if let Err(error) = result {
            if let Some(pack) = out.pack
                && let Err(cleanup) = pack.discard()
            {
                eprintln!("stage=recovery_discard code={cleanup:?}");
            }
            return Err(error);
        }
        Ok(out)
    }

    fn fill(
        &self,
        disk: &Disk,
        last: Option<&Last>,
        capture: &Capture,
        (progress, cancel): (&dyn Fn(WriteProgress), &AtomicBool),
        out: &mut Stored,
    ) -> Result<(), Error> {
        let packs = self.directory().join(PACKS);
        let mut fresh = HashSet::new();
        let streams = capture.content.pieces(last)?;
        let total = streams.iter().map(|(_, piece)| piece.len()).sum();
        let mut written = 0;
        let (clear, _) = RecoverySecret::none().create()?;
        progress(WriteProgress { written, total });
        for (name, piece) in streams {
            self.check(cancel)?;
            let before = last.and_then(|last| last.streams.get(&name));
            let size = piece.len();
            let mut ids = Vec::new();
            let mut named = 0;
            let mut keep = |raw: &[u8], ready: Option<&[u8]>, ids: &mut Vec<BlockId>| {
                self.check(cancel)?;
                let id = disk.vault.name(raw);
                if disk.index.contains(&id) || !fresh.insert(id) {
                    out.reused_blocks += 1;
                } else {
                    // Only a protected document needs another form than the one it travelled in.
                    match ready.filter(|_| !self.secret.is_protected()) {
                        Some(sealed) => self.append(disk, &packs, (id, sealed), out)?,
                        None => {
                            let sealed = disk.vault.seal(&id, raw)?;
                            self.append(disk, &packs, (id, &sealed), out)?;
                        }
                    }
                }
                ids.push(id);
                Ok::<_, Error>(())
            };
            match piece {
                Piece::Raw(bytes) => {
                    for raw in split(bytes) {
                        keep(raw, None, &mut ids)?;
                    }
                }
                Piece::Blocks(data, blocks) => {
                    for block in blocks {
                        match block {
                            Block::New(range) => {
                                let sealed = &data[range.clone()];
                                let raw = clear.unseal(&[], sealed, RAW_LIMIT)?;
                                keep(&raw, Some(sealed), &mut ids)?;
                            }
                            Block::Known(place) => {
                                let id = before.and_then(|ids| ids.get(*place));
                                let id = id.filter(|id| disk.index.contains(id));
                                ids.push(*id.ok_or(Fault::Missing)?);
                                named += 1;
                            }
                        }
                    }
                }
                Piece::Same => match before {
                    Some(same) if same.iter().all(|id| disk.index.contains(id)) => {
                        ids.clone_from(same);
                        named = ids.len();
                    }
                    // Its blocks are gone from disk, so it is written again.
                    _ => {
                        let lost = capture.content.bytes(&name)?.ok_or(Fault::Missing)?;
                        for raw in split(&lost) {
                            keep(raw, None, &mut ids)?;
                        }
                    }
                },
            }
            out.reused_blocks += named;
            out.streams.insert(name, ids);
            written += size;
            progress(WriteProgress { written, total });
        }
        let mut positions = HashMap::new();
        let mut table: Vec<_> = out.streams.iter().collect();
        table.sort_unstable_by_key(|&(name, _)| name);
        for (name, ids) in table {
            let mut places = Vec::with_capacity(ids.len());
            for id in ids {
                let next = u32::try_from(out.blocks.len()).map_err(|_| Error::InternalError)?;
                let place = *positions.entry(*id).or_insert_with(|| {
                    out.blocks.push(*id);
                    next
                });
                places.push(place);
            }
            out.table.push((name.clone(), places));
        }
        Ok(())
    }

    fn append(
        &self,
        disk: &Disk,
        packs: &Path,
        (id, sealed): (BlockId, &[u8]),
        out: &mut Stored,
    ) -> Result<(), Error> {
        let step = at(Step::Blocks);
        let size = (sealed.len() + ENTRY) as u64;
        out.room
            .merge(self.scope.reserve(Category::TemporaryDisk, size)?);
        let pack = match &mut out.pack {
            Some(pack) => pack,
            None => out
                .pack
                .insert(PackWriter::create(packs, disk.index.next_pack()).map_err(&step)?),
        };
        pack.append(id, sealed).map_err(&step)?;
        out.new_blocks += 1;
        if let Some(limit) = self.limits.bytes
            && pack.len > limit
        {
            return Err(Error::Capacity {
                needed: pack.len,
                limit,
            });
        }
        Ok(())
    }

    /// Write one point. Closing or cancelling works until the finished manifest gets its name.
    pub fn write(
        &self,
        capture: &Capture,
        schedule: Schedule,
        hooks: Hooks<'_>,
        cancel: &AtomicBool,
    ) -> Result<Written, Error> {
        within(self.scheduler.as_ref(), Some(self.document), || {
            self.write_on_slot(capture, schedule, hooks, cancel)
        })?
    }

    fn write_on_slot(
        &self,
        capture: &Capture,
        schedule: Schedule,
        hooks: Hooks<'_>,
        cancel: &AtomicBool,
    ) -> Result<Written, Error> {
        if capture.version.document != self.document
            || capture.branch.is_some_and(|branch| branch != self.branch)
        {
            return Err(Error::WrongDocument);
        }
        let mut state = self.state()?;
        self.check(cancel)?;
        if let Some(last) = &state.last
            && age(last.version) >= age(capture.version)
        {
            return Err(Error::Superseded {
                revision: last.version.revision,
            });
        }
        let _buffers = self.scope.reserve(Category::Scratch, WRITE_BUFFER)?;
        let started_ms = (hooks.monotonic_ms)();
        let wall_ms = (hooks.wall_ms)();
        let state = &mut *state;
        let kind = if state.last.is_some() {
            PointKind::Increment
        } else {
            PointKind::Base
        };
        let disk = match &mut state.disk {
            Some(disk) => disk,
            None => state.disk.insert(self.create(&state.saves, wall_ms)?),
        };
        let directory = self.directory();
        let packs = directory.join(PACKS);
        on_disk(|| disk.index.drop_missing(&packs))?;
        let mut stored =
            self.store_blocks(disk, state.last.as_ref(), capture, hooks.progress, cancel)?;
        let mut new_bytes = stored.pack.as_ref().map_or(0, |pack| pack.len);

        let manifest = Manifest {
            sequence: state.next,
            created_ms: wall_ms,
            revision: capture.version.revision,
            calculation: capture.version.calculation,
            saved_revision: capture.saved_revision,
            had_history: capture.had_history,
            converted: capture.content.converted(),
            typing: capture.typing,
            blocks: std::mem::take(&mut stored.blocks),
        };
        let table = Table {
            objects: capture.objects,
            cursor: capture.cursor.clone(),
            show: capture.show.clone(),
            streams: std::mem::take(&mut stored.table),
        };
        let finished = disk
            .vault
            .seal(&manifest.context(), &table.encode())
            .map_err(Error::from)
            .map(|sealed| manifest.encode(&sealed))
            .and_then(|encoded| {
                if let Some(limit) = self.limits.bytes {
                    let needed =
                        disk.index.bytes_for(&manifest.blocks) + new_bytes + encoded.len() as u64;
                    if needed > limit {
                        return Err(Error::Capacity { needed, limit });
                    }
                }
                self.check(cancel)?;
                Ok(encoded)
            });
        let encoded = match finished {
            Ok(encoded) => encoded,
            Err(error) => {
                if let Some(pack) = stored.pack {
                    pack.discard().map_err(at(Step::Blocks))?;
                }
                return Err(error);
            }
        };
        if let Some(pack) = stored.pack {
            pack.publish(&mut disk.index).map_err(at(Step::Blocks))?;
        }
        disk.room.merge(stored.room);
        new_bytes += encoded.len() as u64;
        let step = at(Step::Point);
        let path = directory
            .join(POINTS)
            .join(format!("{:016x}.{POINT}", manifest.sequence));
        let temporary = path.with_extension("tmp");
        disk_step(&step, || files::stage(&temporary, &encoded))?;
        let mut tried = false;
        let named = tasks::commit(|| {
            self.check(cancel)?;
            tried = true;
            disk_step(&step, || files::publish(&temporary, &path))
        });
        let names_synced = match named {
            Ok(names_synced) => names_synced,
            Err(error) => {
                if !tried {
                    disk_step(&step, || files::remove(&temporary))?;
                }
                return Err(error);
            }
        };
        let durable_ms = (hooks.monotonic_ms)();

        let sequence = manifest.sequence;
        state.next += 1;
        state.points.push((sequence, wall_ms));
        state.last = Some(Last {
            sequence,
            version: capture.version,
            streams: stored.streams,
            content: (capture.content.own().is_some()).then(|| Arc::clone(&capture.content)),
        });
        let (peak_bytes, retention, manifests) = on_disk(|| {
            if kind == PointKind::Base {
                self.retire_parent();
            }
            let manifests = manifest_bytes(&directory).unwrap_or_default();
            let peak_bytes = disk.index.bytes() + manifests;
            let retention = self.retain(disk, &mut state.points, wall_ms, sequence, peak_bytes);
            let left = if retention.removed_points > 0 {
                manifest_bytes(&directory).unwrap_or_default()
            } else {
                manifests
            };
            (peak_bytes, retention, left)
        })?;
        let stored_bytes = disk.index.bytes() + manifests;
        disk.room.adjust(stored_bytes);
        let written = Written {
            point: PointRef {
                branch: self.branch,
                sequence,
            },
            version: capture.version,
            kind,
            schedule,
            started_ms,
            durable_ms,
            new_bytes,
            new_blocks: stored.new_blocks,
            reused_blocks: stored.reused_blocks,
            peak_bytes,
            stored_bytes,
            names_synced,
            retention,
        };
        eprintln!(
            "stage=recovery_point branch={} sequence={sequence} kind={kind:?} revision={} due={} queued={} started={started_ms} durable={durable_ms} bytes={new_bytes} blocks={} reused={} stored={}",
            self.branch,
            capture.version.revision,
            schedule.due_ms,
            schedule.queued_ms,
            written.new_blocks,
            written.reused_blocks,
            written.stored_bytes
        );
        Ok(written)
    }

    // A point is already durable here, so a failure to tidy up is reported but does not undo it.
    fn retain(
        &self,
        disk: &mut Disk,
        points: &mut Vec<(u64, u64)>,
        wall_ms: u64,
        keep: u64,
        stored: u64,
    ) -> Retention {
        let due = points.len() > self.limits.points.max(1)
            || self.limits.bytes.is_some_and(|limit| stored > limit)
            || points.iter().any(|&(sequence, created)| {
                sequence != keep && self.limits.expired(created, wall_ms)
            });
        if !due {
            return Retention::default();
        }
        let directory = self.directory();
        let result = retention::apply(&directory, &self.limits, wall_ms, keep).and_then(|done| {
            disk.index = Index::scan(&directory.join(PACKS))?;
            let left: HashSet<u64> = numbered(&directory.join(POINTS), POINT)?
                .into_iter()
                .collect();
            points.retain(|(sequence, _)| left.contains(sequence));
            Ok(done)
        });
        result.unwrap_or_else(|error| {
            eprintln!(
                "stage=recovery_retain branch={} code={error:?}",
                self.branch
            );
            Retention {
                failure: Some(error.kind()),
                ..Retention::default()
            }
        })
    }

    // The recovered copy now stands on its own, so the branch it came from is not offered again.
    fn retire_parent(&self) {
        let Some(parent) = self.parent else {
            return;
        };
        let directory = self.store.directory(parent.branch);
        let result = close_branch(&directory).and_then(|()| {
            if directory.try_exists()? {
                remove_closed(&directory)?;
            }
            Ok(())
        });
        if let Err(error) = result {
            eprintln!(
                "stage=recovery_retire branch={} code={error:?}",
                parent.branch
            );
        }
    }

    fn write_saves(&self, state: &State) -> Result<(), Error> {
        if state.disk.is_some() {
            files::replace(&self.directory().join(SAVES), &state.saves.encode())
                .map_err(at(Step::Saves))?;
        }
        Ok(())
    }

    /// Note a save before `Storage::commit`. False for a write that does not move the save point.
    pub fn begin_write(&self, write: &Write) -> Result<bool, Error> {
        if write.version().document != self.document {
            return Err(Error::WrongDocument);
        }
        let Some(intent) = SaveIntent::of(write) else {
            return Ok(false);
        };
        self.begin_save(intent).map(|()| true)
    }

    /// Settle a noted save with its commit result. This also works after the document was closed.
    pub fn finish_write(
        &self,
        operation: OperationId,
        result: &Result<Receipt, CommitError>,
    ) -> Result<(), Error> {
        let resolution = match result {
            Ok(_) => Resolution::Committed,
            Err(CommitError::CommitUnknown { .. } | CommitError::InternalError) => {
                Resolution::Unknown
            }
            Err(_) => Resolution::NotCommitted,
        };
        self.settle_save(operation, resolution)
    }

    pub fn begin_save(&self, intent: SaveIntent) -> Result<(), Error> {
        on_disk(|| self.note_save(intent))?
    }

    fn note_save(&self, intent: SaveIntent) -> Result<(), Error> {
        let mut state = self.state()?;
        state
            .saves
            .open
            .retain(|save| save.operation != intent.operation);
        state.saves.open.push(intent);
        let written = self.write_saves(&state);
        if written.is_err() {
            state.saves.open.pop();
        }
        written
    }

    pub fn settle_save(&self, operation: OperationId, result: Resolution) -> Result<(), Error> {
        on_disk(|| self.note_result(operation, result))?
    }

    fn note_result(&self, operation: OperationId, result: Resolution) -> Result<(), Error> {
        let mut state = self.state()?;
        let position = state
            .saves
            .open
            .iter()
            .position(|save| save.operation == operation)
            .ok_or(Error::UnknownSave)?;
        match result {
            Resolution::Unknown => return Ok(()),
            Resolution::NotCommitted => {
                state.saves.open.remove(position);
            }
            Resolution::Committed => {
                let save = state.saves.open.remove(position);
                state.saves.committed = Some(save);
            }
        }
        self.write_saves(&state)?;
        if result == Resolution::Committed && state.last.is_none() {
            // A file holds the recovered copy now, even though it has no point of its own yet.
            self.retire_parent();
        }
        Ok(())
    }

    fn end(&self, check: impl Fn(&State) -> Result<(), Error>, close: bool) -> Result<(), Error> {
        tasks::require_background()?;
        // Set before waiting for a slot, because the write to stop may hold the last one.
        self.closing.store(true, Ordering::Release);
        on_disk(|| self.end_on_slot(check, close)).unwrap_or_else(|error| {
            self.closing.store(false, Ordering::Release);
            Err(error.into())
        })
    }

    fn end_on_slot(
        &self,
        check: impl Fn(&State) -> Result<(), Error>,
        close: bool,
    ) -> Result<(), Error> {
        // Waits for a write that has reached its commit, and stops every earlier one.
        let mut state = self.state()?;
        if let Err(error) = check(&state) {
            self.closing.store(false, Ordering::Release);
            return Err(error);
        }
        let directory = self.directory();
        if close {
            let step = at(Step::Close);
            if state.disk.is_some() {
                close_branch(&directory).map_err(&step)?;
            }
            if let Some(parent) = self.parent {
                close_branch(&self.store.directory(parent.branch)).map_err(&step)?;
            }
        }
        state.closed = true;
        state.last = None;
        let had_disk = state.disk.take().is_some();
        drop(state);
        if close {
            if had_disk {
                remove_closed(&directory).map_err(at(Step::Close))?;
            }
            self.retire_parent();
        }
        Ok(())
    }

    /// Stop writing and keep the points for a later recovery.
    pub fn release(&self) -> Result<(), Error> {
        self.end(|_| Ok(()), false)
    }

    /// Give up the unsaved content on the user's explicit decision. It is not offered again.
    pub fn discard(&self) -> Result<(), Error> {
        self.end(|_| Ok(()), true)
    }
}

fn manifest_bytes(directory: &Path) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(directory.join(POINTS))? {
        total += entry?.metadata()?.len();
    }
    Ok(total)
}
