use std::fs::{self, File};
use std::path::PathBuf;

use eoc::recovery::{Evidence, Limits, Origin, Reason, RecoveryLog, Verdict};
use eoc::show::session::{Command, Mode, Show, Start, Targets};
use eoc::storage::{CommitError, OperationId, Purpose, Receipt, Resolution, Storage, Target};
use eoc::{Conformance, FileFormat, Fingerprint, OdfVersion, SaveTarget, Session, Source};

use super::common::*;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);

struct Lost {
    folder: Folder,
    storage: Storage,
    path: PathBuf,
    log: RecoveryLog,
    operation: OperationId,
    result: std::result::Result<Receipt, CommitError>,
}

/// Commit a point's version for real, and close the document before the result is handled.
fn closed_during_commit() -> Lost {
    let folder = Folder::new();
    let storage = Storage::open(&folder.0.join("records")).unwrap();
    let path = folder.0.join("report.docx");
    let mut made = Session::default();
    let id = made.create(DOCX).unwrap();
    let original = made
        .encode(
            &set_text(&made, id, "original").unwrap(),
            SaveTarget::NewFile,
        )
        .unwrap();
    fs::write(&path, &original).unwrap();
    let file = File::open(&path).unwrap();
    let mut session = Session::default();
    let source = Source {
        file: &file,
        credential: None,
    };
    let id = session.open(source).unwrap();
    let target = Target::existing(&path).unwrap();
    let origin = Origin {
        path: target.path(),
        fingerprint: Fingerprint::of(&original),
    };
    let log = session
        .start_recovery(id, &folder.store(), Some(origin), None, Limits::default())
        .unwrap();
    let snapshot = set_text(&session, id, "saved").unwrap();
    point(&session, &log).unwrap();

    let copy = Target::new_file(&folder.0.join("copy.docx")).unwrap();
    let copy = session.plan_write(&snapshot, Purpose::Copy, copy).unwrap();
    assert!(!log.begin_write(&copy.unwrap()).unwrap());

    let write = session
        .plan_write(&snapshot, Purpose::Save, target)
        .unwrap()
        .unwrap();
    let operation = write.operation();
    assert!(log.begin_write(&write).unwrap());
    session.begin_write(&write).unwrap().unwrap();
    let result = storage.commit(write, &NEVER);
    session.close(id).unwrap();
    session.wait_released();
    Lost {
        folder,
        storage,
        path,
        log,
        operation,
        result,
    }
}

impl Lost {
    fn verdict(&self) -> Result<Verdict> {
        let evidence = Evidence {
            outcome: &|operation| self.storage.resolution(operation),
            ..AFTER_HOST_LOSS
        };
        let store = self.folder.store();
        let recovery = store.inspect(self.log.branch(), &evidence)?;
        Ok(recovery.finding().verdict.clone())
    }
}

#[test]
fn a_commit_that_outlives_its_document_still_settles_the_branch() -> Result {
    let lost = closed_during_commit();
    assert!(lost.result.is_ok());
    lost.log.finish_write(lost.operation, &lost.result)?;
    lost.log.release()?;
    // Settled in the log, so the commit record is no longer needed.
    lost.storage.acknowledge(lost.operation).unwrap();
    assert_eq!(lost.storage.resolution(lost.operation), None);
    assert_eq!(lost.verdict()?, Verdict::Saved);
    let store = lost.folder.store();
    inspect(&store, lost.log.branch())?.finish()?;
    assert!(store.branches().unwrap().is_empty());
    Ok(())
}

#[test]
fn a_lost_reply_is_answered_by_the_commit_record_even_if_the_file_changed_again() -> Result {
    let lost = closed_during_commit();
    lost.log.release()?;
    assert_eq!(
        lost.storage.resolution(lost.operation),
        Some(Resolution::Committed)
    );
    assert_eq!(lost.verdict()?, Verdict::Saved);
    fs::write(&lost.path, "someone else").unwrap();
    assert_eq!(
        lost.verdict()?,
        Verdict::KeepBoth(vec![Reason::TargetReplaced])
    );
    // Without the record the same file proves nothing about the save.
    assert_eq!(
        finding(&lost.folder.store(), lost.log.branch())?.verdict,
        Verdict::KeepBoth(vec![Reason::CommitUnknown])
    );
    Ok(())
}

#[test]
fn a_running_show_resumes_in_the_recovered_copy() -> Result {
    for format in [
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_4),
    ] {
        let folder = Folder::new();
        let store = folder.store();
        let mut session = Session::default();
        let id = session.create(format)?;
        let snapshot = set_text(&session, id, "slide")?;
        let targets = Targets {
            audience: 2,
            presenter: Some(1),
        };
        let mut show =
            Show::new(&snapshot, Start::Beginning, Mode::Fullscreen, targets, 0).unwrap();
        show.command(Command::Tick, 300).unwrap();
        let progress = show.checkpoint(&[]).unwrap();
        let log = start(&session, id, &store)?;
        let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
        write_at(&log, &capture.with_show(&progress), 1)?;
        log.release()?;

        let mut session = Session::default();
        let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
        let found = restored.show.unwrap().unwrap();
        assert_eq!(found, progress);
        let snapshot = session.document(restored.document)?.snapshot()?;
        let resumed = Show::restore(&snapshot, &found, 0).unwrap().show;
        assert_eq!(
            resumed.current().unwrap(),
            Some(snapshot.model().slides()[0])
        );
        assert!(session.document(restored.document)?.is_modified()?);
    }
    Ok(())
}
