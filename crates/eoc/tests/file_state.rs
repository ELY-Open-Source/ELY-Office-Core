use std::fs::{self, File};
use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eoc::model::{
    CalculationMode, CalculationSettings, CellAddress, CellValue, Countdown, DocumentId,
    ModelError, Object, Scoreboard, SlideSettings, Snapshot, TimerEnding, TimerSound, TimerSpot,
};
use eoc::table::{calculation::Calculator, edit::set_value, eval::Context};
use eoc::{
    Access, DocumentApp, EditTarget, FileError, FileFormat, FileIdentity, FilePhase, FileTarget,
    Fingerprint, InputKind, Layout, OdfVersion, Position, SaveOutcome, SavePlan, SaveStateError,
    SaveTarget, SelectMode, Session, Source, WorkbookSaveError, show::session as show,
};

#[path = "file_state/autosave.rs"]
mod autosave;

type Result<T = ()> = std::result::Result<T, SaveStateError>;

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(8_000_000).unwrap(),
    content_height_emu: NonZeroU64::new(6_000_000).unwrap(),
};

fn file_target(file: u128) -> FileTarget {
    FileTarget {
        identity: FileIdentity { volume: 7, file },
        fingerprint: Fingerprint {
            length: 100,
            digest: [file as u8; 32],
        },
    }
}

fn package(format: FileFormat, paragraphs: usize) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let filled = doc.edit(blank.version(), |tx| {
        for n in 0..paragraphs {
            tx.insert(Object::Paragraph(n.to_string()))?;
        }
        Ok(())
    })?;
    Ok(session.encode(&filled, SaveTarget::NewFile)?)
}

fn on_disk(bytes: &[u8], run: impl FnOnce(&File, &Path) -> Result) -> Result {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!(
        "{}-{}.file",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let path = std::env::current_exe().unwrap().with_extension(name);
    fs::write(&path, bytes).unwrap();
    let file = File::open(&path).unwrap();
    let result = run(&file, &path);
    drop(file);
    fs::remove_file(&path).unwrap();
    result
}

fn open<'a>(session: &mut Session<'a>, file: &'a File) -> Result<DocumentId> {
    Ok(session.open(Source {
        file,
        credential: None,
    })?)
}

fn docx(run: impl FnOnce(&File, &Path) -> Result) -> Result {
    on_disk(&package(DocumentApp::Doc.default_format(), 0)?, run)
}

fn write(session: &Session<'_>, id: DocumentId, value: &str) -> Result<Snapshot> {
    let doc = session.document(id)?;
    let current = doc.snapshot()?;
    let paragraph = current.model().order()[0];
    Ok(doc.edit(current.version(), |tx| {
        tx.replace(paragraph, Object::Paragraph(value.into()))
    })?)
}

#[test]
fn an_edit_made_during_a_save_stays_unsaved() -> Result {
    docx(|file, path| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let opened = session.file_state(id)?;
        assert_eq!(opened.phase, FilePhase::Ready);
        assert_eq!(opened.access, Access::Original);
        let measured = opened.target.unwrap().fingerprint;
        assert_eq!(measured, Fingerprint::of(&fs::read(path).unwrap()));
        assert!(!opened.is_modified());

        let first = write(&session, id, "1")?;
        let save = session.begin_save(&first, SaveTarget::Original)?;
        assert_eq!(
            session.file_phase(id)?,
            FilePhase::Saving {
                version: first.version(),
                content: first.content_id()
            }
        );
        let second = write(&session, id, "2")?;
        assert_eq!(
            session.begin_save(&second, SaveTarget::Original),
            Err(SaveStateError::Busy(first.version()))
        );
        let report = session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        assert_eq!(report.saved, first.version());
        assert_eq!(report.current, second.version());
        assert!(report.modified);
        let state = session.file_state(id)?;
        assert_eq!(state.saved_content, first.content_id());
        assert_eq!(state.content, second.content_id());
        assert_eq!(state.target, Some(file_target(1)));
        assert_eq!(state.phase, FilePhase::Ready);
        assert_eq!(
            session.finish_save(id, save, SaveOutcome::Cancelled),
            Err(SaveStateError::UnknownSave)
        );

        let back = session.document(id)?.undo(second.version())?;
        assert!(back.version().revision > second.version().revision);
        assert!(!session.file_state(id)?.is_modified());
        session.begin_save(&back, SaveTarget::Original)?;
        Ok(())
    })
}

fn opened_snapshot(session: &Session<'_>, id: DocumentId) -> Result<Snapshot> {
    Ok(session.document(id)?.snapshot()?)
}

fn countdown(seconds: u64) -> SlideSettings {
    SlideSettings {
        score: Some(Scoreboard {
            path: Some("1.xlsx".into()),
            name: "1".into(),
            sheet: "1".into(),
        }),
        timer: Some(Countdown {
            id: 1,
            seconds,
            spot: TimerSpot::Top,
            at: None,
            ahead: false,
            ending: TimerEnding::None,
            sound: TimerSound::None,
        }),
    }
}

#[test]
fn show_settings_belong_to_a_version_and_a_running_show_does_not() -> Result {
    for format in [
        DocumentApp::Show.default_format(),
        DocumentApp::Show.odf(OdfVersion::V1_4),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(&package(format, 0)?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let slide = start.model().slides()[0];
        let first = doc.edit(start.version(), |tx| {
            tx.set_slide_settings(slide, countdown(90))
        })?;
        assert!(session.file_state(id)?.edited);
        let bytes = session.encode(&first, SaveTarget::NewFile)?;
        let save = session.begin_save(&first, SaveTarget::NewFile)?;
        let second = session.document(id)?.edit(first.version(), |tx| {
            tx.set_slide_settings(slide, countdown(30))
        })?;
        let report = session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        assert_eq!(report.saved, first.version());
        assert!(report.modified);

        let mut reader = Session::default();
        let copy = reader.open_bytes(&bytes)?;
        let copy = reader.document(copy)?.snapshot()?;
        let page = copy.model().slides()[0];
        assert_eq!(copy.model().slide_settings(page)?, &countdown(90));

        let save = session.begin_save(&second, SaveTarget::NewFile)?;
        session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        let before = session.file_state(id)?;
        assert!(!before.is_modified());
        let targets = show::Targets {
            audience: 1,
            presenter: Some(2),
        };
        let mut running = show::Show::new(
            &second,
            show::Start::Beginning,
            show::Mode::Window,
            targets,
            0,
        )
        .unwrap();
        running.command(show::Command::ToggleTimer, 100).unwrap();
        running.command(show::Command::Tick, 5_000).unwrap();
        running.command(show::Command::Black(true), 6_000).unwrap();
        assert!(running.elapsed_ms().unwrap() > 0);
        assert_eq!(session.file_state(id)?, before);
        running.command(show::Command::Exit, 7_000).unwrap();
        assert_eq!(session.file_state(id)?, before);
        assert!(session.document(id)?.can_undo(second.version())?);
    }
    Ok(())
}

#[test]
fn unconfirmed_input_marks_the_file_until_it_is_dropped() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let written = write(&session, id, "1")?;
        let at = EditTarget::Object(written.model().order()[0]);
        let mut buffer = session.buffer_input(written.version(), at, "1")?;
        assert!(session.file_state(id)?.inputs.is_empty());
        buffer.set_text("12");

        let save = session.begin_save(&written, SaveTarget::Original)?;
        let report = session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        assert!(report.modified);
        assert_eq!(buffer.text(), "12");
        let state = session.file_state(id)?;
        assert!(!state.edited);
        assert!(state.is_modified());
        assert_eq!(state.inputs.len(), 1);
        assert_eq!(state.inputs[0].version, written.version());
        assert_eq!(state.inputs[0].target, at);
        assert_eq!(state.inputs[0].kind, InputKind::Edit);

        buffer.set_text("1");
        assert!(!session.file_state(id)?.is_modified());
        buffer.set_text("");
        assert!(session.file_state(id)?.is_modified());
        drop(buffer);
        assert!(!session.file_state(id)?.is_modified());

        let mut view = session.attach_view(id, LAYOUT)?;
        session.select_text(
            &mut view,
            written.version(),
            at,
            Position::Utf8(1),
            SelectMode::Replace,
        )?;
        view.set_focused(true);
        let ime = session.begin_composition(&mut view, written.version())?;
        assert!(!session.file_state(id)?.is_modified());
        session.update_composition(&mut view, ime, "形")?;
        assert_eq!(
            session.file_state(id)?.inputs[0].kind,
            InputKind::Composition
        );
        session.cancel_composition(&mut view, ime)?;
        assert!(!session.file_state(id)?.is_modified());
        Ok(())
    })
}

#[test]
fn a_changed_source_is_a_conflict_until_a_new_file_takes_over() -> Result {
    docx(|file, path| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        session.observe_source(id, file)?;
        let edited = write(&session, id, "1")?;
        let mut bytes = fs::read(path).unwrap();
        bytes.push(0);
        fs::write(path, &bytes).unwrap();
        assert_eq!(
            session.observe_source(id, file),
            Err(FileError::SourceChanged)
        );
        let state = session.file_state(id)?;
        assert_eq!(state.phase, FilePhase::Conflict);
        assert!(state.edited);
        assert_eq!(
            session.begin_save(&edited, SaveTarget::Original),
            Err(SaveStateError::File(FileError::SourceChanged))
        );
        let save = session.begin_save(&edited, SaveTarget::NewFile)?;
        session.finish_save(id, save, SaveOutcome::Cancelled)?;
        assert_eq!(session.file_phase(id)?, FilePhase::Conflict);
        let save = session.begin_save(&edited, SaveTarget::NewFile)?;
        let report = session.finish_save(id, save, SaveOutcome::Committed(file_target(2)))?;
        assert!(!report.modified);
        assert_eq!(session.file_phase(id)?, FilePhase::Ready);
        assert_eq!(session.file_state(id)?.target, Some(file_target(2)));
        Ok(())
    })
}

#[test]
fn failed_and_unknown_saves_keep_the_edit_and_the_save_point() -> Result {
    docx(|file, _| {
        let mut session = Session::default();
        let id = open(&mut session, file)?;
        let edited = write(&session, id, "1")?;
        let full = WorkbookSaveError::File(FileError::Io(std::io::ErrorKind::StorageFull));
        let save = session.begin_save(&edited, SaveTarget::Original)?;
        let report = session.finish_save(id, save, SaveOutcome::Failed(full.clone()))?;
        assert!(report.modified);
        assert_eq!(report.saved.revision, 0);
        assert_eq!(session.file_phase(id)?, FilePhase::Failed(full));

        let save = session.begin_save(&edited, SaveTarget::Original)?;
        let report = session.finish_save(id, save, SaveOutcome::Unknown)?;
        assert!(report.modified);
        assert!(matches!(
            session.file_phase(id)?,
            FilePhase::CommitUnknown { version, .. } if version == edited.version()
        ));
        for target in [SaveTarget::Original, SaveTarget::NewFile] {
            assert_eq!(
                session.begin_save(&edited, target),
                Err(SaveStateError::CommitUnknown(edited.version()))
            );
        }
        let report = session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        assert!(!report.modified);
        assert_eq!(report.saved, edited.version());

        session.set_target_writable(id, false)?;
        assert_eq!(session.file_state(id)?.access, Access::NewFile);
        assert_eq!(
            session.begin_save(&edited, SaveTarget::Original),
            Err(SaveStateError::File(FileError::NeedsNewFile))
        );
        session.close(id)?;
        assert_eq!(session.file_phase(id)?, FilePhase::Closed);
        assert_eq!(
            session.finish_save(id, save, SaveOutcome::Cancelled),
            Err(ModelError::WrongDocument.into())
        );
        Ok(())
    })
}

#[test]
fn loading_and_a_load_failure_are_visible() -> Result {
    let bytes = package(DocumentApp::Doc.default_format(), 4)?;
    let mut session = Session::default();
    let id = session.open_first_bytes(&bytes, 1)?;
    assert_eq!(session.file_phase(id)?, FilePhase::Loading);
    let early = opened_snapshot(&session, id)?;
    assert!(session.begin_save(&early, SaveTarget::NewFile).is_err());
    assert_eq!(session.file_phase(id)?, FilePhase::Loading);
    session.record_load_failure(id, FileError::InvalidXml)?;
    assert_eq!(
        session.file_phase(id)?,
        FilePhase::Failed(FileError::InvalidXml.into())
    );
    while let Some(batch) = session.prepare_load(id, 1)? {
        session.publish_load(id, batch)?;
    }
    let state = session.file_state(id)?;
    assert_eq!(state.phase, FilePhase::Ready);
    assert!(!state.is_modified());
    assert_eq!(state.saved, state.version);
    Ok(())
}

#[test]
fn results_calculated_during_a_workbook_save_stay_waiting() -> Result {
    for mode in [CalculationMode::Automatic, CalculationMode::Manual] {
        let mut session = Session::default();
        let id = session.create(DocumentApp::Table.default_format())?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let table = blank.model().order()[0];
        let at = |column| CellAddress {
            table,
            row: 0,
            column,
        };
        let edited = doc.edit(blank.version(), |tx| {
            let settings = CalculationSettings {
                mode,
                calc_on_save: true,
                ..tx.model().calculation_settings()
            };
            tx.set_calculation_settings(settings)?;
            set_value(tx, at(0), CellValue::Number(2.0))?;
            set_value(tx, at(1), CellValue::Formula("=A1*3".into()))
        })?;
        let mut calculator = Calculator::default();
        let context = Context {
            now: 45_613.5,
            seed: 1,
            cell_limit: 4096,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (report, plan) = session
            .prepare_workbook_save(
                edited.version(),
                SaveTarget::NewFile,
                &mut calculator,
                context,
                cancel,
            )
            .unwrap();
        assert!(matches!(plan, SavePlan::Write(_)));
        let written = report.snapshot;
        assert!(session.unwritten_calculation(id)?.results);
        let save = session.begin_save(&written, SaveTarget::NewFile)?;

        let doc = session.document(id)?;
        let later = doc.publish_calculation(
            doc.begin_calculation(written.version())?,
            [(at(1), eoc::model::CalculatedValue::Number(7.0))],
        )?;
        let report = session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        assert!(!report.modified);
        assert_eq!(report.saved, written.version());
        let waiting = session.unwritten_calculation(id)?;
        assert!(waiting.results);
        assert_eq!(waiting.version, later.version());
        let save = session.begin_save(&later, SaveTarget::NewFile)?;
        session.finish_save(id, save, SaveOutcome::Committed(file_target(1)))?;
        assert!(!session.unwritten_calculation(id)?.any());
    }
    Ok(())
}
