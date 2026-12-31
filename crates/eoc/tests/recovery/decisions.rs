use std::fs;
use std::path::Path;

use eoc::model::DocumentId;
use eoc::recovery::{
    BranchState, Error, Evidence, Limits, Origin, Reason, RecoveryLog, SaveIntent, Store,
    Uncovered, Verdict,
};
use eoc::storage::{OperationId, Resolution};
use eoc::{Conformance, FileFormat, Fingerprint, SaveTarget, Session};

use super::common::*;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
const RAW: [u8; 16] = [7; 16];

struct Opened {
    session: Session<'static>,
    id: DocumentId,
    log: RecoveryLog,
}

fn open(folder: &Folder, store: &Store) -> Result<Opened> {
    let path = folder.0.join("report.docx");
    if !path.exists() {
        let mut made = Session::default();
        let id = made.create(DOCX)?;
        let bytes = made.encode(&set_text(&made, id, "original")?, SaveTarget::NewFile)?;
        fs::write(&path, bytes).unwrap();
    }
    let bytes = fs::read(&path).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let origin = Origin {
        path,
        fingerprint: Fingerprint::of(&bytes),
    };
    let log = session.start_recovery(id, store, Some(origin), None, Limits::default())?;
    Ok(Opened { session, id, log })
}

impl Opened {
    fn edit(&self, text: &str) -> Result {
        set_text(&self.session, self.id, text)?;
        point(&self.session, &self.log).map(drop)
    }

    /// Announce a save of the current version and return its bytes.
    fn announce(&self, path: &Path) -> Result<Vec<u8>> {
        let snapshot = self.session.document(self.id)?.snapshot()?;
        let bytes = self.session.encode(&snapshot, SaveTarget::NewFile)?;
        self.log.begin_save(SaveIntent {
            operation: OperationId::from_bytes(RAW),
            revision: snapshot.version().revision,
            calculation: snapshot.version().calculation,
            path: path.to_owned(),
            before: Fingerprint::at(path).unwrap(),
            after: Fingerprint::of(&bytes),
        })?;
        Ok(bytes)
    }
}

#[test]
fn saved_content_is_not_offered_and_newer_edits_are() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let opened = open(&folder, &store)?;
    let path = folder.0.join("report.docx");
    opened.edit("saved text")?;
    let bytes = opened.announce(&path)?;
    fs::write(&path, bytes).unwrap();
    // The reply was lost, so only the target can tell what happened.
    let found = finding(&store, opened.log.branch())?;
    assert_eq!(found.verdict, Verdict::Saved);
    assert_eq!(found.saved_revision, Some(1));
    assert_eq!(found.target.as_deref(), Some(path.as_path()));

    opened
        .log
        .settle_save(OperationId::from_bytes(RAW), Resolution::Committed)?;
    assert_eq!(
        finding(&store, opened.log.branch())?.verdict,
        Verdict::Saved
    );
    opened.edit("unsaved text")?;
    opened.log.release()?;
    let evidence = Evidence {
        last_revision: Some(5),
        ..AFTER_HOST_LOSS
    };
    let recovery = store.inspect(opened.log.branch(), &evidence)?;
    let found = recovery.finding();
    assert_eq!(found.verdict, Verdict::Recover);
    assert_eq!(found.point.unwrap().revision, 2);
    assert_eq!(
        found.uncovered,
        Some(Uncovered {
            first: 3,
            last: Some(5)
        })
    );
    assert!(matches!(
        recovery.finish(),
        Err(Error::Unsaved { revision: 2 })
    ));
    Ok(())
}

#[test]
fn a_fallback_is_compared_with_the_save_again() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let opened = open(&folder, &store)?;
    let path = folder.0.join("report.docx");
    opened.edit("saved text")?;
    let bytes = opened.announce(&path)?;
    fs::write(&path, bytes).unwrap();
    opened
        .log
        .settle_save(OperationId::from_bytes(RAW), Resolution::Committed)?;
    opened.edit("damaged later")?;
    opened.log.release()?;
    let branch = folder.branch(opened.log.branch());
    flip(parts(&branch, "pack").last().unwrap(), 9);
    let recovery = inspect(&store, opened.log.branch())?;
    let found = recovery.finding();
    // The older valid point is already in the file, but the lost revision must still be named.
    assert_eq!(found.verdict, Verdict::Saved);
    assert_eq!(found.damaged[0].revision, Some(2));
    assert_eq!(found.uncovered.unwrap().first, 2);
    recovery.finish()?;
    assert!(!branch.exists());
    Ok(())
}

#[test]
fn a_rejected_point_leads_to_the_one_before() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let opened = open(&folder, &store)?;
    opened.edit("one")?;
    opened.edit("two")?;
    opened.log.release()?;
    let mut recovery = inspect(&store, opened.log.branch())?;
    assert_eq!(
        recovery.fall_back(&AFTER_HOST_LOSS)?.verdict,
        Verdict::Recover
    );
    let mut session = Session::default();
    let restored = recovery.restore(&mut session, None)?;
    assert_eq!(text(&session, restored.document)?, "one");
    assert_eq!(recovery.fall_back(&AFTER_HOST_LOSS)?.verdict, Verdict::Lost);
    assert!(matches!(
        recovery.restore(&mut session, None),
        Err(Error::NothingToRecover)
    ));
    Ok(())
}

#[test]
fn unknown_commits_and_replaced_or_missing_targets_keep_both_versions() -> Result {
    type Change = fn(&Path, Vec<u8>);
    let cases: [(Option<Resolution>, Change, &[Reason]); 6] = [
        // Neither the old nor the new content is there, and the record cannot tell.
        (
            None,
            |path, _| fs::write(path, "someone else").unwrap(),
            &[Reason::CommitUnknown],
        ),
        (
            Some(Resolution::Unknown),
            |path, _| fs::write(path, "someone else").unwrap(),
            &[Reason::CommitUnknown],
        ),
        // The record proves the commit, and the file has been replaced since.
        (
            Some(Resolution::Committed),
            |path, _| fs::write(path, "someone else").unwrap(),
            &[Reason::TargetReplaced],
        ),
        (
            Some(Resolution::NotCommitted),
            |path, _| fs::write(path, "someone else").unwrap(),
            &[Reason::TargetReplaced],
        ),
        (
            Some(Resolution::Committed),
            |path, _| fs::remove_file(path).unwrap(),
            &[Reason::TargetMissing],
        ),
        // Nothing was replaced, so the edits are simply unsaved.
        (None, |_, _| {}, &[]),
    ];
    for (outcome, change, expected) in cases {
        let folder = Folder::new();
        let store = folder.store();
        let opened = open(&folder, &store)?;
        let path = folder.0.join("report.docx");
        opened.edit("mine")?;
        let bytes = opened.announce(&path)?;
        opened.log.release()?;
        change(&path, bytes);
        let left = fs::read(&path).ok();
        let evidence = Evidence {
            outcome: &|operation| {
                assert_eq!(operation, OperationId::from_bytes(RAW));
                outcome
            },
            ..AFTER_HOST_LOSS
        };
        let recovery = store.inspect(opened.log.branch(), &evidence)?;
        let verdict = if expected.is_empty() {
            Verdict::Recover
        } else {
            Verdict::KeepBoth(expected.to_vec())
        };
        assert_eq!(recovery.finding().verdict, verdict);
        let mut session = Session::default();
        let restored = recovery.restore(&mut session, None)?;
        assert_eq!(text(&session, restored.document)?, "mine");
        assert!(session.source(restored.document)?.is_none());
        assert_eq!(fs::read(&path).ok(), left);
    }
    Ok(())
}

#[test]
fn two_branches_of_one_file_are_both_kept_whatever_their_age() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let first = open(&folder, &store)?;
    let second = open(&folder, &store)?;
    first.edit("left")?;
    second.edit("right")?;
    first.log.release()?;
    second.log.release()?;
    for (own, other, text) in [
        (first.log.branch(), second.log.branch(), "left"),
        (second.log.branch(), first.log.branch(), "right"),
    ] {
        let listed = store.branches().unwrap();
        let evidence = Evidence {
            branches: &listed,
            ..AFTER_HOST_LOSS
        };
        let recovery = store.inspect(own, &evidence)?;
        assert_eq!(
            recovery.finding().verdict,
            Verdict::KeepBoth(vec![Reason::Branched(other)])
        );
        drop(recovery);
        assert_eq!(rebuilt(&store, own)?, text);
    }
    Ok(())
}

#[test]
fn a_recovered_copy_takes_over_once_its_own_first_point_is_durable() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let opened = open(&folder, &store)?;
    opened.edit("lost session")?;
    opened.log.release()?;
    let old = opened.log.branch();

    let recovery = inspect(&store, old)?;
    let mut session = Session::default();
    let restored = recovery.restore(&mut session, None)?;
    let parent = Some(restored.point.point);
    let log = session.start_recovery(restored.document, &store, None, parent, Limits::default())?;
    // Until then a second loss still finds the old branch.
    assert!(folder.branch(old).exists());
    point(&session, &log)?;
    assert_eq!(finding(&store, old), Err(Error::NothingToRecover));
    drop(recovery);
    assert!(!folder.branch(old).exists());
    log.release()?;
    let listed = store.branches().unwrap();
    assert_eq!(listed.len(), 1);
    let BranchState::Waiting(branch) = &listed[0].state else {
        panic!("{listed:?}");
    };
    assert_eq!(branch.parent, parent);
    assert_eq!(rebuilt(&store, log.branch())?, "lost session");
    Ok(())
}

#[test]
fn discarded_and_finished_branches_are_not_offered_again() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let opened = open(&folder, &store)?;
    opened.edit("unwanted")?;
    assert!(matches!(
        opened.session.finish_recovery(&opened.log),
        Err(Error::Unsaved { revision: 1 })
    ));
    // A refused end leaves the log usable.
    opened.edit("still unwanted")?;
    opened.log.release()?;
    inspect(&store, opened.log.branch())?.discard()?;
    assert!(store.branches().unwrap().is_empty());
    assert!(!folder.branch(opened.log.branch()).exists());

    let opened = open(&folder, &store)?;
    opened.edit("wanted")?;
    let path = folder.0.join("report.docx");
    let bytes = opened.announce(&path)?;
    fs::write(&path, bytes).unwrap();
    let document = opened.session.document(opened.id)?;
    document.mark_saved(&document.snapshot()?)?;
    assert!(matches!(
        opened.session.finish_recovery(&opened.log),
        Err(Error::Unsaved { .. })
    ));
    opened
        .log
        .settle_save(OperationId::from_bytes(RAW), Resolution::Committed)?;
    assert_eq!(
        opened
            .log
            .settle_save(OperationId::from_bytes(RAW), Resolution::Committed),
        Err(Error::UnknownSave)
    );
    opened.session.finish_recovery(&opened.log)?;
    assert!(store.branches().unwrap().is_empty());
    assert!(!folder.branch(opened.log.branch()).exists());
    Ok(())
}
