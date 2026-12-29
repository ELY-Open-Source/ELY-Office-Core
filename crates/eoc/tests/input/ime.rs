use std::io::{Cursor, Write};
use std::num::NonZeroU64;

use eoc::SelectMode::{Add, Replace};
use eoc::model::{
    CalculatedValue, Capability, Cell, CellAddress, DiagnosticKind, Drawing, ModelError, Object,
    Shape, Snapshot, Table, Version,
};
use eoc::{
    CompositionId, DocumentApp, EditTarget, FileError, FileFormat, Input, Layout, Movement,
    OdfVersion, Position, SavePlan, SaveTarget, Session, View,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";
const PREEDIT: &str = "形式";
const CANDIDATE: &str = "形势";
const ODT: FileFormat = FileFormat::Odt(OdfVersion::V1_4);
const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(8_000_000).unwrap(),
    content_height_emu: NonZeroU64::new(6_000_000).unwrap(),
};

fn target(snapshot: &Snapshot, app: DocumentApp) -> Result<EditTarget> {
    let model = snapshot.model();
    let &[id] = model.order() else {
        return Err(FileError::InvalidPackage);
    };
    Ok(match (app, model.object(id)?) {
        (DocumentApp::Doc, Object::Paragraph(_)) | (DocumentApp::Show, Object::Drawing(_)) => {
            EditTarget::Object(id)
        }
        (DocumentApp::Table, Object::Table(table)) => {
            assert_eq!(table.cells().count(), 1);
            EditTarget::Cell(CellAddress {
                table: id,
                row: 2,
                column: 1,
            })
        }
        _ => return Err(FileError::InvalidPackage),
    })
}

// Open the encoded package so fixture construction never enters the tested undo stack.
fn open(format: FileFormat) -> Result<(Session<'static>, Snapshot, EditTarget)> {
    let mut source = Session::default();
    let id = source.create(format)?;
    let doc = source.document(id)?;
    let blank = doc.snapshot()?;
    let object = match format.app() {
        DocumentApp::Doc => Object::Paragraph(ORIGINAL.into()),
        DocumentApp::Table => {
            let mut table = Table::new(1_048_576, 16_384)?;
            table.set(
                2,
                1,
                Cell {
                    text: ORIGINAL.into(),
                    ..Default::default()
                },
            )?;
            Object::Table(table)
        }
        DocumentApp::Show => Object::Drawing(Drawing {
            shape: Shape::TextBox(ORIGINAL.into()),
            left_emu: 31_877,
            top_emu: 188_003,
            width_emu: 4_017_023,
            height_emu: 841_039,
        }),
    };
    let seeded = doc.edit(blank.version(), |tx| match format.app() {
        DocumentApp::Show => tx.insert(object).map(drop),
        _ => tx.replace(blank.model().order()[0], object),
    })?;
    let bytes = source.encode(&seeded, SaveTarget::NewFile)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let before = session.document(id)?.snapshot()?;
    let at = target(&before, format.app())?;
    assert_eq!(at.text(before.model())?, ORIGINAL);
    Ok((session, before, at))
}

fn editor(session: &Session<'_>, before: &Snapshot, at: EditTarget) -> Result<View> {
    let version = before.version();
    let mut view = session.attach_view(version.document, LAYOUT)?;
    let end = Position::Utf8(at.text(before.model())?.len());
    session.select_text(&mut view, version, at, end, Replace)?;
    view.set_focused(true);
    Ok(view)
}

fn compose(session: &Session<'_>, view: &mut View, version: Version) -> Result<CompositionId> {
    let id = session.begin_composition(view, version)?;
    assert_eq!(view.preedit(), Some(""));
    session.update_composition(view, id, "x")?;
    assert_eq!(view.preedit(), Some("x"));
    session.update_composition(view, id, PREEDIT)?;
    assert_eq!(view.preedit(), Some(PREEDIT));
    Ok(id)
}

fn reject(session: &Session<'_>, view: &mut View, id: CompositionId, error: ModelError) {
    assert_eq!(session.update_composition(view, id, REVISED), Err(error));
    assert_eq!(session.ime_anchor(view, id), Err(error));
    assert_eq!(
        session.commit_composition(view, id, CANDIDATE).err(),
        Some(error)
    );
}

fn save(session: &Session<'_>, view: &View) -> Result<Vec<u8>> {
    let current = session.bind_view(view)?;
    let SavePlan::Write(bytes) = session.prepare_save(current.snapshot(), SaveTarget::NewFile)?
    else {
        return Err(FileError::InvalidPackage);
    };
    Ok(bytes)
}

#[test]
fn save_during_preedit_and_reopen_after_close_keep_only_the_committed_candidate() -> Result<()> {
    for app in [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show] {
        for format in [app.default_format(), app.odf(OdfVersion::V1_4)] {
            let (mut session, before, at) = open(format)?;
            let v = before.version();
            let doc = session.document(v.document)?;
            let mut view = editor(&session, &before, at)?;
            let other = editor(&session, &before, at)?;
            session.move_caret(&mut view, v, Movement::Start, true)?;
            let id = compose(&session, &mut view, v)?;
            assert_eq!(other.preedit(), None);
            assert_eq!(session.selected_text(&view)?, [ORIGINAL]);
            assert_eq!(session.ime_anchor(&view, id)?.1.utf8, 0);
            let pending = save(&session, &view)?;
            assert_eq!(view.preedit(), Some(PREEDIT));
            assert_eq!(doc.snapshot()?.version(), v);
            assert!(!doc.is_modified()?);
            assert_eq!(doc.undo(v).err(), Some(ModelError::NothingToUndo));

            let edited = session.commit_composition(&mut view, id, CANDIDATE)?;
            assert_eq!(view.preedit(), None);
            reject(&session, &mut view, id, ModelError::StaleComposition);
            assert_eq!(edited.previous_version(), v);
            assert_eq!(edited.version().revision, v.revision + 1);
            assert_eq!(at.text(edited.model())?, CANDIDATE);
            assert!(doc.is_modified()?);
            for current in [&view, &other] {
                let ranges = session.text_ranges(current)?;
                assert_eq!(ranges.len(), 1);
                assert_eq!(ranges[0].bytes(), CANDIDATE.len()..CANDIDATE.len());
            }
            let next = compose(&session, &mut view, edited.version())?;
            let saved = save(&session, &view)?;
            assert!(doc.is_modified()?);
            doc.mark_saved(&edited)?;
            assert!(!doc.is_modified()?);
            assert_eq!(view.preedit(), Some(PREEDIT));
            session.close(v.document)?;

            for (bytes, expected) in [(pending, ORIGINAL), (saved, CANDIDATE)] {
                let reopened = session.open_bytes(&bytes)?;
                assert_ne!(reopened, v.document);
                assert_eq!(session.input(reopened)?, Input::Document(format));
                reject(&session, &mut view, next, ModelError::WrongDocument);
                let copy = session.document(reopened)?;
                let round = copy.snapshot()?;
                assert_eq!(target(&round, app)?.text(round.model())?, expected);
                assert!(!copy.is_modified()?);
                assert_eq!(
                    copy.undo(round.version()).err(),
                    Some(ModelError::NothingToUndo)
                );
            }
            assert_eq!(at.text(before.model())?, ORIGINAL);
            assert_eq!(at.text(edited.model())?, CANDIDATE);
        }
    }
    Ok(())
}

#[test]
fn cancelled_blurred_and_retargeted_compositions_cannot_affect_a_later_group() -> Result<()> {
    let (session, before, at) = open(ODT)?;
    let v = before.version();
    let mut view = editor(&session, &before, at)?;
    let cancelled = compose(&session, &mut view, v)?;
    assert_eq!(
        session.begin_composition(&mut view, v),
        Err(ModelError::StaleComposition)
    );
    session.cancel_composition(&mut view, cancelled)?;
    assert_eq!(view.preedit(), None);
    let blurred = compose(&session, &mut view, v)?;
    reject(&session, &mut view, cancelled, ModelError::StaleComposition);
    assert_eq!(
        session.cancel_composition(&mut view, cancelled),
        Err(ModelError::StaleComposition)
    );
    assert_eq!(view.preedit(), Some(PREEDIT));
    view.set_focused(false);
    assert_eq!(view.preedit(), None);
    let mut other = editor(&session, &before, at)?;
    let switched = compose(&session, &mut other, v)?;
    reject(&session, &mut view, blurred, ModelError::StaleComposition);
    assert_eq!(other.preedit(), Some(PREEDIT));
    assert_eq!(
        session.begin_composition(&mut view, v),
        Err(ModelError::StaleComposition)
    );
    other.set_focused(false);
    view.set_focused(true);
    reject(&session, &mut view, blurred, ModelError::StaleComposition);
    let moved = compose(&session, &mut view, v)?;
    reject(&session, &mut other, switched, ModelError::StaleComposition);
    assert_eq!(view.preedit(), Some(PREEDIT));
    session.move_caret(&mut view, v, Movement::Start, false)?;
    assert_eq!(view.preedit(), None);
    reject(&session, &mut view, moved, ModelError::StaleComposition);
    session.select_text(&mut view, v, at, Position::Grapheme(1), Add)?;
    assert_eq!(
        session.begin_composition(&mut view, v),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(session.text_ranges(&view)?.len(), 2);
    let doc = session.document(v.document)?;
    assert_eq!(doc.snapshot()?.version(), v);
    assert_eq!(doc.undo(v).err(), Some(ModelError::NothingToUndo));
    Ok(())
}

#[test]
fn two_views_cannot_commit_each_others_preedit_or_overwrite_a_new_revision() -> Result<()> {
    let (session, before, at) = open(DocumentApp::Doc.default_format())?;
    let v = before.version();
    let doc = session.document(v.document)?;
    let mut left = editor(&session, &before, at)?;
    let mut right = editor(&session, &before, at)?;
    let a = compose(&session, &mut left, v)?;
    let b = compose(&session, &mut right, v)?;
    assert_ne!(a, b);
    session.update_composition(&mut right, b, REVISED)?;
    reject(&session, &mut right, a, ModelError::StaleComposition);
    assert_eq!(
        session.cancel_composition(&mut left, b),
        Err(ModelError::StaleComposition)
    );
    assert_eq!(left.preedit(), Some(PREEDIT));
    assert_eq!(right.preedit(), Some(REVISED));
    let edited = session.commit_composition(&mut left, a, CANDIDATE)?;
    let stale = ModelError::StaleRevision {
        expected: v.revision,
        actual: edited.version().revision,
    };
    reject(&session, &mut right, b, stale);
    session.cancel_composition(&mut right, b)?;
    assert_eq!(session.begin_composition(&mut right, v), Err(stale));
    assert_eq!(doc.snapshot()?.version(), edited.version());
    assert_eq!(at.text(edited.model())?, format!("{ORIGINAL}{CANDIDATE}"));
    let restored = doc.undo(edited.version())?;
    assert_eq!(restored.content_id(), before.content_id());
    assert_eq!(
        doc.undo(restored.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn undo_and_redo_invalidate_input_even_when_saved_content_returns() -> Result<()> {
    let (session, before, at) = open(ODT)?;
    let v = before.version();
    let doc = session.document(v.document)?;
    let mut view = editor(&session, &before, at)?;
    session.move_caret(&mut view, v, Movement::Start, true)?;
    let id = compose(&session, &mut view, v)?;
    let committed = session.commit_composition(&mut view, id, REVISED)?;
    let saved = save(&session, &view)?;
    doc.mark_saved(&committed)?;

    let pending = compose(&session, &mut view, committed.version())?;
    let undone = doc.undo(committed.version())?;
    assert_eq!(undone.content_id(), before.content_id());
    assert!(doc.is_modified()?);
    let stale = |current: &Snapshot| ModelError::StaleRevision {
        expected: committed.version().revision,
        actual: current.version().revision,
    };
    reject(&session, &mut view, pending, stale(&undone));
    assert_eq!(
        doc.undo(undone.version()).err(),
        Some(ModelError::NothingToUndo)
    );

    // A no-op commit in another view must leave the redo entry intact.
    let mut other = editor(&session, &undone, at)?;
    session.move_caret(&mut other, undone.version(), Movement::Start, true)?;
    let noop = compose(&session, &mut other, undone.version())?;
    let same = session.commit_composition(&mut other, noop, ORIGINAL)?;
    assert_eq!(same.version(), undone.version());
    assert_eq!(other.preedit(), None);
    let fresh = compose(&session, &mut other, undone.version())?;
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), committed.content_id());
    reject(&session, &mut view, pending, stale(&redone));
    reject(
        &session,
        &mut other,
        fresh,
        ModelError::StaleRevision {
            expected: undone.version().revision,
            actual: redone.version().revision,
        },
    );
    session.cancel_composition(&mut view, pending)?;
    session.cancel_composition(&mut other, fresh)?;
    assert_eq!(
        doc.redo(redone.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    assert!(!doc.is_modified()?);
    assert_eq!(doc.saved_revision()?, committed.version().revision);
    assert_eq!(at.text(undone.model())?, ORIGINAL);
    assert_eq!(at.text(redone.model())?, REVISED);
    let mut copy = Session::default();
    let reopened = copy.open_bytes(&saved)?;
    let round = copy.document(reopened)?.snapshot()?;
    assert_eq!(
        target(&round, DocumentApp::Doc)?.text(round.model())?,
        REVISED
    );
    Ok(())
}

#[test]
fn calculation_and_external_changes_invalidate_input_without_a_text_revision() -> Result<()> {
    let (session, before, at) = open(DocumentApp::Table.default_format())?;
    let v = before.version();
    let doc = session.document(v.document)?;
    let mut view = editor(&session, &before, at)?;
    let id = compose(&session, &mut view, v)?;
    let cell = CellAddress {
        table: at.object(),
        row: 0,
        column: 0,
    };
    let value = CalculatedValue::Number(7.0);
    let calculated = doc.publish_calculation(doc.begin_calculation(v)?, [(cell, value.clone())])?;
    assert_eq!(calculated.version().revision, v.revision);
    let stale = ModelError::StaleCalculation {
        expected: v.calculation,
        actual: calculated.version().calculation,
    };
    reject(&session, &mut view, id, stale);
    session.cancel_composition(&mut view, id)?;
    assert_eq!(session.begin_composition(&mut view, v), Err(stale));
    let next = compose(&session, &mut view, calculated.version())?;
    let external = doc.invalidate_external(calculated.version())?;
    assert_eq!(external.version().revision, v.revision);
    reject(
        &session,
        &mut view,
        next,
        ModelError::StaleExternal {
            expected: calculated.version().external,
            actual: external.version().external,
        },
    );
    session.cancel_composition(&mut view, next)?;
    assert_eq!(before.result(cell), None);
    assert_eq!(calculated.result(cell), Some(&value));
    assert_eq!(external.result(cell), None);
    assert_eq!(doc.snapshot()?.version(), external.version());
    assert_eq!(at.text(external.model())?, ORIGINAL);
    assert_eq!(
        doc.undo(external.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn a_protected_odt_selection_rejects_composition_before_any_preedit_or_history() -> Result<()> {
    let mut session = Session::default();
    let blank = session.create(ODT)?;
    let body = std::str::from_utf8(session.part(blank, "content.xml")?)
        .map_err(|_| FileError::InvalidXml)?
        .replace(
            "</office:text>",
            &format!(
                r#"<text:section text:name="fixed" text:protected="true">
                <text:p>{ORIGINAL}</text:p></text:section></office:text>"#
            ),
        );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for path in ["mimetype", "META-INF/manifest.xml"] {
        zip.start_file(path, stored)?;
        zip.write_all(session.part(blank, path)?)?;
    }
    zip.start_file("content.xml", stored)?;
    zip.write_all(body.as_bytes())?;
    let id = session.open_bytes(&zip.finish()?.into_inner())?;
    let doc = session.document(id)?;
    assert!(!doc.is_read_only());
    let before = doc.snapshot()?;
    let &[editable, locked] = before.model().order() else {
        return Err(FileError::InvalidPackage);
    };
    let v = before.version();
    let mut view = editor(&session, &before, EditTarget::Object(locked))?;
    session.move_caret(&mut view, v, Movement::Start, true)?;
    assert_eq!(
        session.begin_composition(&mut view, v),
        Err(ModelError::Restricted {
            object: Some(locked),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        })
    );
    assert_eq!(view.preedit(), None);
    assert_eq!(session.selected_text(&view)?, [ORIGINAL]);
    assert_eq!(doc.snapshot()?.version(), v);
    assert_eq!(doc.undo(v).err(), Some(ModelError::NothingToUndo));

    let mut other = editor(&session, &before, EditTarget::Object(editable))?;
    let token = compose(&session, &mut other, v)?;
    let edited = session.commit_composition(&mut other, token, CANDIDATE)?;
    assert_eq!(
        EditTarget::Object(editable).text(edited.model())?,
        CANDIDATE
    );
    assert_eq!(session.selected_text(&view)?, [ORIGINAL]);
    Ok(())
}
