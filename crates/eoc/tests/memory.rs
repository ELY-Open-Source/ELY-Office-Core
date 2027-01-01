use std::cell::Cell;
use std::fs::File;
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use eoc::model::memory::{Category, Exceeded, Ledger, Limits, MemoryError, Quota, Stage};
use eoc::model::{
    CellAddress, CellValue, Crop, DocumentId, Drawing, ModelError, Object, Picture, Shape,
};
use eoc::render::{DeviceRect, Draw, EMU_PER_LOGICAL_PX, RenderError, Viewport, picture_data};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::text::{Fonts, Paragraph, TextStyle};
use eoc::{Conformance, FileError, FileFormat, Layout, SaveTarget, Session, Source, StreamPhase};
use eoc_io::Result;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const BOOK: &[u8] = include_bytes!("../../../tests/fixtures/analysis.xlsx");
const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);
const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
const CONTEXT: Context = Context {
    now: 45_613.5,
    seed: 1234,
    cell_limit: 1 << 20,
};

/// The workbook with every part compressed. The fixture stores its parts as they are.
fn compressed() -> Vec<u8> {
    let mut source = ZipArchive::new(Cursor::new(BOOK)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for index in 0..source.len() {
        let mut file = source.by_index(index).unwrap();
        out.start_file(file.name().unwrap(), options).unwrap();
        std::io::copy(&mut file, &mut out).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn limits(process: u64) -> Limits {
    Limits {
        process,
        high: process,
        low: process / 2 + 1,
        reclaim_timeout: Duration::from_secs(60),
        recovery_interval: Duration::ZERO,
        ..Limits::default()
    }
}

fn settled(session: &Session<'_>) {
    session.wait_released();
    let usage = session.ledger().usage();
    assert_eq!(usage.bytes, 0, "{usage:?}");
    assert!(usage.documents.is_empty() && usage.tasks.is_empty() && usage.blocks.is_empty());
}

fn document(paragraphs: usize) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let doc = session.document(id)?;
    let edited = doc.edit(doc.snapshot()?.version(), |tx| {
        for index in 0..paragraphs {
            tx.insert(Object::Paragraph(format!("Paragraph {index} ").repeat(20)))?;
        }
        Ok(())
    })?;
    session.encode(&edited, SaveTarget::NewFile)
}

fn append(
    session: &Session<'_>,
    id: DocumentId,
    text: &str,
) -> std::result::Result<(), ModelError> {
    let doc = session.document(id)?;
    doc.edit(doc.snapshot()?.version(), |tx| {
        tx.insert(Object::Paragraph(text.to_owned())).map(drop)
    })?;
    Ok(())
}

#[test]
fn a_real_workbook_is_itemized_and_everything_returns_after_closing() -> Result<()> {
    let mut stored = Session::default();
    stored.open_bytes(BOOK)?;
    // Stored parts are read in place, so only the archive is held.
    let held = stored.ledger().usage().category(Category::Package);
    assert_eq!(held, BOOK.len() as u64);

    let book = compressed();
    let mut session = Session::default();
    let id = session.open_bytes(&book)?;
    let usage = session.ledger().usage();
    assert_eq!((usage.documents.len(), usage.tasks.len()), (1, 0));
    let unpacked: usize = session.parts(id)?.map(|p| p.size).sum();
    assert_eq!(
        usage.category(Category::Package),
        (book.len() + unpacked) as u64
    );
    assert!(usage.category(Category::Model) > 0 && usage.category(Category::Index) > 0);
    assert_eq!(usage.documents[0].bytes, usage.bytes);
    assert!(usage.blocks.iter().any(|b| b.bytes == book.len() as u64));
    let again = session.open_bytes(&book)?;
    assert_eq!(session.ledger().usage().bytes, usage.bytes * 2);
    let reader = session.document(id)?.snapshot()?;
    session.close(id)?;
    session.wait_released();
    let left = session.ledger().usage();
    let closed = left.documents.iter().find(|d| d.closed).unwrap();
    assert_eq!(closed.bytes, closed.category(Category::Model));
    drop(reader);
    assert_eq!(session.ledger().usage().bytes, usage.bytes);
    session.close(again)?;
    settled(&session);
    Ok(())
}

#[test]
fn opening_under_any_limit_either_works_or_names_the_quota_and_returns_everything() -> Result<()> {
    let bytes = document(200)?;
    for (data, name) in [(compressed().as_slice(), "xlsx"), (&bytes, "docx")] {
        let mut session = Session::default();
        session.open_bytes(data)?;
        let peak = session.ledger().usage().peak;
        let mut refused = 0;
        for step in 1..=16 {
            let limit = peak * step / 16;
            for quota in [Quota::Process, Quota::Document, Quota::Task] {
                let mut set = limits(u64::MAX);
                match quota {
                    Quota::Process => set = limits(limit),
                    Quota::Document => set.document = limit,
                    _ => set.task = limit,
                }
                let mut session = Session::with_ledger(Ledger::new(set).unwrap());
                match session.open_bytes(data) {
                    Ok(id) => session.close(id)?,
                    Err(
                        FileError::Memory(MemoryError::Limit(error))
                        | FileError::Model(ModelError::Memory(MemoryError::Limit(error))),
                    ) => {
                        let Exceeded { before, after, .. } = error;
                        assert_eq!((error.quota, error.limit), (quota, limit), "{name}");
                        assert!(before <= limit && after > limit, "{name} {error:?}");
                        refused += 1;
                    }
                    Err(error) => panic!("{name} {quota:?} {limit}: {error:?}"),
                }
                settled(&session);
                // The model is charged to the document once the opening task has ended.
                let peak = session.ledger().usage().peak;
                assert!(
                    quota == Quota::Task || peak <= limit,
                    "{name} {quota:?} {peak} {limit}"
                );
            }
        }
        assert!((40..48).contains(&refused), "{name} {refused}");
        for (limit, accepted) in [(peak - 1, false), (peak, true), (peak + 1, true)] {
            let mut session = Session::with_ledger(Ledger::new(limits(limit)).unwrap());
            assert_eq!(session.open_bytes(data).is_ok(), accepted, "{name} {limit}");
        }
    }
    Ok(())
}

#[test]
fn cancelling_at_every_checkpoint_returns_what_the_work_had_reserved() -> Result<()> {
    let total = Rc::new(Cell::new(0));
    let mut session = Session::default();
    let count = total.clone();
    session.open_workbook_bytes(BOOK, None, move |p| {
        count.set(p.checkpoints);
        false
    })?;
    let mut session = Session::default();
    for stop in (1..=total.get()).step_by(7) {
        let result = session.open_workbook_bytes(BOOK, None, move |p| p.checkpoints == stop);
        assert_eq!(result, Err(FileError::Cancelled));
        settled(&session);
    }
    let id = session.open_bytes(BOOK)?;
    let snapshot = session.document(id)?.snapshot()?;
    let open = session.ledger().usage().bytes;
    for phase in [StreamPhase::Encode, StreamPhase::Verify] {
        let result =
            session.encode_workbook(&snapshot, SaveTarget::NewFile, move |p| p.phase == phase);
        assert_eq!(result, Err(FileError::Cancelled));
        assert_eq!(session.ledger().usage().bytes, open);
        assert!(session.ledger().usage().tasks.is_empty());
    }
    Ok(())
}

#[test]
fn a_full_ledger_refuses_new_edits_but_keeps_and_saves_the_unsaved_ones() -> Result<()> {
    let bytes = document(400)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    append(&session, id, "unsaved")?;
    let snapshot = session.document(id)?.snapshot()?;
    session.encode(&snapshot, SaveTarget::NewFile)?;
    let usage = session.ledger().usage();
    let reserved = usage.peak - usage.bytes;
    assert!(reserved > 0);
    let full = |reserved| Limits {
        reserved,
        high: usage.bytes,
        low: usage.bytes,
        ..limits(usage.bytes + reserved)
    };
    session.ledger().set_limits(full(reserved)).unwrap();
    let Err(ModelError::Memory(MemoryError::Limit(error))) = append(&session, id, "more") else {
        panic!("the edit was accepted")
    };
    assert_eq!(
        (error.quota, error.before, error.limit),
        (Quota::Process, usage.bytes, usage.bytes)
    );
    // Every reclamation step has run by now. The edit and its undo step are untouched.
    assert_eq!(
        session.ledger().usage().pressure,
        Some(Stage::TemporaryStorage)
    );
    let doc = session.document(id)?;
    let current = doc.snapshot()?;
    assert_eq!(current.version(), snapshot.version());
    assert!(doc.can_undo(current.version())? && doc.is_modified()?);
    let saved = session.encode(&current, SaveTarget::NewFile)?;
    let mut check = Session::default();
    let reopened = check.open_bytes(&saved)?;
    let model = check.document(reopened)?.snapshot()?;
    let last = *model.model().order().last().unwrap();
    assert_eq!(
        model.model().object(last)?,
        &Object::Paragraph("unsaved".into())
    );

    // Without the reserve the save is refused with its sizes, and works once there is room.
    session.ledger().set_limits(full(1)).unwrap();
    let refused = session.encode(&current, SaveTarget::NewFile);
    assert!(
        matches!(
            refused,
            Err(FileError::Memory(MemoryError::Limit(Exceeded {
                quota: Quota::Process,
                ..
            })))
        ),
        "{refused:?}"
    );
    assert_eq!(session.ledger().usage().bytes, usage.bytes);
    assert_eq!(
        session.document(id)?.snapshot()?.version(),
        snapshot.version()
    );
    session.ledger().set_limits(Limits::default()).unwrap();
    assert_eq!(session.encode(&current, SaveTarget::NewFile)?, saved);
    let undone = doc.undo(current.version())?;
    // The blank document starts with one paragraph of its own.
    assert_eq!(undone.model().order().len(), 401);
    Ok(())
}

#[test]
fn a_part_refused_for_lack_of_room_can_be_read_later() -> Result<()> {
    let mut session = Session::default();
    let id = session.open_first_bytes(&compressed(), 1)?;
    let part = session
        .parts(id)?
        .find(|p| !p.loaded && p.size > 0)
        .map(|p| (p.name.to_owned(), p.size))
        .unwrap();
    let used = session.ledger().usage().bytes;
    session.ledger().set_limits(limits(used)).unwrap();
    assert!(matches!(
        session.part(id, &part.0),
        Err(FileError::Memory(MemoryError::Limit(_)))
    ));
    session.ledger().set_limits(Limits::default()).unwrap();
    assert_eq!(session.part(id, &part.0)?.len(), part.1);
    assert_eq!(session.ledger().usage().bytes, used + part.1 as u64);
    Ok(())
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/fixtures/{name}"))
}

#[test]
fn documents_share_one_font_copy_and_shaping_restarts_after_reclamation() -> Result<()> {
    let bytes = document(1)?;
    let mut session = Session::default();
    let ids = [session.open_bytes(&bytes)?, session.open_bytes(&bytes)?];
    let base = session.ledger().usage().category(Category::Fonts);
    assert_eq!(base, 0);
    let path = fixture("fonts/Latn/font.ttf");
    let size = path.metadata()?.len();
    let mut sets: Vec<Fonts> = Vec::new();
    for id in ids {
        let mut fonts = session.document_fonts(id).unwrap();
        fonts.load_file(&path).unwrap();
        sets.push(fonts);
    }
    let layout = |fonts: &mut Fonts| {
        let area = Paragraph::new(280 * EMU_PER_LOGICAL_PX, 24 * EMU_PER_LOGICAL_PX);
        fonts
            .layout("Shaped text", &TextStyle::default(), &[], &area)
            .unwrap()
    };
    let first = layout(&mut sets[0]);
    let one = session.ledger().usage().category(Category::Fonts);
    assert_eq!(layout(&mut sets[1]), first);
    let usage = session.ledger().usage();
    let shaped = one - size;
    assert!(shaped > 0);
    assert_eq!(usage.category(Category::Fonts), size + 2 * shaped);
    let block = usage
        .blocks
        .iter()
        .find(|b| b.category == Category::Fonts)
        .unwrap();
    assert_eq!((block.bytes, block.holders.len()), (size, 2));
    assert!(sets.iter().all(|fonts| fonts.cache_entries() > 0));

    session.ledger().set_system_pressure(true);
    assert!(sets.iter().all(|fonts| fonts.cache_entries() == 0));
    assert_eq!(session.ledger().usage().category(Category::Fonts), size);
    // Results stay correct while nothing is kept.
    assert_eq!(layout(&mut sets[0]), first);
    assert_eq!(sets[0].cache_entries(), 0);
    session.ledger().set_system_pressure(false);
    std::thread::sleep(Duration::from_millis(1));
    session.ledger().set_limits(limits(u64::MAX)).unwrap();
    while session.ledger().pressure().is_some() {}
    assert_eq!(layout(&mut sets[0]), first);
    assert!(sets[0].cache_entries() > 0);
    sets.remove(0);
    let usage = session.ledger().usage();
    assert_eq!(usage.category(Category::Fonts), size);
    sets.clear();
    assert_eq!(session.ledger().usage().category(Category::Fonts), 0);
    Ok(())
}

// An uncompressed 24-bit bitmap.
fn bitmap(width: u32, height: u32, shade: u8) -> Vec<u8> {
    let stride = (width * 3).next_multiple_of(4);
    let size = stride * height;
    let mut bytes = b"BM".to_vec();
    for value in [
        54 + size,
        0,
        54,
        40,
        width,
        height,
        1 | (24 << 16),
        0,
        size,
        0,
        0,
        0,
        0,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.resize(bytes.len() + size as usize, shade);
    bytes
}

#[test]
fn frames_and_tiles_return_their_pixels_and_pictures_decode_in_one_buffer() -> Result<()> {
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let doc = session.document(id)?;
    let mut pictures = Vec::new();
    let inserted = doc.edit(doc.snapshot()?.version(), |tx| {
        for index in 0..4u8 {
            let data = picture_data(bitmap(256, 128, index * 60).into())
                .map_err(|_| ModelError::InvalidLocation)?;
            pictures.push(tx.insert(Object::Drawing(Drawing {
                left_emu: i64::from(index) * 20 * EMU_PER_LOGICAL_PX,
                top_emu: 0,
                width_emu: 16 * EMU_PER_LOGICAL_PX as u64,
                height_emu: 8 * EMU_PER_LOGICAL_PX as u64,
                shape: Shape::Picture(Picture {
                    data,
                    crop: Crop::default(),
                    alt_text: String::new(),
                }),
            }))?);
        }
        Ok(())
    })?;
    let unit = EMU_PER_LOGICAL_PX as u64;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(80 * unit).unwrap(),
        content_height_emu: NonZeroU64::new(8 * unit).unwrap(),
    };
    let draws: Vec<_> = pictures
        .iter()
        .map(|&id| Draw::Drawing {
            id,
            angle: 0,
            rgba: [255; 4],
        })
        .collect();
    let viewport = Viewport::new(80, 8, 1., 1.).unwrap();
    let mut view = session.attach_view(id, layout)?;
    let before = session.ledger().usage();
    let frame = session.frame(&mut view, viewport, &draws).unwrap();
    let usage = session.ledger().usage();
    let texture = 16 * 8 * 4;
    assert_eq!(usage.category(Category::Tiles), 4 * texture);
    assert_eq!(usage.category(Category::Decode), 0);
    // Four pictures of 128 KiB each went through one decode buffer.
    let decoded = 256 * 128 * 4;
    assert!(
        usage.peak <= before.bytes + decoded + 4 * texture,
        "{usage:?}"
    );
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 80,
        height: 8,
    };
    let tile = frame.paint(area, 80 * 8 * 4).unwrap();
    assert_eq!(&tile.pixels()[..4], &[0, 0, 0, 255]);
    assert_eq!(&tile.pixels()[60 * 4..60 * 4 + 4], &[180, 180, 180, 255]);
    let painted = 80 * 8 * 4;
    assert_eq!(
        session.ledger().usage().category(Category::Tiles),
        4 * texture + painted
    );
    let used = session.ledger().usage().bytes;
    session.ledger().set_limits(limits(used)).unwrap();
    assert_eq!(
        frame.paint(area, 80 * 8 * 4).unwrap_err(),
        RenderError::Memory(MemoryError::Limit(Exceeded {
            quota: Quota::Process,
            category: Category::Tiles,
            limit: used,
            before: used,
            after: used + painted,
        }))
    );
    drop((tile, frame));
    assert_eq!(session.ledger().usage().bytes, before.bytes);
    drop(inserted);
    session.close(id)?;
    settled(&session);
    Ok(())
}

#[test]
fn a_calculator_gives_its_index_back_under_pressure_and_rebuilds_the_same_results() -> Result<()> {
    let mut session = Session::default();
    let id = session.create(XLSX)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let table = blank.model().order()[0];
    let at = |row, column| CellAddress { table, row, column };
    let filled = doc.edit(blank.version(), |tx| {
        for row in 0..512 {
            set_value(tx, at(row, 0), CellValue::Number(f64::from(row)))?;
            let formula = format!("=A{}*2+1", row + 1);
            set_value(tx, at(row, 1), CellValue::Formula(formula))?;
        }
        Ok(())
    })?;
    let mut calculator = Calculator::default();
    calculator.parallelism = NonZeroUsize::new(4);
    let index = || session.ledger().usage().category(Category::Index);
    let empty = index();
    let report = calculator
        .calculate(doc, filled.version(), Command::Edit, CONTEXT)
        .unwrap();
    assert_eq!(report.blocks.max_threads, 4);
    // One filled column is charged as a whole, far below a tree entry for each formula.
    assert!(index() > empty && index() < empty + 512 * 64);
    let expected: Vec<_> = report
        .snapshot
        .calculated_cells()
        .map(|(c, v)| (c, v.clone()))
        .collect();
    assert_eq!(expected.len(), 512);

    session.ledger().set_system_pressure(true);
    let changed = doc.edit(report.snapshot.version(), |tx| {
        set_value(tx, at(0, 0), CellValue::Number(0.))?;
        set_value(tx, at(1, 0), CellValue::Number(1.5))
    })?;
    let report = calculator
        .calculate(doc, changed.version(), Command::Edit, CONTEXT)
        .unwrap();
    assert_eq!(index(), empty);
    let report = calculator
        .calculate(doc, report.snapshot.version(), Command::Full, CONTEXT)
        .unwrap();
    assert!(report.rebuilt);
    assert_eq!(report.blocks.max_threads, 2);
    let actual: Vec<_> = report
        .snapshot
        .calculated_cells()
        .map(|(c, v)| (c, v.clone()))
        .collect();
    assert_eq!(actual[0], expected[0]);
    assert_ne!(actual[1], expected[1]);
    assert_eq!(actual[2..], expected[2..]);
    session.ledger().set_system_pressure(false);

    // A calculation without room fails by itself and leaves the workbook as it was.
    let current = report.snapshot;
    let used = session.ledger().usage().bytes;
    session.ledger().set_limits(limits(used)).unwrap();
    let refused = calculator.calculate(doc, current.version(), Command::Full, CONTEXT);
    assert!(matches!(
        refused.err(),
        Some(eoc::table::calculation::Error::Model(ModelError::Memory(_)))
    ));
    assert_eq!(doc.snapshot()?.version(), current.version());
    assert_eq!(index(), empty);
    session.ledger().set_limits(Limits::default()).unwrap();
    let (_, plan) = session
        .prepare_workbook_save(
            current.version(),
            SaveTarget::NewFile,
            &mut calculator,
            CONTEXT,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(matches!(plan, eoc::SavePlan::Write(_)));
    Ok(())
}

#[test]
fn a_source_file_that_is_cut_short_after_opening_does_not_change_the_document() -> Result<()> {
    let bytes = document(50)?;
    let path = std::env::temp_dir().join(format!("eoc-memory-{}.docx", std::process::id()));
    let mut file = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(&bytes)?;
    let kept = file.try_clone()?;
    let mut session = Session::default();
    let id = session.open_first(
        Source {
            file: &kept,
            credential: None,
        },
        1,
    )?;
    file.set_len(100)?;
    file.seek(SeekFrom::Start(0))?;
    // Reading goes through a private copy, so the rest still loads and only the source check fails.
    while let Some(batch) = session.prepare_load(id, 20)? {
        session.publish_load(id, batch)?;
    }
    let snapshot = session.document(id)?.snapshot()?;
    assert_eq!(snapshot.model().order().len(), 51);
    assert_eq!(
        session.check_source(id, &file),
        Err(FileError::SourceChanged)
    );
    assert_eq!(
        session.encode(&snapshot, SaveTarget::Original),
        Err(FileError::SourceChanged)
    );
    let copy = session.encode(&snapshot, SaveTarget::NewFile)?;
    assert!(Session::default().open_bytes(&copy).is_ok());
    drop(snapshot);
    session.close(id)?;
    settled(&session);
    drop((file, kept));
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn saving_under_any_limit_names_the_quota_and_keeps_the_edit() -> Result<()> {
    let text = document(200)?;
    let mut author = Session::default();
    let id = author.create(FileFormat::Pptx(Conformance::Transitional))?;
    let blank = author.document(id)?.snapshot()?;
    let deck = author.encode(&blank, SaveTarget::NewFile)?;
    for (data, name) in [(BOOK, "xlsx"), (&text, "docx"), (&deck, "pptx")] {
        let mut session = Session::default();
        let id = session.open_bytes(data)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let edited = doc.edit(base.version(), |tx| {
            if name == "xlsx" {
                let table = base.model().sheet_by_name("Pivot").unwrap();
                let at = CellAddress {
                    table,
                    row: 900,
                    column: 40,
                };
                set_value(tx, at, CellValue::Number(5.))
            } else if name == "docx" {
                tx.insert(Object::Paragraph("unsaved".into())).map(drop)
            } else {
                tx.insert(Object::Drawing(Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 1_000_000,
                    height_emu: 1_000_000,
                    shape: Shape::Rectangle,
                }))
                .map(drop)
            }
        })?;
        let expected = session.encode(&edited, SaveTarget::NewFile)?;
        let used = session.ledger().usage().bytes;
        let step = expected.len() as u64 / 2;
        let mut refused = 0;
        let saved = loop {
            let limit = used + refused * step;
            session.ledger().set_limits(limits(limit)).unwrap();
            match session.encode(&edited, SaveTarget::NewFile) {
                Ok(saved) => break saved,
                Err(
                    FileError::Memory(MemoryError::Limit(error))
                    | FileError::Model(ModelError::Memory(MemoryError::Limit(error))),
                ) => assert_eq!(
                    (error.quota, error.limit),
                    (Quota::Process, limit),
                    "{name}"
                ),
                Err(error) => panic!("{name} {limit}: {error:?}"),
            }
            assert_eq!(session.ledger().usage().bytes, used, "{name}");
            assert!(doc.is_modified()? && doc.can_undo(edited.version())?);
            refused += 1;
            assert!(refused < 2000, "{name}");
        };
        assert!(refused > 3, "{name} {refused}");
        assert_eq!(saved, expected, "{name}");
    }
    Ok(())
}

#[test]
fn a_full_ledger_still_recalculates_and_saves_an_edited_workbook() -> Result<()> {
    let mut session = Session::default();
    let id = session.create(XLSX)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let table = blank.model().order()[0];
    let at = |row, column| CellAddress { table, row, column };
    let edited = doc.edit(blank.version(), |tx| {
        for row in 0..100 {
            set_value(tx, at(row, 0), CellValue::Number(2.))?;
            set_value(
                tx,
                at(row, 1),
                CellValue::Formula(format!("=A{}*3", row + 1)),
            )?;
        }
        Ok(())
    })?;
    let used = session.ledger().usage().bytes;
    let full = |reserved| Limits {
        reserved,
        high: used,
        low: used,
        ..limits(used + reserved)
    };
    session.ledger().set_limits(full(1 << 20)).unwrap();
    let mut calculator = Calculator::default();
    let refused = calculator.calculate(doc, edited.version(), Command::Edit, CONTEXT);
    assert!(matches!(
        refused.err(),
        Some(eoc::table::calculation::Error::Model(ModelError::Memory(_)))
    ));
    assert_eq!(doc.snapshot()?.version(), edited.version());
    let (report, plan) = session
        .prepare_workbook_save(
            edited.version(),
            SaveTarget::NewFile,
            &mut calculator,
            CONTEXT,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(report.snapshot.calculated_cells().count(), 100);
    let eoc::SavePlan::Write(bytes) = plan else {
        panic!("nothing to write")
    };
    let mut check = Session::default();
    let copy = check.open_bytes(&bytes)?;
    let model = check.document(copy)?.snapshot()?;
    let sheet = model.model().order()[0];
    let last = CellAddress {
        table: sheet,
        row: 99,
        column: 1,
    };
    assert_eq!(
        model.model().formula_cache(last),
        Some(&eoc::model::CalculatedValue::Number(6.))
    );
    Ok(())
}
