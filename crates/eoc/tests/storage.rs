use std::fs::{self, File};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eoc::export::image::{Format, ImageOptions};
use eoc::export::{PageSelection, batch};
use eoc::model::{
    CellValue, Document, Drawing, Model, Object, Shape, SlideId, SlideSize, Snapshot, Version,
    memory,
};
use eoc::storage::{
    BatchError, BatchSink, CommitError, ConflictReason, Purpose, Receipt, ReloadError, SaveError,
    Storage, Target, TargetError, Write,
};
use eoc::table::calculation::Calculator;
use eoc::table::eval::Context;
use eoc::text::Fonts;
use eoc::{
    Access, Autosave, AutosaveAction, AutosaveTask, Conformance, DocumentApp, EditTarget, Engine,
    FileError, FileFormat, FilePhase, Fingerprint, Layout, Limits, OdfVersion, OutputTarget,
    PauseReason, Position, Queue, Request, SaveOutcome, SaveReport, SaveStateError, SaveTarget,
    SelectMode, Session, Source, TaskError, WorkbookSaveError,
};

type Outcome<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
static NEVER: AtomicBool = AtomicBool::new(false);

fn debug(error: impl std::fmt::Debug) -> Box<dyn std::error::Error> {
    format!("{error:?}").into()
}

struct Room(PathBuf);

impl Room {
    fn new() -> Outcome<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tools/tmp")
            .join(format!(
                "session-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn storage(&self) -> Outcome<Storage> {
        Ok(Storage::open(&self.0.join("records"))?)
    }

    fn write(&self, name: &str, text: &str) -> Outcome<PathBuf> {
        let mut session = Session::default();
        let id = session.create(DOCX).map_err(debug)?;
        let after = edit(&session, id, text)?;
        let path = self.file(name);
        let bytes = session.encode(&after, SaveTarget::NewFile);
        fs::write(&path, bytes.map_err(debug)?)?;
        Ok(path)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("stage=test_cleanup code={error:?}");
        }
    }
}

fn edit(session: &Session<'_>, id: eoc::model::DocumentId, text: &str) -> Outcome<Snapshot> {
    let document = session.document(id).map_err(debug)?;
    let before = document.snapshot().map_err(debug)?;
    let first = before.model().order()[0];
    document
        .edit(before.version(), |tx| {
            tx.replace(first, Object::Paragraph(text.into()))
        })
        .map_err(debug)
}

fn text(model: &Model) -> Outcome<String> {
    match model.object(model.order()[0]).map_err(debug)? {
        Object::Paragraph(text) => Ok(text.to_string()),
        other => Err(debug(other)),
    }
}

fn read(path: &Path) -> Outcome<String> {
    let mut session = Session::default();
    let id = session.open_bytes(&fs::read(path)?).map_err(debug)?;
    let snapshot = session
        .document(id)
        .and_then(|d| d.snapshot())
        .map_err(debug)?;
    text(snapshot.model())
}

fn source(file: &File) -> Source<'_> {
    Source {
        file,
        credential: None,
    }
}

fn existing(path: &Path) -> Outcome<Target> {
    Target::existing(path).map_err(debug)
}

fn fresh(path: &Path) -> Outcome<Target> {
    Target::new_file(path).map_err(debug)
}

fn plan(
    session: &Session<'_>,
    snapshot: &Snapshot,
    purpose: Purpose,
    target: Target,
) -> Outcome<Write> {
    session
        .plan_write(snapshot, purpose, target)
        .map_err(debug)?
        .ok_or_else(|| "nothing to write".into())
}

fn commit(
    session: &mut Session<'_>,
    storage: &Storage,
    write: Write,
) -> Outcome<(Receipt, SaveReport)> {
    let document = write.version().document;
    let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
    let result = storage.commit(write, &NEVER);
    let report = session.finish_write(document, save, &result);
    Ok((result.map_err(debug)?, report.map_err(debug)?))
}

fn conflict<T: std::fmt::Debug>(result: Result<T, SaveError>) -> ConflictReason {
    match result {
        Err(SaveError::Conflict(reason)) => reason,
        other => panic!("expected=conflict actual={other:?}"),
    }
}

#[test]
fn saving_repeatedly_moves_the_save_point_only_to_the_revision_that_was_written() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("报告 一.docx", "one")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let modified = fs::metadata(&path)?.modified()?;
    let start = session.document(id).map_err(debug)?.snapshot();
    let start = start.map_err(debug)?;
    let none = session
        .plan_write(&start, Purpose::Save, existing(&path)?)
        .map_err(debug)?;
    assert!(none.is_none());
    assert_eq!(fs::metadata(&path)?.modified()?, modified);

    let two = edit(&session, id, "two")?;
    let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
    let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
    let three = edit(&session, id, "three")?;
    let result = storage.commit(write, &NEVER);
    let saved = session.finish_write(id, save, &result).map_err(debug)?;
    let receipt = result.map_err(debug)?;
    assert_eq!(saved.saved, two.version());
    assert_eq!(saved.current, three.version());
    assert!(saved.modified);
    let document = session.document(id).map_err(debug)?;
    assert_eq!(
        document.saved_revision().map_err(debug)?,
        two.version().revision
    );
    assert_eq!(read(&path)?, "two");
    storage.acknowledge(receipt.operation())?;

    let write = plan(&session, &three, Purpose::Save, existing(&path)?)?;
    let (_, saved) = commit(&mut session, &storage, write)?;
    assert!(!saved.modified);
    assert_eq!(read(&path)?, "three");
    let again = session
        .plan_write(&three, Purpose::Save, existing(&path)?)
        .map_err(debug)?;
    assert!(again.is_none());
    Ok(())
}

#[test]
fn only_taking_a_path_over_changes_where_the_document_lives() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("source.docx", "one")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    let bytes = b"%PDF".to_vec();
    let writes = [
        plan(
            &session,
            &two,
            Purpose::Copy,
            fresh(&room.file("copy.docx"))?,
        )?,
        Write::export(&two, bytes.clone(), fresh(&room.file("out.pdf"))?).map_err(debug)?,
        Write::recovery_point(&two, bytes, fresh(&room.file("point"))?).map_err(debug)?,
    ];
    let before = session.file_state(id).map_err(debug)?;
    assert!(before.is_modified());
    for write in writes {
        assert_eq!(session.begin_write(&write), Ok(None));
        storage.commit(write, &NEVER).map_err(debug)?;
        assert!(session.saved_file(id).map_err(debug)?.is_none());
        assert_eq!(session.file_state(id).map_err(debug)?, before);
    }
    assert_eq!(read(&room.file("copy.docx"))?, "two");

    let taken = room.file("taken.docx");
    let write = plan(&session, &two, Purpose::TakeOver, fresh(&taken)?)?;
    let (_, saved) = commit(&mut session, &storage, write)?;
    assert!(!saved.modified);
    assert_eq!(session.find_open(&File::open(&taken)?)?, Some(id));
    assert_eq!(session.find_open(&file)?, None);
    let three = edit(&session, id, "three")?;
    let wrong = session.plan_write(&three, Purpose::Save, existing(&path)?);
    assert_eq!(conflict(wrong), ConflictReason::Replaced);
    let write = plan(&session, &three, Purpose::Save, existing(&taken)?)?;
    storage.commit(write, &NEVER).map_err(debug)?;
    assert_eq!(read(&taken)?, "three");
    assert_eq!(read(&path)?, "one");
    Ok(())
}

#[test]
fn an_external_edit_stops_the_save_and_both_versions_can_be_kept() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("shared.docx", "one")?;
    let theirs = room.write("theirs.docx", "theirs")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let ours = edit(&session, id, "ours")?;
    fs::copy(&theirs, &path)?;
    let result = session.plan_write(&ours, Purpose::Save, existing(&path)?);
    assert_eq!(conflict(result), ConflictReason::Changed);
    fs::rename(&theirs, &path)?;
    let result = session.plan_write(&ours, Purpose::Save, existing(&path)?);
    assert_eq!(conflict(result), ConflictReason::Replaced);

    let current = File::open(&path)?;
    let refused = session.reload(id, source(&current), None);
    assert!(matches!(refused, Err(ReloadError::Unsaved(v)) if v == ours.version()));
    let write = plan(
        &session,
        &ours,
        Purpose::Copy,
        fresh(&room.file("ours.docx"))?,
    )?;
    let receipt = storage.commit(write, &NEVER).map_err(debug)?;
    let fresh = session
        .reload(id, source(&current), Some(&receipt))
        .map_err(debug)?;
    let snapshot = session
        .document(fresh)
        .and_then(|d| d.snapshot())
        .map_err(debug)?;
    assert_eq!(text(snapshot.model())?, "theirs");
    assert!(session.document(id).is_err());
    assert_eq!(read(&path)?, "theirs");
    assert_eq!(read(&room.file("ours.docx"))?, "ours");
    Ok(())
}

#[test]
fn every_alias_of_an_open_file_finds_its_document_and_cannot_be_overwritten() -> Outcome {
    let room = Room::new()?;
    let path = room.write("a long name.docx", "one")?;
    let folder = room.file("same name");
    fs::create_dir(&folder)?;
    let namesake = folder.join("a long name.docx");
    fs::copy(&path, &namesake)?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, "two")?;

    let link = room.file("hard.docx");
    fs::hard_link(&path, &link)?;
    let mut aliases = vec![link, room.file("same name/../a long name.docx")];
    #[cfg(unix)]
    {
        aliases.push(room.file("symbolic.docx"));
        std::os::unix::fs::symlink(&path, &aliases[2])?;
    }
    #[cfg(windows)]
    {
        aliases.push(room.file("A LONG NAME.DOCX"));
        let symbolic = room.file("symbolic.docx");
        match std::os::windows::fs::symlink_file(fs::canonicalize(&path)?, &symbolic) {
            Ok(()) => aliases.push(symbolic),
            Err(error) => eprintln!("stage=alias_symlink skipped={error:?}"),
        }
        let short = room.file("ALONGN~1.DOC");
        if short.exists() {
            aliases.push(short);
        } else {
            eprintln!("stage=alias_short_name skipped=unavailable");
        }
        eprintln!("stage=aliases count={}", aliases.len());
    }
    for alias in &aliases {
        assert_eq!(
            session.find_open(&File::open(alias)?)?,
            Some(id),
            "{alias:?}"
        );
        for purpose in [Purpose::Copy, Purpose::TakeOver] {
            let result = session.plan_write(&two, purpose, existing(alias)?);
            assert!(
                matches!(result, Err(SaveError::AlreadyOpen(open)) if open == id),
                "{alias:?} {result:?}"
            );
        }
        plan(&session, &two, Purpose::Save, existing(alias)?)?;
    }
    assert_eq!(session.find_open(&File::open(&namesake)?)?, None);
    Ok(())
}

#[test]
fn saving_through_a_symbolic_link_replaces_the_file_and_keeps_the_link() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = fs::canonicalize(room.write("real.docx", "one")?)?;
    let link = room.file("link.docx");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&path, &link)?;
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(&path, &link) {
        eprintln!("stage=symlink_save skipped={error:?}");
        return Ok(());
    }
    let file = File::open(&link)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    let write = plan(&session, &two, Purpose::Save, existing(&link)?)?;
    let receipt = storage.commit(write, &NEVER).map_err(debug)?;
    assert_eq!(receipt.target().path(), path);
    assert!(fs::symlink_metadata(&link)?.is_symlink());
    assert_eq!(read(&path)?, "two");
    Ok(())
}

#[test]
fn a_save_during_composition_writes_only_committed_text_and_keeps_the_composition() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("ime.docx", "one")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(6_000_000).ok_or("width")?,
        content_height_emu: NonZeroU64::new(4_000_000).ok_or("height")?,
    };
    let mut view = session.attach_view(id, layout).map_err(debug)?;
    let at = EditTarget::Object(two.model().order()[0]);
    session
        .select_text(
            &mut view,
            two.version(),
            at,
            Position::Utf8(3),
            SelectMode::Replace,
        )
        .map_err(debug)?;
    view.set_focused(true);
    let composing = session
        .begin_composition(&mut view, two.version())
        .map_err(debug)?;
    session
        .update_composition(&mut view, composing, "ni hao")
        .map_err(debug)?;
    let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
    commit(&mut session, &storage, write)?;
    assert_eq!(read(&path)?, "two");
    assert_eq!(view.preedit(), Some("ni hao"));
    assert!(view.focused());
    session
        .commit_composition(&mut view, composing, "你好")
        .map_err(debug)?;
    let document = session.document(id).map_err(debug)?;
    assert!(document.is_modified().map_err(debug)?);
    Ok(())
}

#[test]
fn every_native_format_is_taken_over_saved_again_and_reopened() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    for app in [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show] {
        for format in [app.default_format(), app.odf(OdfVersion::V1_4)] {
            let mut session = Session::default();
            let id = session.create(format).map_err(debug)?;
            let extension = session.input(id).map_err(debug)?.extension();
            let first = session.document(id).map_err(debug)?.snapshot();
            let first = first.map_err(debug)?;
            let wrong = fresh(&room.file("wrong.txt"))?;
            assert!(matches!(
                session.plan_write(&first, Purpose::TakeOver, wrong),
                Err(SaveError::ExtensionConflict { expected }) if expected == extension
            ));
            let path = room.file(&format!("new.{extension}"));
            let write = plan(&session, &first, Purpose::TakeOver, fresh(&path)?)?;
            commit(&mut session, &storage, write)?;
            let mut other = Session::default();
            let reopened = other.open_bytes(&fs::read(&path)?).map_err(debug)?;
            assert_eq!(
                other.input(reopened).map_err(debug)?,
                eoc::Input::Document(format)
            );
            if app == DocumentApp::Doc {
                let two = edit(&session, id, "two")?;
                let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
                let (_, saved) = commit(&mut session, &storage, write)?;
                assert!(!saved.modified);
                assert_eq!(read(&path)?, "two");
            }
        }
    }
    Ok(())
}

#[test]
fn a_workbook_is_calculated_before_it_is_written_and_failures_write_nothing() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Xlsx(Conformance::Transitional))
        .map_err(debug)?;
    let context = Context {
        now: 45_613.5,
        seed: 1234,
        cell_limit: 4096,
    };
    let set = |session: &Session<'_>, formula: &str| -> Outcome<Version> {
        let document = session.document(id).map_err(debug)?;
        let before = document.snapshot().map_err(debug)?;
        let sheet = before.model().order()[0];
        let cell = eoc::model::CellAddress {
            table: sheet,
            row: 0,
            column: 0,
        };
        let after = document.edit(before.version(), |tx| {
            eoc::table::edit::set_value(tx, cell, CellValue::Formula(formula.into()))
        });
        Ok(after.map_err(debug)?.version())
    };
    let version = set(&session, "=6*7")?;
    let path = room.file("book.xlsx");
    let mut calculator = Calculator::default();
    let stop = Arc::new(AtomicBool::new(true));
    let cancelled = session.plan_workbook_write(
        version,
        Purpose::TakeOver,
        fresh(&path)?,
        &mut calculator,
        context,
        stop.clone(),
    );
    let cancelled = match cancelled {
        Err(error) => error,
        Ok(_) => return Err("a cancelled calculation produced a write".into()),
    };
    assert!(
        matches!(&cancelled, SaveError::Cancelled)
            || matches!(&cancelled, SaveError::Workbook(e)
                if matches!(**e, WorkbookSaveError::Calculation(_))),
        "{cancelled:?}"
    );
    assert!(!path.exists());
    stop.store(false, Ordering::Release);
    let (report, write) = session
        .plan_workbook_write(
            version,
            Purpose::TakeOver,
            fresh(&path)?,
            &mut calculator,
            context,
            stop,
        )
        .map_err(debug)?;
    let unwritten = session.unwritten_calculation(id).map_err(debug)?;
    assert!(unwritten.results);
    let write = write.ok_or("nothing to write")?;
    let (receipt, saved) = commit(&mut session, &storage, write)?;
    assert_eq!(receipt.version(), report.snapshot.version());
    assert!(!saved.modified);
    assert!(!session.unwritten_calculation(id).map_err(debug)?.any());
    let mut other = Session::default();
    let id = other.open_bytes(&fs::read(&path)?).map_err(debug)?;
    let sheet = other.part(id, "xl/worksheets/sheet1.xml").map_err(debug)?;
    let sheet = String::from_utf8_lossy(sheet);
    assert!(sheet.contains(">6*7</"), "{sheet}");
    assert!(sheet.contains(">42</"), "{sheet}");
    Ok(())
}

#[test]
fn a_protected_document_is_encrypted_again_and_never_replaced_by_plain_content() -> Outcome {
    const KEY: &str = "correct horse";
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("locked.docx", "one")?;
    let params = msoffice_crypto::EncryptParams {
        spin_count: 1000,
        ..Default::default()
    };
    let sealed = msoffice_crypto::encrypt_ooxml_with_params(&fs::read(&path)?, KEY, params);
    fs::write(&path, sealed.map_err(debug)?)?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session
        .open(Source {
            file: &file,
            credential: Some(KEY.as_bytes()),
        })
        .map_err(debug)?;
    for text_now in ["two", "three"] {
        let edited = edit(&session, id, text_now)?;
        let write = plan(&session, &edited, Purpose::Save, existing(&path)?)?;
        let (_, saved) = commit(&mut session, &storage, write)?;
        assert!(!saved.modified);
        let bytes = fs::read(&path)?;
        let mut other = Session::default();
        assert_eq!(
            other.open_bytes(&bytes).err(),
            Some(FileError::CredentialRequired)
        );
        let reopened = other
            .open_encrypted_bytes(&bytes, KEY.as_bytes())
            .map_err(debug)?;
        let snapshot = other
            .document(reopened)
            .and_then(|d| d.snapshot())
            .map_err(debug)?;
        assert_eq!(text(snapshot.model())?, text_now);
    }
    Ok(())
}

fn started(actions: &[AutosaveAction]) -> Request {
    match actions {
        [AutosaveAction::Start(request)] => *request,
        other => panic!("{other:?}"),
    }
}

/// Run one automatic save through planning, the commit and both state machines.
fn autosave(
    session: &mut Session<'_>,
    storage: &Storage,
    auto: &mut Autosave,
    path: &Path,
    now: u64,
) -> Outcome {
    let id = auto.document();
    let state = session.file_state(id).map_err(debug)?;
    let request = started(&auto.poll(&state, now).map_err(debug)?);
    assert_eq!(request.task, AutosaveTask::Save);
    let snapshot = session.document(id).and_then(|d| d.snapshot());
    let snapshot = snapshot.map_err(debug)?;
    assert_eq!(snapshot.version(), request.version);
    let write = plan(session, &snapshot, Purpose::Save, existing(path)?)?;
    let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
    let result = storage.commit(write, &NEVER);
    session.finish_write(id, save, &result).map_err(debug)?;
    auto.finish_save(request.id, SaveOutcome::from(&result), now)
        .map_err(debug)?;
    let state = session.file_state(id).map_err(debug)?;
    assert!(auto.poll(&state, now).map_err(debug)?.is_empty());
    assert_eq!(auto.status().paused, None);
    assert!(!state.is_modified());
    Ok(())
}

#[test]
fn a_file_saved_in_place_stays_bound_and_autosave_goes_on_until_someone_else_writes() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("in place.docx", "one")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let opened = session.file_state(id).map_err(debug)?;
    let measured = opened.target.ok_or("no target")?;
    assert_eq!(measured.fingerprint, Fingerprint::of(&fs::read(&path)?));
    let mut auto = Autosave::new(&opened, 0);
    auto.enable(&opened, 2_000).map_err(debug)?;
    let mut now = 0;
    for words in ["two", "three", "four"] {
        edit(&session, id, words)?;
        let state = session.file_state(id).map_err(debug)?;
        assert!(auto.poll(&state, now).map_err(debug)?.is_empty());
        now += 2_000;
        autosave(&mut session, &storage, &mut auto, &path, now)?;
        assert_eq!(read(&path)?, words);
        session
            .observe_source(id, &File::open(&path)?)
            .map_err(debug)?;
        let state = session.file_state(id).map_err(debug)?;
        assert_eq!(state.phase, FilePhase::Ready);
        assert_eq!(state.access, Access::Original);
        let target = state.target.ok_or("no target")?;
        assert_eq!(target.fingerprint, Fingerprint::of(&fs::read(&path)?));
        assert_ne!(target.identity, measured.identity);
    }

    let ours = edit(&session, id, "ours")?;
    let state = session.file_state(id).map_err(debug)?;
    assert!(auto.poll(&state, now).map_err(debug)?.is_empty());
    let request = started(&auto.poll(&state, now + 2_000).map_err(debug)?);
    fs::copy(room.write("theirs.docx", "theirs")?, &path)?;
    let error = session
        .plan_write(&ours, Purpose::Save, existing(&path)?)
        .unwrap_err();
    assert!(matches!(
        error,
        SaveError::Conflict(ConflictReason::Changed)
    ));
    auto.finish_save(request.id, SaveOutcome::from(&error), now + 2_000)
        .map_err(debug)?;
    assert_eq!(auto.status().paused, Some(PauseReason::ExternalChange));
    let seen = session.observe_source(id, &File::open(&path)?);
    assert_eq!(seen, Err(FileError::SourceChanged));
    let phase = session.file_phase(id).map_err(debug)?;
    assert_eq!(phase, FilePhase::Conflict);
    assert_eq!(read(&path)?, "theirs");
    Ok(())
}

#[test]
fn a_new_document_becomes_its_own_file_and_can_then_be_autosaved() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("born here.docx");
    let mut session = Session::default();
    let id = session.create(DOCX).map_err(debug)?;
    let one = edit(&session, id, "one")?;
    let state = session.file_state(id).map_err(debug)?;
    assert_eq!((state.access, state.target), (Access::NewFile, None));
    let mut auto = Autosave::new(&state, 0);
    assert!(auto.enable(&state, 2_000).is_err());

    let write = plan(&session, &one, Purpose::TakeOver, fresh(&path)?)?;
    commit(&mut session, &storage, write)?;
    let state = session.file_state(id).map_err(debug)?;
    assert_eq!(state.access, Access::Original);
    assert_eq!(state.phase, FilePhase::Ready);
    auto.enable(&state, 2_000).map_err(debug)?;
    assert!(auto.poll(&state, 1_000).map_err(debug)?.is_empty());
    for (words, now) in [("two", 3_000), ("three", 5_000)] {
        edit(&session, id, words)?;
        let state = session.file_state(id).map_err(debug)?;
        assert!(auto.poll(&state, now - 2_000).map_err(debug)?.is_empty());
        autosave(&mut session, &storage, &mut auto, &path, now)?;
        assert_eq!(read(&path)?, words);
    }
    Ok(())
}

#[test]
fn a_lost_race_for_another_path_does_not_mark_our_own_file_as_changed() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("mine.docx", "one")?;
    let other = room.write("other.docx", "other")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    let write = plan(&session, &two, Purpose::TakeOver, existing(&other)?)?;
    let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
    fs::copy(room.write("late.docx", "late")?, &other)?;
    let result = storage.commit(write, &NEVER);
    assert!(
        matches!(&result, Err(CommitError::Conflict(c)) if c.reason == ConflictReason::Changed)
    );
    let report = session.finish_write(id, save, &result).map_err(debug)?;
    assert!(report.modified);
    let exists = FileError::Io(std::io::ErrorKind::AlreadyExists);
    assert_eq!(
        session.file_phase(id).map_err(debug)?,
        FilePhase::Failed(exists.into())
    );
    let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
    commit(&mut session, &storage, write)?;
    assert_eq!(read(&path)?, "two");
    assert_eq!(read(&other)?, "late");
    Ok(())
}

#[test]
fn a_receipt_cannot_settle_the_save_of_another_version() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("order.docx", "one")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
    let result = storage.commit(write, &NEVER);
    let three = edit(&session, id, "three")?;
    let save = session.begin_save(&three, SaveTarget::NewFile);
    let save = save.map_err(debug)?;
    assert_eq!(
        session.finish_write(id, save, &result),
        Err(SaveStateError::UnknownSave)
    );
    assert!(session.file_state(id).map_err(debug)?.is_modified());
    assert!(session.saved_file(id).map_err(debug)?.is_none());
    Ok(())
}

#[test]
fn a_document_without_a_file_cannot_be_saved_in_place() -> Outcome {
    let room = Room::new()?;
    let path = room.write("other.docx", "other")?;
    let mut session = Session::default();
    let id = session.create(DOCX).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    let result = session.plan_write(&two, Purpose::Save, existing(&path)?);
    assert!(matches!(
        result,
        Err(SaveError::File(FileError::NeedsNewFile))
    ));
    assert_eq!(read(&path)?, "other");
    Ok(())
}

#[test]
fn encoded_output_is_committed_as_it_is_and_the_next_job_checks_the_new_file() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let engine = Engine::new(Limits::default()).map_err(debug)?;
    let path = room.write("engine.docx", "one")?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let encode = |session: &Session<'_>, snapshot: &Snapshot, target| {
        let job = session.output_job(snapshot, target).map_err(debug)?;
        let task = engine.encode_output(Queue::Standard, job).map_err(debug)?;
        task.wait().map_err(debug)
    };
    for words in ["two", "three"] {
        let edited = edit(&session, id, words)?;
        let output = encode(&session, &edited, OutputTarget::Original)?;
        let measured = output.fingerprint.ok_or("nothing encoded")?;
        let write = session
            .plan_output(output, Purpose::Save, existing(&path)?)
            .map_err(debug)?
            .ok_or("nothing to write")?;
        assert_eq!(write.fingerprint(), measured);
        assert_eq!(write.held_bytes(), measured.length);
        assert_eq!(engine.usage().memory_bytes, measured.length);
        let (receipt, saved) = commit(&mut session, &storage, write)?;
        assert_eq!(engine.usage().memory_bytes, 0);
        assert_eq!(receipt.target().target().fingerprint, measured);
        assert_eq!(measured, Fingerprint::of(&fs::read(&path)?));
        assert!(!saved.modified);
        assert_eq!(read(&path)?, words);
        let same = encode(&session, &edited, OutputTarget::Original)?;
        let same = session.plan_output(same, Purpose::Save, existing(&path)?);
        assert!(same.map_err(debug)?.is_none());
    }

    let four = edit(&session, id, "four")?;
    let odt = OutputTarget::Convert {
        format: FileFormat::Odt(OdfVersion::V1_4),
        confirmed: true,
    };
    for (kind, purpose) in [
        (odt, Purpose::TakeOver),
        (OutputTarget::NewFile, Purpose::Save),
        (OutputTarget::Original, Purpose::Copy),
    ] {
        let output = encode(&session, &four, kind)?;
        let refused = session.plan_output(output, purpose, fresh(&room.file("no.odt"))?);
        assert!(matches!(refused, Err(SaveError::WrongPurpose)), "{kind:?}");
    }
    let converted = encode(&session, &four, odt)?;
    let copy = session
        .plan_output(converted, Purpose::Copy, fresh(&room.file("copy.odt"))?)
        .map_err(debug)?
        .ok_or("nothing to write")?;
    storage.commit(copy, &NEVER).map_err(debug)?;
    assert_eq!(read(&room.file("copy.odt"))?, "four");

    fs::write(&path, b"someone else")?;
    let job = session.output_job(&four, OutputTarget::Original);
    let refused = engine
        .encode_output(Queue::Standard, job.map_err(debug)?)
        .map_err(debug)?
        .wait();
    assert_eq!(
        refused.err(),
        Some(TaskError::Failed(FileError::SourceChanged))
    );
    Ok(())
}

fn slides(count: usize) -> Outcome<(Snapshot, Vec<SlideId>)> {
    let mut model = Model::default();
    let size = SlideSize {
        width_emu: 914_400,
        height_emu: 914_400,
    };
    let mut ids = Vec::new();
    for _ in 0..count {
        let id = model.begin_slide().map_err(debug)?;
        let drawing = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: size.width_emu,
            height_emu: size.height_emu,
            shape: Shape::Rectangle,
        };
        model.insert_on_slide(id, drawing).map_err(debug)?;
        ids.push(id);
    }
    model.set_slide_size(size).map_err(debug)?;
    let document = Document::new(model).map_err(debug)?;
    Ok((document.snapshot().map_err(debug)?, ids))
}

#[test]
fn a_batch_publishes_whole_items_and_leaves_nothing_of_the_failed_ones() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let out = room.file("pages");
    fs::create_dir(&out)?;
    let (deck, ids) = slides(4)?;
    let path = |item: usize, page: u32| out.join(format!("{item}-{page}.png"));
    let mut sink = BatchSink::new(&storage, |file: batch::File| {
        let page = match file.part {
            batch::Part::Page(page) => page,
            _ => return Err(TargetError::InvalidName),
        };
        // The third page of item 1 has nowhere to go.
        if (file.item, page) == (1, 3) {
            return Err(TargetError::InvalidName);
        }
        Ok((Target::new_file(&path(file.item, page))?, deck.version()))
    });
    let load = |_| {
        Ok::<_, ()>(batch::Item {
            snapshot: deck.clone(),
            fonts: Fonts::default(),
            content: batch::Content::Slides {
                slides: ids.clone(),
                options: Default::default(),
            },
            selection: PageSelection::default(),
            target: batch::Target::Images {
                options: ImageOptions {
                    dpi: 24,
                    ..Default::default()
                },
                format: Format::Png,
            },
        })
    };
    let outcomes = batch::run(5, load, &mut sink, &mut |progress| {
        if progress.stage == batch::Stage::Committing {
            match progress.item {
                2 => fs::write(path(2, 4), b"theirs").unwrap(),
                3 => return batch::Signal::CancelItem,
                _ => {}
            }
        }
        batch::Signal::Continue
    });
    use batch::{Cause, Outcome as Done};
    for index in [0, 4] {
        let Done::Written(receipt) = &outcomes[index] else {
            return Err(debug(&outcomes[index]));
        };
        assert_eq!(receipt.files, 4);
        let mut bytes = 0;
        for page in 1..=4 {
            let image = fs::read(path(index, page))?;
            assert!(image.starts_with(b"\x89PNG") && image.ends_with(b"IEND\xaeB`\x82"));
            bytes += image.len() as u64;
        }
        assert_eq!(receipt.bytes, bytes);
    }
    assert!(matches!(
        outcomes[1],
        Done::Failed {
            cause: Cause::Sink(BatchError::Target(TargetError::InvalidName)),
            cleanup: None
        }
    ));
    assert!(matches!(
        &outcomes[2],
        Done::Failed { cause: Cause::Commit(BatchError::Conflict { reason, .. }), .. }
            if *reason == ConflictReason::Appeared
    ));
    assert!(matches!(outcomes[3], Done::Cancelled { cleanup: None }));
    assert_eq!(fs::read(path(2, 4))?, b"theirs");
    assert_eq!(fs::read_dir(&out)?.count(), 9);
    assert!(storage.resolve()?.is_empty());
    Ok(())
}

#[test]
fn a_full_ledger_refuses_edits_but_the_unsaved_ones_still_reach_the_disk() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("full.docx", &"long text ".repeat(20_000))?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&file)).map_err(debug)?;
    let two = edit(&session, id, &"other text ".repeat(20_000))?;
    session.encode(&two, SaveTarget::NewFile).map_err(debug)?;
    let usage = session.ledger().usage();
    // Only what encoding alone needs is reserved. Reading the output back must fit in it too.
    let reserved = usage.peak - usage.bytes;
    let limits = memory::Limits {
        process: usage.bytes + reserved,
        reserved,
        high: usage.bytes,
        low: usage.bytes,
        ..Default::default()
    };
    session.ledger().set_limits(limits).map_err(debug)?;
    assert!(edit(&session, id, &"more ".repeat(20_000)).is_err());
    let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
    let (_, saved) = commit(&mut session, &storage, write)?;
    assert!(!saved.modified);
    assert!(read(&path)?.starts_with("other text"));
    Ok(())
}

#[test]
fn a_file_is_opened_once_until_its_document_and_its_last_save_are_done() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.write("report.docx", "one")?;
    let first = File::open(&path)?;
    let second = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(source(&first)).map_err(debug)?;
    let two = edit(&session, id, "two")?;
    assert_eq!(session.open(source(&second)), Ok(id));
    assert_eq!(session.open_first(source(&second), 1), Ok(id));
    assert_eq!(session.document_ids().len(), 1);

    let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
    let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
    session.close(id).map_err(debug)?;
    assert!(matches!(
        session.file_phase(id),
        Ok(FilePhase::Saving { version, .. }) if version == two.version()
    ));
    let busy = FileError::Io(std::io::ErrorKind::ResourceBusy);
    assert_eq!(session.open(source(&second)), Err(busy));

    let result = storage.commit(write, &NEVER);
    let report = session.finish_write(id, save, &result).map_err(debug)?;
    assert_eq!(report.saved, two.version());
    assert!(!report.modified);
    assert_eq!(session.file_phase(id), Ok(FilePhase::Closed));
    assert_eq!(
        session.finish_write(id, save, &result),
        Err(SaveStateError::File(FileError::Model(
            eoc::model::ModelError::WrongDocument
        )))
    );
    let now = File::open(&path)?;
    let again = session.open(source(&now)).map_err(debug)?;
    let snapshot = session.document(again).and_then(|d| d.snapshot());
    assert_eq!(text(snapshot.map_err(debug)?.model())?, "two");
    Ok(())
}

#[test]
fn a_document_closed_during_its_save_reports_what_that_save_left_out() -> Outcome {
    for committed in [true, false] {
        let room = Room::new()?;
        let storage = room.storage()?;
        let path = room.write("report.docx", "one")?;
        let file = File::open(&path)?;
        let mut session = Session::default();
        let id = session.open(source(&file)).map_err(debug)?;
        let two = edit(&session, id, "two")?;
        let write = plan(&session, &two, Purpose::Save, existing(&path)?)?;
        let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
        let three = edit(&session, id, "three")?;
        session.close(id).map_err(debug)?;

        let unknown = Err(CommitError::CommitUnknown {
            operation: write.operation(),
            kept: None,
        });
        session.finish_write(id, save, &unknown).map_err(debug)?;
        assert!(matches!(
            session.file_phase(id),
            Ok(FilePhase::CommitUnknown { .. })
        ));
        let result = if committed {
            storage.commit(write, &NEVER)
        } else {
            Err(CommitError::Cancelled)
        };
        let report = session.finish_write(id, save, &result).map_err(debug)?;
        assert_eq!(report.current, three.version());
        assert!(report.modified);
        assert_eq!(report.saved.revision, if committed { 1 } else { 0 });
        assert_eq!(session.file_phase(id), Ok(FilePhase::Closed));
    }
    Ok(())
}
