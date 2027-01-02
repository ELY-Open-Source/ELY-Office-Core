use std::fs;

use eoc::model::{
    CalculatedValue, CalculationMode, CalculationState, CellAddress, CellValue, DocumentId, Object,
    Snapshot,
};
use eoc::recovery::{CursorScope, Limits, PointKind, Verdict};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::workbook::table;
use eoc::{
    Conformance, Encryption, FileError, FileFormat, Input, OdfVersion, Position, SaveTarget,
    SelectMode, Session,
};

use super::common::*;

const FIXED: Context = Context {
    now: 45_613.5,
    seed: 1234,
    cell_limit: 65_536,
};
// Text that DEFLATE cannot hide and that no format writes on its own.
const MARKER: &str = "q7Zp2VxK9mTf4RbW8sLc1NdY6gHj3QaE5uXo";
const CREDENTIAL: &[u8] = "test-only-恢复🔏".as_bytes();

fn at(snapshot: &Snapshot, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row,
        column,
    }
}

fn enter(
    session: &Session<'_>,
    id: DocumentId,
    cells: &[(u32, u32, CellValue)],
) -> Result<Snapshot> {
    let document = session.document(id)?;
    let base = document.snapshot()?;
    Ok(document.edit(base.version(), |tx| {
        for (row, column, value) in cells {
            set_value(tx, at(&base, *row, *column), value.clone())?;
        }
        Ok(())
    })?)
}

fn calculate(session: &Session<'_>, id: DocumentId, command: Command) -> Result<Snapshot> {
    let document = session.document(id)?;
    let report = Calculator::default()
        .calculate(document, document.snapshot()?.version(), command, FIXED)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    Ok(report.snapshot)
}

#[test]
fn every_format_is_rebuilt_from_the_directory_after_the_original_is_gone() -> Result {
    for format in formats() {
        let folder = Folder::new();
        let store = folder.store();
        let mut made = Session::default();
        let id = made.create(format)?;
        let original = made.encode(&set_text(&made, id, "original")?, SaveTarget::NewFile)?;
        let path = folder.0.join("original");
        fs::write(&path, original).unwrap();
        let branch = {
            let file = fs::File::open(&path).unwrap();
            let mut session = Session::default();
            let source = eoc::Source {
                file: &file,
                credential: None,
            };
            let id = session.open(source)?;
            let log = start(&session, id, &store)?;
            let clean = session.document(id)?.snapshot()?;
            assert!(session.capture_recovery(&log, &clean, None)?.is_none());
            assert!(store.branches().unwrap().is_empty());
            set_text(&session, id, "first edit")?;
            assert_eq!(point(&session, &log)?.kind, PointKind::Base);
            set_text(&session, id, "second edit")?;
            let next = point(&session, &log)?;
            assert_eq!(next.kind, PointKind::Increment);
            assert!(next.reused_blocks > 0 && next.new_blocks > 0, "{next:?}");
            log.branch()
        };
        fs::remove_file(&path).unwrap();

        let recovery = inspect(&store, branch)?;
        assert_eq!(recovery.finding().verdict, Verdict::Recover);
        let mut session = Session::default();
        let restored = recovery.restore(&mut session, None)?;
        let id = restored.document;
        assert_eq!(text(&session, id)?, "second edit", "{format:?}");
        assert_eq!(session.input(id)?, Input::Document(format));
        assert!(session.source(id)?.is_none());
        let document = session.document(id)?;
        assert!(document.is_modified()?);
        let snapshot = document.snapshot()?;
        assert!(!document.can_undo(snapshot.version())?);
        assert_eq!(
            session.encode(&snapshot, SaveTarget::Original),
            Err(FileError::NeedsNewFile)
        );
        let copy = session.encode(&snapshot, SaveTarget::NewFile)?;
        let reopened = session.open_bytes(&copy)?;
        assert_eq!(text(&session, reopened)?, "second edit");
    }
    Ok(())
}

#[test]
fn protected_documents_leave_no_plaintext_and_stay_protected() -> Result {
    for format in [
        FileFormat::Docx(Conformance::Transitional),
        FileFormat::Xlsx(Conformance::Strict),
        FileFormat::Odt(OdfVersion::V1_4),
    ] {
        let folder = Folder::new();
        let store = folder.store();
        let mut made = Session::default();
        let id = made.create(format)?;
        let plain = made.encode(&set_text(&made, id, "before")?, SaveTarget::NewFile)?;
        let odf = matches!(format, FileFormat::Odt(_));
        let secret = std::str::from_utf8(CREDENTIAL).unwrap();
        let sealed = if odf {
            let params = odf_crypto::Argon2Params::new(2, 128, 2).unwrap();
            odf_crypto::encrypt_with_params(&plain, secret, params).unwrap()
        } else {
            let params = msoffice_crypto::EncryptParams {
                spin_count: 1000,
                ..Default::default()
            };
            msoffice_crypto::encrypt_ooxml_with_params(&plain, secret, params).unwrap()
        };
        let mut session = Session::default();
        let id = session.open_encrypted_bytes(&sealed, CREDENTIAL)?;
        let log = start(&session, id, &store)?;
        for round in 0..2 {
            set_text(&session, id, &format!("{MARKER}{round}"))?;
            point(&session, &log)?;
        }
        let branch = log.branch();
        log.release()?;

        let names = [
            MARKER.as_bytes(),
            b"part:",
            b"document.xml",
            b"sheet1.xml",
            b"content.xml",
        ];
        for path in files(&folder.0) {
            let bytes = fs::read(&path).unwrap();
            for name in names {
                assert!(
                    !bytes.windows(name.len()).any(|window| window == name),
                    "{format:?} {} {name:?}",
                    path.display()
                );
            }
        }

        let recovery = inspect(&store, branch)?;
        assert!(recovery.branch().protected);
        assert_eq!(recovery.finding().verdict, Verdict::Recover);
        let mut session = Session::default();
        for (credential, expected) in [
            (None, FileError::CredentialRequired),
            (Some(&b"other"[..]), FileError::InvalidCredential),
        ] {
            assert_eq!(
                recovery.restore(&mut session, credential).err(),
                Some(expected.into())
            );
        }
        let id = recovery.restore(&mut session, Some(CREDENTIAL))?.document;
        assert_eq!(text(&session, id)?, format!("{MARKER}1"));
        let expected = if odf {
            Encryption::OpenDocument { can_save: true }
        } else {
            Encryption::OfficeAgile
        };
        assert_eq!(session.encryption(id)?, Some(expected));
        let copy = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
        assert_eq!(
            session.open_bytes(&copy),
            Err(FileError::CredentialRequired)
        );
        let copy = session.open_encrypted_bytes(&copy, CREDENTIAL)?;
        assert_eq!(text(&session, copy)?, format!("{MARKER}1"));
    }
    Ok(())
}

#[test]
fn a_protection_returns_with_its_key_and_the_key_itself_is_not_stored() -> Result {
    const KEY: &str = "Test-only 1";
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(Conformance::Transitional))?;
    let log = start(&session, id, &store)?;
    set_text(&session, id, "before")?;
    point(&session, &log)?;
    let key = eoc::Credential::new(KEY.as_bytes().to_vec());
    let protect = |session: &Session<'_>, id, protect| -> Result<Snapshot> {
        let document = session.document(id)?;
        let now = document.snapshot()?;
        let sheet = eoc::Protected::Sheet(now.model().order()[0]);
        let input = session.input(id).ok();
        Ok(document.edit(now.version(), |tx| {
            eoc::protect(tx, input, sheet, protect, Some(&key), &|| false).unwrap();
            Ok(())
        })?)
    };
    protect(&session, id, true)?;
    point(&session, &log)?;
    let branch = log.branch();
    for path in files(&folder.0) {
        let bytes = fs::read(&path).unwrap();
        let found = bytes.windows(KEY.len()).any(|w| w == KEY.as_bytes());
        assert!(!found, "{}", path.display());
    }

    let mut session = Session::default();
    let id = inspect(&store, branch)?
        .restore(&mut session, None)?
        .document;
    assert!(set_text(&session, id, "x").is_err());
    // What the history holds is in the copy, where no compression hides it.
    let copy = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&copy[..])).unwrap();
    for index in 0..archive.len() {
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_index(index).unwrap(), &mut data).unwrap();
        assert!(!data.windows(KEY.len()).any(|w| w == KEY.as_bytes()));
    }
    protect(&session, id, false)?;
    set_text(&session, id, "after")?;
    assert_eq!(text(&session, id)?, "after");
    Ok(())
}

#[test]
fn manual_workbooks_keep_results_formulas_stale_marks_and_settings() -> Result {
    for format in [
        FileFormat::Xlsx(Conformance::Transitional),
        FileFormat::Ods(OdfVersion::V1_4),
    ] {
        // One round captures the stale state directly, the other as a delta on a calculated base.
        for delta in [false, true] {
            let folder = Folder::new();
            let store = folder.store();
            let mut session = Session::default();
            let id = session.create(format)?;
            let document = session.document(id)?;
            let blank = document.snapshot()?;
            let mut settings = blank.model().calculation_settings();
            settings.mode = CalculationMode::Manual;
            settings.calc_on_save = false;
            settings.iterate = true;
            settings.iterate_count = 37;
            settings.iterate_delta = 0.125;
            document.edit(blank.version(), |tx| tx.set_calculation_settings(settings))?;
            enter(
                &session,
                id,
                &[
                    (0, 0, CellValue::Number(2.)),
                    (0, 1, CellValue::Formula("=A1*3".into())),
                    (0, 2, CellValue::Formula("=B1+1".into())),
                ],
            )?;
            calculate(&session, id, Command::Full)?;
            let log = start(&session, id, &store)?;
            if delta {
                point(&session, &log)?;
            }
            let edited = enter(
                &session,
                id,
                &[
                    (0, 0, CellValue::Number(5.)),
                    (4, 0, CellValue::Text("new".into())),
                ],
            )?;
            assert_eq!(
                edited.calculation_state(at(&edited, 0, 1)),
                CalculationState::Stale
            );
            let written = point(&session, &log)?;
            assert!(!delta || written.new_blocks <= 3, "{written:?}");
            log.release()?;

            let mut session = Session::default();
            let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
            assert_eq!(restored.skipped_results, 0);
            let id = restored.document;
            let snapshot = session.document(id)?.snapshot()?;
            let model = snapshot.model();
            assert_eq!(model.calculation_settings(), settings, "{format:?} {delta}");
            let sheet = table(model, model.order()[0])?;
            assert_eq!(sheet.value(0, 0), CellValue::Number(5.));
            assert_eq!(sheet.value(4, 0), CellValue::Text("new".into()));
            for (column, formula, value) in [(1, "=A1*3", 6.), (2, "=B1+1", 7.)] {
                let cell = at(&snapshot, 0, column);
                assert_eq!(sheet.formula(0, column), Some(formula));
                assert_eq!(
                    model.formula_cache(cell),
                    Some(&CalculatedValue::Number(value))
                );
                assert_eq!(snapshot.calculation_state(cell), CalculationState::Stale);
                assert_eq!(snapshot.confirmed_result(cell), None);
            }
            let done = calculate(&session, id, Command::Recalculate)?;
            assert_eq!(
                done.confirmed_result(at(&done, 0, 2)),
                Some(&CalculatedValue::Number(16.))
            );
        }
    }
    Ok(())
}

#[test]
fn manual_spills_come_back_with_their_stale_values() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(Conformance::Transitional))?;
    let document = session.document(id)?;
    let blank = document.snapshot()?;
    let mut settings = blank.model().calculation_settings();
    settings.mode = CalculationMode::Manual;
    document.edit(blank.version(), |tx| tx.set_calculation_settings(settings))?;
    enter(
        &session,
        id,
        &[
            (0, 0, CellValue::Number(3.)),
            (0, 2, CellValue::Formula("=SEQUENCE(A1)".into())),
        ],
    )?;
    let done = calculate(&session, id, Command::Full)?;
    assert_eq!(done.spills().count(), 1);
    enter(&session, id, &[(0, 0, CellValue::Number(9.))])?;
    let log = start(&session, id, &store)?;
    point(&session, &log)?;
    log.release()?;

    let mut session = Session::default();
    let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
    assert_eq!(restored.skipped_results, 0);
    let snapshot = session.document(restored.document)?.snapshot()?;
    for row in 0..3 {
        let cell = at(&snapshot, row, 2);
        assert_eq!(
            snapshot.model().formula_cache(cell),
            Some(&CalculatedValue::Number(f64::from(row) + 1.))
        );
        assert_eq!(snapshot.calculation_state(cell), CalculationState::Stale);
    }
    Ok(())
}

#[test]
fn automatic_results_are_marked_for_calculation_instead_of_being_trusted() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(Conformance::Transitional))?;
    let rows = 400;
    let mut cells = vec![(0, 0, CellValue::Number(2.))];
    cells.extend((0..rows).map(|row| (row, 1, CellValue::Formula("=$A$1*2".into()))));
    enter(&session, id, &cells)?;
    calculate(&session, id, Command::Full)?;
    let log = start(&session, id, &store)?;
    let base = point(&session, &log)?;
    // One parameter changes a whole column of results, yet only the parameter is new data.
    enter(&session, id, &[(0, 0, CellValue::Number(21.))])?;
    calculate(&session, id, Command::Edit)?;
    let next = point(&session, &log)?;
    assert!(next.new_bytes < base.new_bytes / 2, "{base:?} {next:?}");
    log.release()?;

    let mut session = Session::default();
    let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
    let snapshot = session.document(restored.document)?.snapshot()?;
    let last = at(&snapshot, rows - 1, 1);
    assert_eq!(snapshot.calculation_state(last), CalculationState::Stale);
    let done = calculate(&session, restored.document, Command::Edit)?;
    assert_eq!(
        done.confirmed_result(last),
        Some(&CalculatedValue::Number(42.))
    );
    Ok(())
}

/// A point of a recovered workbook holds cells that went through a file, unlike the first point.
#[test]
fn a_second_recovery_returns_the_same_cells_as_the_first() -> Result {
    for format in [
        FileFormat::Xlsx(Conformance::Transitional),
        FileFormat::Xlsx(Conformance::Strict),
        FileFormat::Ods(OdfVersion::V1_4),
    ] {
        let folder = Folder::new();
        let store = folder.store();
        let mut session = Session::default();
        let id = session.create(format)?;
        let values = [
            CellValue::Boolean(true),
            CellValue::Boolean(false),
            CellValue::Number(-7.5),
            CellValue::Error("#N/A".into()),
            CellValue::Text("1".into()),
        ];
        let log = start(&session, id, &store)?;
        enter(&session, id, &[(0, 0, CellValue::Number(1.))])?;
        point(&session, &log)?;
        let cells: Vec<_> = (700..)
            .zip(values.clone())
            .map(|(row, value)| (row, 3, value))
            .collect();
        let entered = enter(&session, id, &cells)?;
        let held = |snapshot: &Snapshot| {
            let grid = table(snapshot.model(), at(snapshot, 0, 0).table).unwrap();
            let rows = 700..700 + values.len() as u32;
            rows.map(|row| (grid.cell(row, 3).unwrap().text.clone(), grid.value(row, 3)))
                .collect::<Vec<_>>()
        };
        let expected = held(&entered);
        point(&session, &log)?;
        let mut branch = log.branch();
        log.release()?;
        for round in 1..=3 {
            let mut session = Session::default();
            let restored = inspect(&store, branch)?.restore(&mut session, None)?;
            let snapshot = session.document(restored.document)?.snapshot()?;
            assert_eq!(held(&snapshot), expected, "{format:?} {round}");
            let log = start(&session, restored.document, &store)?;
            point(&session, &log)?;
            branch = log.branch();
            log.release()?;
        }
    }
    Ok(())
}

#[test]
fn a_change_that_is_more_than_cells_is_stored_in_full() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(Conformance::Transitional))?;
    set_text(&session, id, "1")?;
    let log = start(&session, id, &store)?;
    point(&session, &log)?;
    let document = session.document(id)?;
    let base = document.snapshot()?;
    let first = base.model().order()[0];
    document.edit(base.version(), |tx| {
        let mut sheet = tx.model().sheet(first).unwrap().clone();
        sheet.name = "renamed".into();
        tx.set_sheet(first, sheet)
    })?;
    set_text(&session, id, "2")?;
    point(&session, &log)?;
    set_text(&session, id, "3")?;
    point(&session, &log)?;
    log.release()?;
    let mut session = Session::default();
    let id = inspect(&store, log.branch())?
        .restore(&mut session, None)?
        .document;
    let snapshot = session.document(id)?.snapshot()?;
    let first = snapshot.model().order()[0];
    assert_eq!(snapshot.model().sheet(first).unwrap().name, "renamed");
    assert_eq!(text(&session, id)?, "3");
    Ok(())
}

#[test]
fn imported_files_are_kept_in_a_current_format() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.open_bytes(b"plain text")?;
    assert!(matches!(session.input(id)?, Input::Import(_)));
    set_text(&session, id, "changed text")?;
    let log = start(&session, id, &store)?;
    point(&session, &log)?;
    log.release()?;
    let mut session = Session::default();
    let id = inspect(&store, log.branch())?
        .restore(&mut session, None)?
        .document;
    assert_eq!(
        session.input(id)?,
        Input::Document(FileFormat::Docx(Conformance::Transitional))
    );
    assert_eq!(text(&session, id)?, "changed text");
    Ok(())
}

#[test]
fn slide_settings_are_part_of_a_point() -> Result {
    use eoc::model::{Countdown, SlideSettings, TimerEnding, TimerSound, TimerSpot};
    for format in [
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_4),
    ] {
        let folder = Folder::new();
        let store = folder.store();
        let mut session = Session::default();
        let id = session.create(format)?;
        set_text(&session, id, "slide")?;
        let log = start(&session, id, &store)?;
        point(&session, &log)?;
        let document = session.document(id)?;
        let base = document.snapshot()?;
        let page = base.model().slides()[0];
        let settings = SlideSettings {
            score: None,
            timer: Some(Countdown {
                id: 7,
                seconds: 90,
                spot: TimerSpot::Center,
                at: None,
                ahead: true,
                ending: TimerEnding::Flash,
                sound: TimerSound::None,
            }),
        };
        document.edit(base.version(), |tx| {
            tx.set_slide_settings(page, settings.clone())
        })?;
        point(&session, &log)?;
        log.release()?;
        let mut session = Session::default();
        let id = inspect(&store, log.branch())?
            .restore(&mut session, None)?
            .document;
        let snapshot = session.document(id)?.snapshot()?;
        let page = snapshot.model().slides()[0];
        assert_eq!(snapshot.model().slide_settings(page)?, &settings);
    }
    Ok(())
}

#[test]
fn the_cursor_returns_and_the_missing_history_is_reported() -> Result {
    let layout = eoc::Layout {
        content_width_emu: 6_000_000.try_into().unwrap(),
        content_height_emu: 4_000_000.try_into().unwrap(),
    };
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(FileFormat::Docx(Conformance::Transitional))?;
    set_text(&session, id, "alpha 中文 omega")?;
    let document = session.document(id)?;
    let base = document.snapshot()?;
    let edited = document.edit(base.version(), |tx| {
        tx.insert(Object::Paragraph("second".into())).map(drop)
    })?;
    let mut view = session.attach_view(id, layout)?;
    let first = eoc::EditTarget::Object(edited.model().order()[0]);
    for (byte, mode) in [(6, SelectMode::Replace), (12, SelectMode::Extend)] {
        session.select_text(
            &mut view,
            edited.version(),
            first,
            Position::Utf8(byte),
            mode,
        )?;
    }
    let log = session.start_recovery(id, &store, None, None, Limits::default())?;
    let capture = session
        .capture_recovery(&log, &edited, Some(&view))?
        .unwrap();
    write_at(&log, &capture, 1)?;
    log.release()?;

    let mut session = Session::default();
    let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
    assert!(restored.point.had_history);
    assert_eq!(restored.cursor, CursorScope::Restored);
    let mut view = session.attach_view(restored.document, layout)?;
    session.restore_cursor(&mut view, &restored)?;
    assert_eq!(session.selected_text(&view)?, ["中文"]);
    Ok(())
}

/// A file written before table cells held paragraphs of their own opens with all its text and looks.
#[test]
fn a_store_from_before_cells_held_paragraphs_gives_back_every_cell() -> Result {
    use eoc::model::{Alignment, Cell, CellLayout, Format, Table, TableLayout};
    let folder = Folder::new();
    let points = folder.0.join("points");
    let lines = include_str!("plain_cells.txt").lines();
    for line in lines.filter(|line| !line.starts_with('#')) {
        let (path, hex) = line.split_once(' ').unwrap_or((line, ""));
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        let path = points.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let store = folder.store();
    let listed = store.branches().unwrap();
    assert_eq!(listed.len(), 1);
    let branch = listed[0].id;
    for (older, last) in [(false, "edited twice"), (true, "edited")] {
        let mut recovery = inspect(&store, branch)?;
        if older {
            recovery.fall_back(&AFTER_HOST_LOSS)?;
        }
        let mut session = Session::default();
        let restored = recovery.restore(&mut session, None)?;
        let snapshot = session.document(restored.document)?.snapshot()?;
        let model = snapshot.model();
        let &[above, table] = model.order() else {
            panic!("{:?}", model.order());
        };
        assert_eq!(model.object(above)?, &Object::Paragraph("above".into()));
        let cell = |text: &str| Cell {
            text: text.into(),
            ..Cell::default()
        };
        let mut inner = Table::new(1, 1).unwrap();
        inner.set(0, 0, cell("inner")).unwrap();
        let mut expected = Table::new(2, 2).unwrap();
        for ((row, column), text) in [
            ((0, 0), "first\nsecond"),
            ((0, 1), "beside"),
            ((1, 1), last),
        ] {
            expected.set(row, column, cell(text)).unwrap();
        }
        let first = CellLayout {
            horizontal: Some(Alignment::Center),
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
            fill: Some([1, 2, 3]),
            ..CellLayout::default()
        };
        let nested = CellLayout {
            nested: vec![(0, inner)],
            ..CellLayout::default()
        };
        expected
            .set_document_layout(TableLayout {
                widths: vec![2000, 3000],
                header_rows: 1,
                cells: [((0, 0), first), ((1, 0), nested)].into(),
                ..TableLayout::default()
            })
            .unwrap();
        assert_eq!(model.plain_table(table)?, expected);
        assert!(matches!(model.object(table)?, Object::Table(table) if table.has_stories()));
        let copy = session.encode(&snapshot, SaveTarget::NewFile)?;
        let reopened = session.open_bytes(&copy)?;
        let again = session.document(reopened)?.snapshot()?;
        let table = again.model().order()[1];
        assert_eq!(again.model().plain_table(table)?, expected);
    }
    Ok(())
}
