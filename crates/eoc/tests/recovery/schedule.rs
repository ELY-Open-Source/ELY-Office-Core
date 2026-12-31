use std::cell::{Cell, RefCell};

use eoc::model::memory::{Category, Exceeded, Ledger, Limits as MemoryLimits, MemoryError, Quota};
use eoc::model::{DocumentId, Object};
use eoc::recovery::{Error, Hooks, RecoveryLog, Schedule, Written};
use eoc::{
    Autosave, AutosaveAction, AutosaveTask, Conformance, EditTarget, FileError, FileFormat,
    RecoveryOutcome, SaveTarget, Session,
};

use super::common::*;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);

/// A host on a controlled clock. Every write takes `write_ms`, during which editing goes on.
struct Host<'a> {
    session: &'a Session<'a>,
    log: &'a RecoveryLog,
    autosave: RefCell<Autosave>,
    now: Cell<u64>,
    write_ms: u64,
    edit_every: Option<u64>,
    edits: Cell<usize>,
}

impl<'a> Host<'a> {
    fn new(session: &'a Session<'a>, log: &'a RecoveryLog) -> Self {
        let state = session.file_state(log.document()).unwrap();
        Self {
            session,
            log,
            autosave: RefCell::new(Autosave::new(&state, 0)),
            now: Cell::new(0),
            write_ms: 0,
            edit_every: None,
            edits: Cell::new(0),
        }
    }

    fn actions(&self) -> Vec<AutosaveAction> {
        let state = self.session.file_state(self.log.document()).unwrap();
        self.autosave
            .borrow_mut()
            .poll(&state, self.now.get())
            .unwrap()
    }

    fn edit(&self) -> Vec<AutosaveAction> {
        self.edits.set(self.edits.get() + 1);
        let text = format!("edit {}", self.edits.get());
        set_text(self.session, self.log.document(), &text).unwrap();
        self.actions()
    }

    /// Let time pass inside a write, with the edits that fall into it.
    fn pass(&self, end: u64) {
        while let Some(step) = self.edit_every
            && let next = (self.now.get() / step + 1) * step
            && next <= end
        {
            self.now.set(next);
            assert!(self.edit().is_empty());
        }
        self.now.set(end);
    }

    fn serve(&self, actions: Vec<AutosaveAction>) -> Option<Result<Written>> {
        let request = actions.into_iter().find_map(|action| match action {
            AutosaveAction::Start(request) => Some(request),
            _ => None,
        })?;
        assert_eq!(request.task, AutosaveTask::Recovery);
        let running = self.autosave.borrow().status().recovery.unwrap();
        assert_eq!(running.started_at_ms, None);
        let document = self.session.document(self.log.document()).unwrap();
        let snapshot = document.checked_snapshot(request.version).unwrap();
        let result = self
            .session
            .capture_recovery(self.log, &snapshot, None)
            .and_then(|capture| {
                let end = self.now.get() + self.write_ms;
                let hooks = Hooks {
                    monotonic_ms: &|| self.now.get(),
                    wall_ms: &|| self.now.get(),
                    progress: &|progress| {
                        let now = self.now.get();
                        self.autosave
                            .borrow_mut()
                            .progress(request.id, progress, now)
                            .unwrap();
                        if progress.written == progress.total && now < end {
                            self.pass(end);
                        }
                    },
                };
                self.log
                    .write(&capture.unwrap(), Schedule::of(&running), hooks, &NEVER)
            });
        if let Ok(written) = &result {
            let status = self.autosave.borrow().status();
            assert_eq!(
                status.recovery.unwrap().started_at_ms,
                Some(written.started_ms)
            );
            assert_eq!(written.schedule.queued_ms, running.requested_at_ms);
        }
        self.autosave
            .borrow_mut()
            .finish_recovery(request.id, (&result).into(), self.now.get())
            .unwrap();
        Some(result)
    }
}

fn no_points(folder: &Folder) -> bool {
    files(&folder.0).is_empty()
}

#[test]
fn a_hundred_points_under_steady_typing_each_cover_the_first_edit_within_twelve_seconds() -> Result
{
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    let host = Host {
        write_ms: 1_700,
        edit_every: Some(400),
        ..Host::new(&session, &log)
    };
    let mut written = Vec::new();
    while written.len() < 100 {
        let next = (host.now.get() / 400 + 1) * 400;
        host.now.set(next);
        let Some(point) = host.serve(host.edit()) else {
            continue;
        };
        let point = point?;
        let status = host.autosave.borrow().status();
        assert!(!status.overdue);
        assert_eq!(status.last_recovery.unwrap().version, point.version);
        // The clock now runs from the first edit made while the point was being written.
        let open = status.unprotected_since.unwrap();
        assert_eq!(open.version.revision, point.version.revision + 1);
        assert!(open.at_ms > point.started_ms && open.at_ms <= point.durable_ms);
        written.push(point);
    }
    for point in &written {
        assert_eq!(
            point.schedule.due_ms,
            point.schedule.first_edit_ms + Autosave::RECOVERY_INTERVAL_MS
        );
        assert_eq!(point.lateness_ms(), 1_700, "{point:?}");
        assert_eq!(point.exposure_ms(), 11_700, "{point:?}");
        assert!(point.exposure_ms() <= 12_000);
    }
    // Typing stops, and the last text is covered without another edit.
    host.now.set(host.now.get() + 10_000);
    let last = Host {
        edit_every: None,
        ..host
    };
    last.serve(last.actions()).unwrap()?;
    assert_eq!(last.autosave.borrow().status().unprotected_since, None);
    assert_eq!(last.autosave.borrow().next_due_ms(), None);
    log.release()?;
    let expected = format!("edit {}", last.edits.get());
    assert_eq!(rebuilt(&store, log.branch())?, expected);
    Ok(())
}

fn paragraphs(session: &Session<'_>, id: DocumentId) -> Result<Vec<String>> {
    let snapshot = session.document(id)?.snapshot()?;
    let model = snapshot.model();
    let text = |&id| Ok(EditTarget::Object(id).text(model)?.to_owned());
    model.order().iter().map(text).collect()
}

#[test]
fn a_partly_loaded_document_writes_nothing_until_it_can_be_rebuilt_in_full() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut made = Session::default();
    let id = made.create(DOCX)?;
    let document = made.document(id)?;
    let full = document.edit(document.snapshot()?.version(), |tx| {
        for n in 1..6 {
            tx.insert(Object::Paragraph(format!("paragraph {n}")))?;
        }
        Ok(())
    })?;
    let bytes = made.encode(&full, SaveTarget::NewFile)?;

    let mut session = Session::default();
    let id = session.open_first_bytes(&bytes, 2)?;
    let log = start(&session, id, &store)?;
    let autosave = {
        let host = Host::new(&session, &log);
        assert!(host.edit().is_empty());
        host.now.set(10_000);
        let refused = host.serve(host.actions()).unwrap();
        assert_eq!(refused, Err(Error::File(FileError::Incomplete)));
        assert!(no_points(&folder));
        let status = host.autosave.borrow().status();
        assert_eq!(status.recovery_failure, Some(FileError::Incomplete));
        assert_eq!(status.unprotected_since.unwrap().at_ms, 0);
        host.now.set(30_000);
        assert!(
            host.actions()
                .iter()
                .any(|action| matches!(action, AutosaveAction::Escalate { .. }))
        );
        host.autosave.into_inner()
    };
    let running = autosave.status().recovery.unwrap().request.id;
    while let Some(batch) = session.prepare_load(id, 2)? {
        session.publish_load(id, batch)?;
    }
    let host = Host::new(&session, &log);
    *host.autosave.borrow_mut() = autosave;
    host.now.set(31_000);
    let outcome = RecoveryOutcome::Failed(FileError::Incomplete);
    host.autosave
        .borrow_mut()
        .finish_recovery(running, outcome, 31_000)
        .unwrap();
    // The document is complete now, so the host need not wait for the next interval.
    host.autosave.borrow_mut().restore_recovery();
    let written = host.serve(host.actions()).unwrap()?;
    assert_eq!(written.schedule.first_edit_ms, 0);
    assert_eq!(host.autosave.borrow().status().unprotected_since, None);
    let expected = paragraphs(&session, id)?;
    assert_eq!((expected.len(), expected[0].as_str()), (6, "edit 1"));
    log.release()?;
    let mut session = Session::default();
    let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
    assert_eq!(paragraphs(&session, restored.document)?, expected);
    Ok(())
}

#[test]
fn text_still_being_entered_is_reported_and_never_stored() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let snapshot = set_text(&session, id, "committed")?;
    let target = EditTarget::Object(snapshot.model().order()[0]);
    let mut input = session.buffer_input(snapshot.version(), target, "committed")?;
    input.set_text("half typed");
    let log = start(&session, id, &store)?;
    point(&session, &log)?;
    log.release()?;
    assert!(finding(&store, log.branch())?.point.unwrap().typing);
    assert_eq!(rebuilt(&store, log.branch())?, "committed");
    drop(input);
    let log = start(&session, id, &store)?;
    point(&session, &log)?;
    log.release()?;
    assert!(!finding(&store, log.branch())?.point.unwrap().typing);
    Ok(())
}

#[test]
fn packs_and_restored_copies_are_charged_and_a_full_quota_keeps_the_last_point() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let ledger = Ledger::default();
    let mut session = Session::with_ledger(ledger.clone());
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    let disk = || ledger.usage().category(Category::TemporaryDisk);
    let branch = folder.branch(log.branch());
    let on_disk = || -> u64 {
        let size = |path: &std::path::PathBuf| std::fs::metadata(path).unwrap().len();
        let kinds = ["pack", "point"].map(|kind| parts(&branch, kind));
        kinds.iter().flatten().map(size).sum()
    };
    let host = Host::new(&session, &log);
    host.edit();
    host.now.set(10_000);
    let first = host.serve(host.actions()).unwrap()?;
    assert_eq!((disk(), first.stored_bytes), (on_disk(), on_disk()));

    let limit = disk() + 10;
    let limits = MemoryLimits {
        temporary_disk: limit,
        ..MemoryLimits::default()
    };
    ledger.set_limits(limits).unwrap();
    host.edit();
    host.now.set(20_000);
    let refused = host.serve(host.actions()).unwrap();
    assert!(matches!(
        refused,
        Err(Error::File(FileError::Memory(MemoryError::Limit(Exceeded {
            quota: Quota::TemporaryDisk,
            limit: l,
            ..
        })))) if l == limit
    ));
    assert_eq!(
        (disk(), on_disk()),
        (first.stored_bytes, first.stored_bytes)
    );
    let status = host.autosave.borrow().status();
    assert!(matches!(
        status.recovery_failure,
        Some(FileError::Memory(_))
    ));
    assert_eq!(status.unprotected_since.unwrap().at_ms, 10_000);
    ledger.set_limits(MemoryLimits::default()).unwrap();
    host.now.set(30_000);
    host.serve(host.actions()).unwrap()?;
    assert_eq!(disk(), on_disk());

    log.release()?;
    assert_eq!(disk(), 0);
    drop(host);
    session.close(id)?;
    let recovery = inspect(&store, log.branch())?;
    drop(log);
    session.wait_released();
    assert_eq!(ledger.usage().bytes, 0, "{:?}", ledger.usage());
    let restored = recovery.restore(&mut session, None)?;
    let usage = ledger.usage();
    assert_eq!((usage.documents.len(), usage.tasks.len()), (1, 0));
    assert!(usage.category(Category::Package) > 0 && usage.category(Category::Model) > 0);
    assert_eq!(text(&session, restored.document)?, "edit 2");
    session.close(restored.document)?;
    session.wait_released();
    assert_eq!(ledger.usage().bytes, 0, "{:?}", ledger.usage());
    Ok(())
}
