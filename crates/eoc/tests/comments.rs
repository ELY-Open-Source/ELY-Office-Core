use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;

use eoc::model::{CellAddress, Comment, CommentTarget, ModelError, Object, Snapshot};
use eoc::{
    Affinity, Conformance, DocumentApp, EditTarget, FileError, FileFormat, Input, OdfVersion,
    SavePlan, SaveTarget, Session, Source,
};

type Result<T> = std::result::Result<T, FileError>;

struct Sample {
    format: FileFormat,
    bytes: Vec<u8>,
    original: Snapshot,
    target: CommentTarget,
}

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn comment(target: CommentTarget) -> Comment {
    Comment {
        target,
        author: "EOC".into(),
        created_unix_ms: 1_700_000_000_123,
        text: "形势".into(),
    }
}

fn target(snapshot: &Snapshot, app: DocumentApp) -> Result<CommentTarget> {
    let model = snapshot.model();
    match app {
        DocumentApp::Doc => {
            let &[id] = model.order() else {
                return Err(FileError::InvalidPackage);
            };
            let at = EditTarget::Object(id);
            assert_eq!(at.text(model)?, "形式");
            let start = snapshot.anchor_utf8(at, 0, Affinity::After)?;
            let end = snapshot.anchor_utf8(at, "形式".len(), Affinity::Before)?;
            Ok(snapshot.comment_target(&start, &end)?)
        }
        DocumentApp::Table => {
            let &[table] = model.order() else {
                return Err(FileError::InvalidPackage);
            };
            let Object::Table(grid) = model.object(table)? else {
                return Err(FileError::InvalidPackage);
            };
            assert_eq!(grid.cells().count(), 0);
            assert!(grid.is_anchor(2, 1));
            Ok(CommentTarget::Cell(CellAddress {
                table,
                row: 2,
                column: 1,
            }))
        }
        DocumentApp::Show => {
            assert!(model.order().is_empty());
            let &[slide] = model.slides() else {
                return Err(FileError::InvalidPackage);
            };
            Ok(CommentTarget::Slide {
                slide,
                x_emu: 31_877,
                y_emu: 188_003,
            })
        }
    }
}

fn create(session: &mut Session<'_>, format: FileFormat) -> Result<Sample> {
    let id = session.create(format)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let seeded = if format.app() == DocumentApp::Doc {
        let at = EditTarget::Object(blank.model().order()[0]);
        assert_eq!(at.text(blank.model())?, "");
        doc.edit(blank.version(), |tx| tx.replace_utf8(at, &[(0..0, "形式")]))?
    } else {
        blank
    };
    let target = target(&seeded, format.app())?;
    let draft = session.insert_comment(seeded.version(), comment(target.clone()))?;
    assert_eq!(draft.model().comments().count(), 1);
    if matches!(format.app(), DocumentApp::Doc | DocumentApp::Table) {
        check_document_copy(&session.encode(&draft, SaveTarget::NewFile)?, format)?;
    } else {
        assert_eq!(
            session.encode(&draft, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
    }
    let original = doc.undo(draft.version())?;
    assert_eq!(original.content_id(), seeded.content_id());
    assert_eq!(original.model().comments().count(), 0);
    let bytes = session.encode(&original, SaveTarget::NewFile)?;
    Ok(Sample {
        format,
        bytes,
        original,
        target,
    })
}

fn check_document_copy(bytes: &[u8], format: FileFormat) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let reopened = session.document(id)?.snapshot()?;
    let mut comments = reopened.model().comments();
    let (key, found) = comments.next().unwrap();
    assert_eq!(found, &comment(target(&reopened, format.app())?));
    if let CommentTarget::Cell(at) = found.target {
        assert_eq!(reopened.model().cell_comment(at), Some(key));
        assert_eq!(reopened.model().cell_note_visible(key)?, Some(false));
    }
    assert!(comments.next().is_none());
    assert_eq!(
        reopened.model().comment_thread(key)?,
        &eoc::model::CommentThread::default()
    );
    Ok(())
}

fn check_save(session: &Session<'_>, snapshot: &Snapshot, format: FileFormat) -> Result<()> {
    for output in [SaveTarget::Original, SaveTarget::NewFile] {
        if matches!(format.app(), DocumentApp::Doc | DocumentApp::Table) {
            let SavePlan::Write(proposed) = session.prepare_save(snapshot, output)? else {
                panic!()
            };
            check_document_copy(&proposed, format)?;
            check_document_copy(&session.encode(snapshot, output)?, format)?;
            continue;
        }
        assert_eq!(
            session.prepare_save(snapshot, output),
            Err(FileError::Unrepresentable)
        );
        assert_eq!(
            session.encode(snapshot, output),
            Err(FileError::Unrepresentable)
        );
    }
    let app = format.app();
    let other = if format == app.default_format() {
        app.odf(OdfVersion::V1_4)
    } else {
        app.default_format()
    };
    if matches!(app, DocumentApp::Doc | DocumentApp::Table) {
        check_document_copy(&session.plan_conversion(snapshot, other)?.encode()?, other)?;
    } else {
        assert_eq!(
            session.plan_conversion(snapshot, other).err(),
            Some(FileError::Unrepresentable)
        );
    }
    let doc = session.document(snapshot.version().document)?;
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    assert!(doc.is_modified()?);
    assert_eq!(doc.saved_revision()?, 0);
    Ok(())
}

fn exercise(owner: &Session<'_>, sample: &Sample, profiles: &[Sample]) -> Result<()> {
    let path = std::env::current_exe()?.with_extension(format!("{}.zip", std::process::id()));
    let mut output = File::create_new(&path)?;
    let fixture = Fixture(path);
    output.write_all(&sample.bytes)?;
    drop(output);
    let mut file = File::open(&fixture.0)?;
    file.seek(SeekFrom::Start(11))?;
    let modified = file.metadata()?.modified()?;
    let mut session = Session::default();
    let id = session.open(Source {
        file: &file,
        credential: None,
    })?;
    assert_eq!(session.input(id)?, Input::Document(sample.format));
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let version = before.version();
    let app = sample.format.app();
    let value = comment(target(&before, app)?);
    assert_eq!(before.model().comments().count(), 0);
    assert!(!doc.is_modified()?);
    for other in profiles.iter().filter(|p| p.format.app() != app) {
        assert_eq!(
            session
                .insert_comment(version, comment(other.target.clone()))
                .err(),
            Some(ModelError::InvalidLocation)
        );
    }
    assert_eq!(
        owner.insert_comment(version, value.clone()).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(
        session
            .insert_comment(sample.original.version(), comment(sample.target.clone()))
            .err(),
        Some(ModelError::WrongDocument)
    );
    let missing = match sample.target {
        CommentTarget::Text { paragraph, .. } => ModelError::MissingObject(paragraph),
        CommentTarget::Cell(cell) => ModelError::MissingObject(cell.table),
        CommentTarget::Slide { slide, .. } => ModelError::MissingSlide(slide),
    };
    assert_eq!(
        session
            .insert_comment(version, comment(sample.target.clone()))
            .err(),
        Some(missing)
    );
    assert_eq!(doc.snapshot()?.version(), version);
    assert!(!doc.can_undo(version)?);

    let changed = session.insert_comment(version, value.clone())?;
    assert_eq!(changed.previous_version(), version);
    assert_eq!(changed.version().revision, version.revision + 1);
    let key = *changed.changes().comments.first().unwrap();
    assert_eq!(changed.changes().comments, [key].into());
    assert_eq!(
        changed.model().comments().collect::<Vec<_>>(),
        [(key, &value)]
    );
    assert_eq!(changed.model().comment(key)?, &value);
    assert_eq!(target(&changed, app)?, value.target);
    assert_eq!(before.model().comments().count(), 0);
    assert_eq!(
        session.insert_comment(version, value.clone()).err(),
        Some(ModelError::StaleRevision {
            expected: version.revision,
            actual: changed.version().revision,
        })
    );
    check_save(&session, &changed, sample.format)?;
    assert_eq!(fs::read(&fixture.0)?, sample.bytes);

    let undone = doc.undo(changed.version())?;
    assert!(!doc.is_modified()?);
    assert_eq!(undone.content_id(), before.content_id());
    assert_eq!(undone.model().comments().count(), 0);
    assert_eq!(undone.changes().comments, [key].into());
    assert_eq!(
        session.prepare_save(&undone, SaveTarget::Original)?,
        SavePlan::Unchanged
    );
    let copy = session.encode(&undone, SaveTarget::NewFile)?;
    let mut reopened = Session::default();
    let copy_id = reopened.open_bytes(&copy)?;
    assert_eq!(reopened.input(copy_id)?, Input::Document(sample.format));
    let clean = reopened.document(copy_id)?;
    let round = clean.snapshot()?;
    target(&round, app)?;
    assert_eq!(round.model().comments().count(), 0);
    assert!(!clean.is_modified()?);
    assert!(!clean.can_undo(round.version())?);
    assert_eq!(session.parts(id)?.len(), reopened.parts(copy_id)?.len());
    for part in session.parts(id)? {
        assert_eq!(
            reopened.part(copy_id, part.name)?,
            session.part(id, part.name)?
        );
    }

    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), changed.content_id());
    assert_eq!(redone.changes().comments, [key].into());
    assert_eq!(redone.model().comment(key)?, &value);
    check_save(&session, &redone, sample.format)?;
    assert_eq!(
        owner
            .document(sample.original.version().document)?
            .snapshot()?
            .version(),
        sample.original.version()
    );
    session.check_source(id, &file)?;
    session.close(id)?;
    assert_eq!(
        session.insert_comment(redone.version(), value).err(),
        Some(ModelError::WrongDocument)
    );
    drop(session);
    assert_eq!(file.stream_position()?, 11);
    assert_eq!(file.metadata()?.modified()?, modified);
    assert_eq!(fs::read(&fixture.0)?, sample.bytes);
    Ok(())
}

#[test]
fn sdk_comments_use_the_native_application_and_never_silently_drop_review_data() -> Result<()> {
    let apps = [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show];
    let office = [Conformance::Strict, Conformance::Transitional]
        .map(|class| apps.map(|app| app.ooxml(class)));
    let odf = [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ]
    .map(|version| apps.map(|app| app.odf(version)));
    for formats in office.into_iter().chain(odf) {
        let mut owner = Session::default();
        let profiles = formats
            .into_iter()
            .map(|format| create(&mut owner, format))
            .collect::<Result<Vec<_>>>()?;
        for sample in &profiles {
            exercise(&owner, sample, &profiles)?;
        }
    }
    Ok(())
}
