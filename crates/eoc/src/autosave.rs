use std::sync::atomic::{AtomicU64, Ordering};

use crate::file_state::{Access, FilePhase, FileState, SaveOutcome};
use crate::model::{ContentId, DocumentId, ModelError, Version};
use crate::{FileError, WorkbookSaveError};

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequestId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Recovery,
    Save,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub id: RequestId,
    pub task: Task,
    pub version: Version,
    pub content: ContentId,
    pub deadline_ms: u64,
    pub urgent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start(Request),
    Cancel(RequestId),
    /// Raise the running recovery task, if any, and prompt about unprotected edits.
    Escalate {
        request: Option<RequestId>,
        since: Written,
    },
}

/// A version and the caller's clock reading that belongs to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub version: Version,
    pub at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteProgress {
    pub written: u64,
    pub total: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Running {
    pub request: Request,
    pub requested_at_ms: u64,
    pub started_at_ms: Option<u64>,
    pub progress: Option<WriteProgress>,
    pub cancelling: bool,
}

/// Edits merged into the next recovery request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub version: Version,
    pub deadline_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseReason {
    ExternalChange,
    PermissionChange,
    FidelityRisk,
    CommitUnknown,
    Host,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryOutcome {
    Written,
    Failed(FileError),
    Unavailable,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Model(ModelError),
    InvalidTime,
    InvalidInterval,
    InvalidProgress,
    UnknownRequest,
    NotEligible(Access),
    Paused(PauseReason),
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub autosave: bool,
    pub paused: Option<PauseReason>,
    pub recovery_available: bool,
    pub last_recovery: Option<Written>,
    pub last_save: Option<Written>,
    pub unprotected_since: Option<Written>,
    pub overdue: bool,
    pub recovery: Option<Running>,
    pub save: Option<Running>,
    pub waiting: Option<Waiting>,
    pub recovery_failure: Option<FileError>,
    pub save_failure: Option<WorkbookSaveError>,
}

/// A version being written, and the first later edit it will not contain.
#[derive(Clone, Copy)]
struct Cut {
    revision: u64,
    content: ContentId,
    after: Option<Written>,
}

impl Cut {
    fn new(version: Version, content: ContentId) -> Self {
        Self {
            revision: version.revision,
            content,
            after: None,
        }
    }

    fn is(&self, version: Version, content: ContentId) -> bool {
        self.revision == version.revision && self.content == content
    }
}

#[derive(Clone, Copy)]
struct Latest {
    edit: Written,
    content: ContentId,
    edited: bool,
    can_save: bool,
}

#[derive(Default)]
struct Lane {
    since: Option<Written>,
    protected: Option<ContentId>,
    recovering: Option<Cut>,
    saving: Option<Cut>,
    running: Option<Running>,
    retry_at_ms: u64,
    /// The next one does not wait for its interval.
    hurried: bool,
}

impl Lane {
    fn note(&mut self, latest: &Latest) {
        if !latest.edited || self.protected == Some(latest.content) {
            self.since = None;
            for cut in [&mut self.recovering, &mut self.saving]
                .into_iter()
                .flatten()
            {
                cut.after = None;
            }
            return;
        }
        self.since.get_or_insert(latest.edit);
        for cut in [&mut self.recovering, &mut self.saving]
            .into_iter()
            .flatten()
        {
            if latest.content == cut.content {
                cut.after = None;
            } else if latest.edit.version.revision > cut.revision {
                cut.after.get_or_insert(latest.edit);
            }
        }
    }

    fn cover(&mut self, cut: Cut, latest: &Latest) {
        self.since = if !latest.edited || latest.content == cut.content {
            None
        } else {
            match (self.since, cut.after) {
                (Some(since), Some(after)) if after.at_ms > since.at_ms => Some(after),
                (Some(since), _) => Some(since),
                (None, _) => Some(latest.edit),
            }
        };
    }

    fn track_save(&mut self, version: Version, content: ContentId, latest: &Latest) {
        if self.saving.is_some_and(|cut| cut.is(version, content)) {
            return;
        }
        let mut cut = Cut::new(version, content);
        // The first later edit is unknown here, so the older time stands in for it.
        cut.after = self.since.filter(|_| latest.content != content);
        self.saving = Some(cut);
    }

    fn due(&self, interval: u64) -> Option<u64> {
        if self.running.is_some() {
            return None;
        }
        let since = self.since?;
        if self.hurried {
            return Some(since.at_ms);
        }
        Some(since.at_ms.saturating_add(interval).max(self.retry_at_ms))
    }

    fn start(
        &mut self,
        task: Task,
        latest: &Latest,
        interval: u64,
        now: u64,
        urgent: bool,
    ) -> Result<Option<Request>> {
        let Some(since) = self
            .since
            .filter(|_| self.due(interval).is_some_and(|t| t <= now))
        else {
            return Ok(None);
        };
        let id = NEXT_REQUEST
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| ModelError::IdExhausted)?;
        let request = Request {
            id: RequestId(id),
            task,
            version: latest.edit.version,
            content: latest.content,
            deadline_ms: since.at_ms.saturating_add(interval),
            urgent,
        };
        self.hurried = false;
        self.running = Some(Running {
            request,
            requested_at_ms: now,
            started_at_ms: None,
            progress: None,
            cancelling: false,
        });
        Ok(Some(request))
    }

    fn finish(&mut self, id: RequestId) -> Result<Running> {
        self.running
            .take_if(|r| r.request.id == id)
            .ok_or(Error::UnknownRequest)
    }
}

struct Original {
    interval_ms: u64,
    access: Access,
    paused: Option<PauseReason>,
}

/// Schedules recovery points and optional saves for one document on the caller's clock.
pub struct Autosave {
    now_ms: u64,
    latest: Latest,
    saved: Version,
    recovery: Lane,
    save: Lane,
    original: Option<Original>,
    recovery_available: bool,
    escalated: bool,
    last_recovery: Option<Written>,
    last_save: Option<Written>,
    recovery_failure: Option<FileError>,
    save_failure: Option<WorkbookSaveError>,
}

fn latest(state: &FileState, at_ms: u64) -> Latest {
    Latest {
        edit: Written {
            version: state.version,
            at_ms,
        },
        content: state.content,
        edited: state.edited,
        can_save: matches!(state.phase, FilePhase::Ready | FilePhase::Failed(_)),
    }
}

fn pause_reason(state: &FileState, access: Access) -> Option<PauseReason> {
    match state.phase {
        FilePhase::Conflict => Some(PauseReason::ExternalChange),
        FilePhase::CommitUnknown { .. } => Some(PauseReason::CommitUnknown),
        _ => (state.access != access).then_some(PauseReason::PermissionChange),
    }
}

fn failure_reason(error: &WorkbookSaveError) -> Option<PauseReason> {
    use std::io::ErrorKind;
    match error {
        WorkbookSaveError::RecalculateOrSaveAs(_) => Some(PauseReason::FidelityRisk),
        WorkbookSaveError::Failed(_) | WorkbookSaveError::Calculation(_) => None,
        WorkbookSaveError::File(error) => match error {
            FileError::SourceChanged => Some(PauseReason::ExternalChange),
            FileError::ReadOnly
            | FileError::NeedsNewFile
            | FileError::Io(ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem)
            | FileError::Model(ModelError::ReadOnly) => Some(PauseReason::PermissionChange),
            FileError::Unsupported
            | FileError::Unrepresentable
            | FileError::ConfirmationRequired
            | FileError::ProtectionRequired
            | FileError::InvalidShowComment
            | FileError::InvalidSlideIndex
            | FileError::ShowCommentConflict
            | FileError::ShowCommentLimit
            | FileError::Model(ModelError::Restricted { .. }) => Some(PauseReason::FidelityRisk),
            _ => None,
        },
    }
}

impl Autosave {
    pub const RECOVERY_INTERVAL_MS: u64 = 10_000;
    pub const ESCALATION_MS: u64 = 30_000;

    pub fn new(state: &FileState, now_ms: u64) -> Self {
        let latest = latest(state, now_ms);
        let mut output = Self {
            now_ms,
            latest,
            saved: state.saved,
            recovery: Lane::default(),
            save: Lane::default(),
            original: None,
            recovery_available: true,
            escalated: false,
            last_recovery: None,
            last_save: None,
            recovery_failure: None,
            save_failure: None,
        };
        output.recovery.note(&latest);
        output.save.note(&latest);
        output
    }

    /// The latest clock reading this schedule has seen.
    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub fn document(&self) -> DocumentId {
        self.latest.edit.version.document
    }

    fn advance(&mut self, now_ms: u64) -> Result<()> {
        if now_ms < self.now_ms {
            return Err(Error::InvalidTime);
        }
        self.now_ms = now_ms;
        Ok(())
    }

    fn check_document(&self, state: &FileState) -> Result<()> {
        if state.version.document != self.document() {
            return Err(ModelError::WrongDocument.into());
        }
        Ok(())
    }

    pub fn enable(&mut self, state: &FileState, interval_ms: u64) -> Result<()> {
        self.check_document(state)?;
        if interval_ms == 0 {
            return Err(Error::InvalidInterval);
        }
        if state.access != Access::Original {
            return Err(Error::NotEligible(state.access));
        }
        if let Some(reason) = pause_reason(state, state.access) {
            return Err(Error::Paused(reason));
        }
        self.original = Some(Original {
            interval_ms,
            access: state.access,
            paused: None,
        });
        Ok(())
    }

    pub fn disable(&mut self) {
        self.original = None;
    }

    /// Stop automatic saves at once. The next poll cancels one that is still running.
    pub fn pause(&mut self, reason: PauseReason) {
        if let Some(original) = &mut self.original
            && original.paused.is_none()
        {
            eprintln!("stage=autosave_pause reason={reason:?}");
            original.paused = Some(reason);
        }
    }

    pub fn resume(&mut self, state: &FileState) -> Result<()> {
        self.check_document(state)?;
        let Some(original) = &mut self.original else {
            return Err(Error::NotEligible(state.access));
        };
        if let Some(reason) = pause_reason(state, original.access) {
            return Err(Error::Paused(reason));
        }
        original.paused = None;
        self.save.retry_at_ms = 0;
        Ok(())
    }

    /// Makes the recovery point of work that no point holds yet due at the next poll.
    pub fn hasten_recovery(&mut self, hurried: bool) {
        self.recovery.hurried = hurried;
    }

    /// Request recovery points again after secure storage has returned.
    pub fn restore_recovery(&mut self) {
        self.recovery_available = true;
        self.recovery.retry_at_ms = 0;
    }

    fn observe(&mut self, state: &FileState) -> Result<()> {
        self.check_document(state)?;
        let previous = self.latest.edit;
        if state.version.revision < previous.version.revision {
            return Err(ModelError::StaleRevision {
                expected: state.version.revision,
                actual: previous.version.revision,
            }
            .into());
        }
        let changed = state.content != self.latest.content;
        self.latest = latest(state, if changed { self.now_ms } else { previous.at_ms });
        let latest = self.latest;
        // Loading batches move only the external number of the save point.
        let point = |v: Version| (v.revision, v.calculation);
        if point(state.saved) != point(self.saved) {
            self.last_save = Some(Written {
                version: state.saved,
                at_ms: self.now_ms,
            });
            self.save_failure = None;
            self.save.retry_at_ms = 0;
            if self
                .last_recovery
                .is_some_and(|p| p.version.revision <= state.saved.revision)
            {
                self.recovery.protected = None;
            }
            for lane in [&mut self.recovery, &mut self.save] {
                if let Some(cut) = lane
                    .saving
                    .take_if(|cut| cut.is(state.saved, state.saved_content))
                {
                    lane.cover(cut, &latest);
                }
            }
        }
        self.saved = state.saved;
        let own = self.save.running.map(|r| r.request);
        for lane in [&mut self.recovery, &mut self.save] {
            match state.phase {
                FilePhase::Saving { version, content }
                | FilePhase::CommitUnknown { version, content } => {
                    lane.track_save(version, content, &latest);
                }
                _ if own.is_some_and(|r| {
                    lane.saving.is_some_and(|cut| cut.is(r.version, r.content))
                }) => {}
                _ => lane.saving = None,
            }
            lane.note(&latest);
        }
        if let Some(access) = self.original.as_ref().map(|o| o.access)
            && let Some(reason) = pause_reason(state, access)
        {
            self.pause(reason);
        }
        Ok(())
    }

    fn save_interval(&self) -> Option<u64> {
        self.original
            .as_ref()
            .filter(|o| o.paused.is_none() && self.latest.can_save)
            .map(|o| o.interval_ms)
    }

    fn must_cancel_save(&self) -> bool {
        self.save.running.is_some_and(|r| !r.cancelling)
            && self.original.as_ref().is_none_or(|o| o.paused.is_some())
    }

    fn overdue(&self) -> bool {
        self.recovery
            .since
            .is_some_and(|edit| self.now_ms - edit.at_ms >= Self::ESCALATION_MS)
    }

    /// Take in the document state and return the work due now. Call it on edits, save starts, results and timers.
    pub fn poll(&mut self, state: &FileState, now_ms: u64) -> Result<Vec<Action>> {
        self.advance(now_ms)?;
        self.observe(state)?;
        let mut actions = Vec::new();
        if self.must_cancel_save()
            && let Some(running) = &mut self.save.running
        {
            running.cancelling = true;
            actions.push(Action::Cancel(running.request.id));
        }
        let overdue = self.overdue();
        if self.recovery_available {
            let request = self.recovery.start(
                Task::Recovery,
                &self.latest,
                Self::RECOVERY_INTERVAL_MS,
                now_ms,
                overdue,
            )?;
            if let Some(request) = request {
                self.recovery.recovering = Some(Cut::new(request.version, request.content));
                actions.push(Action::Start(request));
            }
        }
        if let Some(interval) = self.save_interval() {
            let request = self
                .save
                .start(Task::Save, &self.latest, interval, now_ms, false)?;
            if let Some(request) = request {
                let cut = Cut::new(request.version, request.content);
                self.recovery.saving = Some(cut);
                self.save.saving = Some(cut);
                actions.push(Action::Start(request));
            }
        }
        if !overdue {
            self.escalated = false;
        } else if !self.escalated
            && let Some(since) = self.recovery.since
        {
            self.escalated = true;
            if let Some(running) = &mut self.recovery.running {
                running.request.urgent = true;
            }
            let request = self.recovery.running.map(|r| r.request.id);
            eprintln!(
                "stage=recovery_overdue revision={} waited_ms={}",
                since.version.revision,
                now_ms - since.at_ms
            );
            actions.push(Action::Escalate { request, since });
        }
        Ok(actions)
    }

    /// Take in a save as soon as it is settled, so that a later edit starts its own interval.
    pub fn note_saved(&mut self, state: &FileState) -> Result<()> {
        self.observe(state)
    }

    /// The clock reading at which `poll` next has work, if no edit or result arrives first.
    pub fn next_due_ms(&self) -> Option<u64> {
        let recovery = self
            .recovery_available
            .then(|| self.recovery.due(Self::RECOVERY_INTERVAL_MS))
            .flatten();
        let save = self.save_interval().and_then(|t| self.save.due(t));
        let escalation = self
            .recovery
            .since
            .filter(|_| !self.escalated)
            .map(|edit| edit.at_ms.saturating_add(Self::ESCALATION_MS));
        let cancel = self.must_cancel_save().then_some(self.now_ms);
        [cancel, recovery, save, escalation]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn progress(&mut self, id: RequestId, progress: WriteProgress, now_ms: u64) -> Result<()> {
        self.advance(now_ms)?;
        let running = [&mut self.recovery.running, &mut self.save.running]
            .into_iter()
            .flatten()
            .find(|r| r.request.id == id)
            .ok_or(Error::UnknownRequest)?;
        if progress.written > progress.total
            || running
                .progress
                .is_some_and(|p| progress.written < p.written || progress.total < p.total)
        {
            return Err(Error::InvalidProgress);
        }
        running.started_at_ms.get_or_insert(now_ms);
        running.progress = Some(progress);
        Ok(())
    }

    pub fn finish_recovery(
        &mut self,
        id: RequestId,
        outcome: RecoveryOutcome,
        now_ms: u64,
    ) -> Result<()> {
        self.advance(now_ms)?;
        let running = self.recovery.finish(id)?;
        let cut = self.recovery.recovering.take();
        let version = running.request.version;
        if outcome == RecoveryOutcome::Written {
            self.recovery.protected = Some(running.request.content);
            if let Some(cut) = cut {
                self.recovery.cover(cut, &self.latest);
            }
            self.recovery.retry_at_ms = 0;
            self.recovery_failure = None;
            self.last_recovery = Some(Written {
                version,
                at_ms: now_ms,
            });
            return Ok(());
        }
        self.recovery.retry_at_ms = running
            .requested_at_ms
            .saturating_add(Self::RECOVERY_INTERVAL_MS);
        match outcome {
            RecoveryOutcome::Failed(error) => {
                eprintln!(
                    "stage=recovery_failed revision={} code={error:?}",
                    version.revision
                );
                self.recovery_failure = Some(error);
            }
            RecoveryOutcome::Unavailable => {
                eprintln!("stage=recovery_unavailable revision={}", version.revision);
                self.recovery_available = false;
            }
            RecoveryOutcome::Written | RecoveryOutcome::Cancelled => {}
        }
        Ok(())
    }

    /// End an automatic save. The document's own save point decides what it covered.
    pub fn finish_save(&mut self, id: RequestId, outcome: SaveOutcome, now_ms: u64) -> Result<()> {
        self.advance(now_ms)?;
        let running = self.save.finish(id)?;
        self.save.retry_at_ms = running
            .requested_at_ms
            .saturating_add(self.original.as_ref().map_or(0, |o| o.interval_ms));
        match outcome {
            SaveOutcome::Failed(error) => {
                if let Some(reason) = failure_reason(&error) {
                    self.pause(reason);
                }
                self.save_failure = Some(error);
            }
            SaveOutcome::Unknown => self.pause(PauseReason::CommitUnknown),
            SaveOutcome::Committed(_) | SaveOutcome::Cancelled => {}
        }
        Ok(())
    }

    pub fn status(&self) -> Status {
        let waiting = self
            .recovery
            .recovering
            .and_then(|cut| cut.after)
            .map(|edit| Waiting {
                version: self.latest.edit.version,
                deadline_ms: edit.at_ms.saturating_add(Self::RECOVERY_INTERVAL_MS),
            });
        Status {
            autosave: self.original.is_some(),
            paused: self.original.as_ref().and_then(|o| o.paused),
            recovery_available: self.recovery_available,
            last_recovery: self.last_recovery,
            last_save: self.last_save,
            unprotected_since: self.recovery.since,
            overdue: self.overdue(),
            recovery: self.recovery.running,
            save: self.save.running,
            waiting,
            recovery_failure: self.recovery_failure,
            save_failure: self.save_failure.clone(),
        }
    }
}
