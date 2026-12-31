use eoc::{
    Autosave, AutosaveAction as Action, AutosaveError as Error, AutosaveTask, PauseReason,
    RecoveryOutcome, Request, SaveId, WriteProgress,
};

use super::*;

fn poll(auto: &mut Autosave, session: &Session<'_>, id: DocumentId, now: u64) -> Vec<Action> {
    auto.poll(&session.file_state(id).unwrap(), now).unwrap()
}

fn started(actions: &[Action]) -> Request {
    let [Action::Start(request)] = actions else {
        panic!("{actions:?}")
    };
    *request
}

fn commit(session: &mut Session<'_>, id: DocumentId, save: SaveId) -> Result {
    session
        .finish_save(id, save, SaveOutcome::Committed(file_target(1)))
        .map(drop)
}

fn scheduler(session: &Session<'_>, id: DocumentId) -> Result<Autosave> {
    Ok(Autosave::new(&session.file_state(id)?, 0))
}

#[test]
fn recovery_requests_merge_and_keep_the_earliest_deadline() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let mut auto = scheduler(&session, id)?;
        assert_eq!(auto.next_due_ms(), None);
        write(&session, id, "1")?;
        assert!(poll(&mut auto, &session, id, 1_000).is_empty());
        let latest = write(&session, id, "2")?;
        assert!(poll(&mut auto, &session, id, 9_000).is_empty());
        assert_eq!(auto.next_due_ms(), Some(11_000));
        assert!(poll(&mut auto, &session, id, 10_999).is_empty());
        let first = started(&poll(&mut auto, &session, id, 11_000));
        assert_eq!(first.task, AutosaveTask::Recovery);
        assert_eq!(first.version, latest.version());
        assert_eq!(first.content, latest.content_id());
        assert_eq!(first.deadline_ms, 11_000);
        assert!(!first.urgent);

        write(&session, id, "3")?;
        assert!(poll(&mut auto, &session, id, 12_000).is_empty());
        let last = write(&session, id, "4")?;
        assert!(poll(&mut auto, &session, id, 25_000).is_empty());
        let waiting = auto.status().waiting.unwrap();
        assert_eq!(waiting.version, last.version());
        assert_eq!(waiting.deadline_ms, 22_000);

        auto.finish_recovery(first.id, RecoveryOutcome::Written, 25_500)
            .unwrap();
        let status = auto.status();
        let written = status.last_recovery.unwrap();
        assert_eq!(written.version, latest.version());
        assert_eq!(written.at_ms, 25_500);
        assert_eq!(status.unprotected_since.unwrap().at_ms, 12_000);
        let second = started(&poll(&mut auto, &session, id, 25_500));
        assert_eq!(second.version, last.version());
        assert_eq!(second.deadline_ms, 22_000);
        auto.finish_recovery(second.id, RecoveryOutcome::Written, 26_000)
            .unwrap();
        assert!(poll(&mut auto, &session, id, 90_000).is_empty());
        assert_eq!(auto.next_due_ms(), None);
        assert_eq!(
            auto.finish_recovery(second.id, RecoveryOutcome::Written, 90_000),
            Err(Error::UnknownRequest)
        );
        Ok(())
    })
}

#[test]
fn thirty_seconds_without_protection_escalates_once() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let mut auto = scheduler(&session, id)?;
        let edited = write(&session, id, "1")?;
        poll(&mut auto, &session, id, 0);
        let request = started(&poll(&mut auto, &session, id, 10_000));
        assert_eq!(auto.next_due_ms(), Some(30_000));
        assert!(poll(&mut auto, &session, id, 29_999).is_empty());
        let actions = poll(&mut auto, &session, id, 30_000);
        let [
            Action::Escalate {
                request: raised,
                since,
            },
        ] = actions[..]
        else {
            panic!("{actions:?}")
        };
        assert_eq!(raised, Some(request.id));
        assert_eq!((since.version, since.at_ms), (edited.version(), 0));
        let status = auto.status();
        assert!(status.overdue);
        assert!(status.recovery.unwrap().request.urgent);
        assert!(poll(&mut auto, &session, id, 60_000).is_empty());

        auto.finish_recovery(request.id, RecoveryOutcome::Written, 61_000)
            .unwrap();
        assert!(!auto.status().overdue);
        write(&session, id, "2")?;
        assert!(poll(&mut auto, &session, id, 62_000).is_empty());
        let next = started(&poll(&mut auto, &session, id, 72_000));
        assert!(!next.urgent);
        let actions = poll(&mut auto, &session, id, 92_000);
        assert!(matches!(actions[..], [Action::Escalate { .. }]));
        Ok(())
    })
}

#[test]
fn a_failed_recovery_retries_and_keeps_counting_from_the_first_edit() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let mut auto = scheduler(&session, id)?;
        write(&session, id, "1")?;
        poll(&mut auto, &session, id, 0);
        let first = started(&poll(&mut auto, &session, id, 10_000));
        let full = FileError::Io(std::io::ErrorKind::StorageFull);
        auto.finish_recovery(first.id, RecoveryOutcome::Failed(full), 11_000)
            .unwrap();
        assert_eq!(auto.status().recovery_failure, Some(full));
        assert_eq!(auto.next_due_ms(), Some(20_000));
        assert!(poll(&mut auto, &session, id, 19_999).is_empty());
        let second = started(&poll(&mut auto, &session, id, 20_000));
        assert_eq!(second.deadline_ms, 10_000);
        auto.finish_recovery(second.id, RecoveryOutcome::Cancelled, 20_500)
            .unwrap();
        let actions = poll(&mut auto, &session, id, 30_000);
        let [Action::Start(third), Action::Escalate { request, .. }] = actions[..] else {
            panic!("{actions:?}")
        };
        assert!(third.urgent);
        assert_eq!(request, Some(third.id));

        auto.finish_recovery(third.id, RecoveryOutcome::Unavailable, 31_000)
            .unwrap();
        assert!(!auto.status().recovery_available);
        assert!(poll(&mut auto, &session, id, 100_000).is_empty());
        assert_eq!(auto.next_due_ms(), None);
        auto.restore_recovery();
        let last = started(&poll(&mut auto, &session, id, 100_000));
        auto.finish_recovery(last.id, RecoveryOutcome::Written, 100_100)
            .unwrap();
        let status = auto.status();
        assert_eq!(status.recovery_failure, None);
        assert_eq!(status.unprotected_since, None);
        Ok(())
    })
}

#[test]
fn an_edit_during_an_autosave_is_timed_from_its_own_start() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let mut auto = scheduler(&session, id)?;
        auto.enable(&session.file_state(id)?, 5_000).unwrap();
        let first = write(&session, id, "1")?;
        poll(&mut auto, &session, id, 0);
        assert_eq!(auto.next_due_ms(), Some(5_000));
        let request = started(&poll(&mut auto, &session, id, 5_000));
        assert_eq!(request.task, AutosaveTask::Save);
        assert_eq!(request.version, first.version());
        let save = session.begin_save(&first, SaveTarget::Original)?;
        let second = write(&session, id, "2")?;
        assert!(poll(&mut auto, &session, id, 7_000).is_empty());
        commit(&mut session, id, save)?;
        auto.finish_save(request.id, SaveOutcome::Committed(file_target(1)), 8_000)
            .unwrap();
        assert!(poll(&mut auto, &session, id, 8_000).is_empty());
        let status = auto.status();
        let saved = status.last_save.unwrap();
        assert_eq!((saved.version, saved.at_ms), (first.version(), 8_000));
        let since = status.unprotected_since.unwrap();
        assert_eq!((since.version, since.at_ms), (second.version(), 7_000));

        let request = started(&poll(&mut auto, &session, id, 12_000));
        assert_eq!(request.version, second.version());
        let save = session.begin_save(&second, SaveTarget::Original)?;
        commit(&mut session, id, save)?;
        auto.finish_save(request.id, SaveOutcome::Committed(file_target(1)), 12_500)
            .unwrap();
        assert!(poll(&mut auto, &session, id, 90_000).is_empty());
        assert_eq!(auto.next_due_ms(), None);
        assert_eq!(auto.status().unprotected_since, None);
        Ok(())
    })
}

#[test]
fn risk_pauses_autosave_while_recovery_continues() -> Result {
    docx(|file, path| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let mut auto = scheduler(&session, id)?;
        auto.enable(&session.file_state(id)?, 2_000).unwrap();
        write(&session, id, "1")?;
        poll(&mut auto, &session, id, 0);
        let save = started(&poll(&mut auto, &session, id, 2_000));
        let bytes = fs::read(path).unwrap();
        fs::write(path, [&bytes[..], &[0]].concat()).unwrap();
        assert!(session.observe_source(id, file).is_err());
        assert_eq!(
            poll(&mut auto, &session, id, 3_000),
            [Action::Cancel(save.id)]
        );
        assert_eq!(auto.status().paused, Some(PauseReason::ExternalChange));
        assert!(auto.status().save.unwrap().cancelling);
        auto.finish_save(save.id, SaveOutcome::Cancelled, 3_100)
            .unwrap();
        let recovery = started(&poll(&mut auto, &session, id, 10_000));
        assert_eq!(recovery.task, AutosaveTask::Recovery);
        auto.finish_recovery(recovery.id, RecoveryOutcome::Written, 10_100)
            .unwrap();
        assert_eq!(
            auto.resume(&session.file_state(id)?),
            Err(Error::Paused(PauseReason::ExternalChange))
        );
        fs::write(path, &bytes).unwrap();
        session.observe_source(id, file)?;
        assert!(poll(&mut auto, &session, id, 20_000).is_empty());
        auto.resume(&session.file_state(id)?).unwrap();
        let save = started(&poll(&mut auto, &session, id, 20_000));
        assert_eq!(save.task, AutosaveTask::Save);

        session.set_target_writable(id, false)?;
        assert_eq!(
            poll(&mut auto, &session, id, 21_000),
            [Action::Cancel(save.id)]
        );
        assert_eq!(auto.status().paused, Some(PauseReason::PermissionChange));
        Ok(())
    })
}

#[test]
fn a_save_result_decides_between_pausing_and_retrying() -> Result {
    let io = |kind| WorkbookSaveError::File(FileError::Io(kind));
    let unknown = SaveOutcome::Unknown;
    for (outcome, reason) in [
        (
            SaveOutcome::Failed(FileError::SourceChanged.into()),
            Some(PauseReason::ExternalChange),
        ),
        (
            SaveOutcome::Failed(io(std::io::ErrorKind::PermissionDenied)),
            Some(PauseReason::PermissionChange),
        ),
        (
            SaveOutcome::Failed(FileError::Unrepresentable.into()),
            Some(PauseReason::FidelityRisk),
        ),
        (unknown, Some(PauseReason::CommitUnknown)),
        (
            SaveOutcome::Failed(io(std::io::ErrorKind::StorageFull)),
            None,
        ),
    ] {
        docx(|file, _| {
            let mut session = Session::default();
            let id = open(&mut session, file)?;
            let mut auto = scheduler(&session, id)?;
            auto.enable(&session.file_state(id)?, 2_000).unwrap();
            let edited = write(&session, id, "1")?;
            poll(&mut auto, &session, id, 0);
            let request = started(&poll(&mut auto, &session, id, 2_000));
            let save = session.begin_save(&edited, SaveTarget::Original)?;
            session.finish_save(id, save, outcome.clone())?;
            auto.finish_save(request.id, outcome.clone(), 2_500)
                .unwrap();
            assert!(poll(&mut auto, &session, id, 3_999).is_empty());
            let status = auto.status();
            assert_eq!(status.paused, reason);
            assert_eq!(status.unprotected_since.unwrap().at_ms, 0);
            let next = poll(&mut auto, &session, id, 4_000);
            if reason.is_some() {
                assert!(next.is_empty());
            } else {
                assert_eq!(started(&next).task, AutosaveTask::Save);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn progress_only_moves_forward_and_time_never_goes_back() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let mut auto = scheduler(&session, id)?;
        write(&session, id, "1")?;
        poll(&mut auto, &session, id, 0);
        let request = started(&poll(&mut auto, &session, id, 10_000));
        let running = auto.status().recovery.unwrap();
        assert_eq!(running.requested_at_ms, 10_000);
        assert_eq!(running.started_at_ms, None);
        let at = |written, total| WriteProgress { written, total };
        auto.progress(request.id, at(0, 100), 10_200).unwrap();
        auto.progress(request.id, at(60, 100), 10_400).unwrap();
        for bad in [at(50, 100), at(60, 59), at(101, 100), at(60, 90)] {
            assert_eq!(
                auto.progress(request.id, bad, 10_400),
                Err(Error::InvalidProgress)
            );
        }
        let running = auto.status().recovery.unwrap();
        assert_eq!(running.started_at_ms, Some(10_200));
        assert_eq!(running.progress, Some(at(60, 100)));
        assert_eq!(
            auto.poll(&session.file_state(id)?, 10_399),
            Err(Error::InvalidTime)
        );
        auto.finish_recovery(request.id, RecoveryOutcome::Written, 10_500)
            .unwrap();
        assert_eq!(
            auto.progress(request.id, at(100, 100), 10_600),
            Err(Error::UnknownRequest)
        );
        Ok(())
    })
}

#[test]
fn only_an_existing_writable_target_can_autosave() -> Result {
    let mut session = Session::default();
    let id = session.create(DocumentApp::Doc.default_format())?;
    let other = session.create(DocumentApp::Doc.default_format())?;
    let mut auto = scheduler(&session, id)?;
    assert_eq!(
        auto.enable(&session.file_state(id)?, 2_000),
        Err(Error::NotEligible(Access::NewFile))
    );
    assert_eq!(
        auto.enable(&session.file_state(id)?, 0),
        Err(Error::InvalidInterval)
    );
    assert_eq!(
        auto.poll(&session.file_state(other)?, 0),
        Err(Error::Model(ModelError::WrongDocument))
    );
    write(&session, id, "1")?;
    poll(&mut auto, &session, id, 0);
    let back = session.document(id)?;
    back.undo(back.snapshot()?.version())?;
    assert!(poll(&mut auto, &session, id, 10_000).is_empty());
    assert_eq!(auto.status().unprotected_since, None);
    Ok(())
}
