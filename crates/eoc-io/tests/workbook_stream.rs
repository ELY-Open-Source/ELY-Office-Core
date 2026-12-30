use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::rc::Rc;

use eoc_io::{
    Conformance::{Strict, Transitional},
    Error,
    FileFormat::{self, Ods, Xlsx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    Package, Result, StreamPhase, StreamProgress,
};
use eoc_model::{
    CellAddress, CellValue, Document, Object, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    edit::set_value,
    workbook::{add_sheet, table},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const FORMATS: [FileFormat; 6] = [
    Xlsx(Strict),
    Xlsx(Transitional),
    Ods(V1_2),
    Ods(V1_3),
    Ods(V1_4),
    Ods(V1_4Extended),
];
const PAIR: [FileFormat; 2] = [Xlsx(Strict), Ods(V1_4)];
const BLOCK: usize = 64 * 1024;
const ROWS: u32 = 96;
const DATA: &str = "初版往返校验文本";
const EXTRA: &str = "custom/EOC.bin";

fn text(index: u32) -> String {
    format!("{index}{}", DATA.repeat(96))
}

fn source(format: FileFormat) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(format)?;
    let start = doc.snapshot()?;
    let mut data = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS)?;
    data.set_value(0, 0, CellValue::Number(7.))?;
    data.set_value(0, 2, CellValue::Formula("=A1*3".into()))?;
    for row in 0..ROWS {
        data.set_value(row, 1, CellValue::Text(text(row)))?;
    }
    let changed = doc.edit(start.version(), |tx| {
        let id = add_sheet(tx, "Data")?;
        tx.replace(id, Object::Table(data))
    })?;
    package.encode(&changed)
}

fn check(doc: &Document, expected: f64) -> Result<()> {
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    assert_eq!(model.order().len(), 2);
    let sheet = table(model, model.order()[1])?;
    assert_eq!(sheet.value(0, 0), CellValue::Number(expected));
    assert_eq!(sheet.formula(0, 2), Some("=A1*3"));
    for index in [0, ROWS / 2, ROWS - 1] {
        assert_eq!(sheet.value(index, 1), CellValue::Text(text(index)));
    }
    assert_eq!(sheet.cells().count(), ROWS as usize + 2);
    Ok(())
}

fn edit(doc: &Document) -> Result<Snapshot> {
    let current = doc.snapshot()?;
    let at = CellAddress {
        table: current.model().order()[1],
        row: 0,
        column: 0,
    };
    Ok(doc.edit(current.version(), |tx| {
        set_value(tx, at, CellValue::Number(11.))
    })?)
}

fn contents(bytes: &[u8]) -> Result<(usize, usize)> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut names = zip.comment().len();
    let mut payload = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i)?;
        payload += entry.size() as usize;
        names += entry.name_raw().len();
    }
    Ok((names, payload))
}

type Trace = Rc<RefCell<Vec<StreamProgress>>>;

fn record(trace: &Trace) -> impl FnMut(StreamProgress) -> bool + 'static {
    let events = trace.clone();
    move |progress| {
        events.borrow_mut().push(progress);
        false
    }
}

fn measured(trace: &Trace, phase: StreamPhase) -> StreamProgress {
    let events = trace.borrow();
    let mut previous = StreamProgress::default();
    let mut blocks = 0;
    for &event in events.iter() {
        assert_eq!(event.checkpoints, previous.checkpoints + 1);
        assert!(event.peaks.index_bytes >= previous.peaks.index_bytes);
        assert!(event.peaks.decoded_bytes >= previous.peaks.decoded_bytes);
        assert!(event.peaks.model_bytes >= previous.peaks.model_bytes);
        assert_eq!(event.peaks.temporary_bytes, 0);
        let read = event.read_bytes - previous.read_bytes;
        let written = event.written_bytes - previous.written_bytes;
        assert!(read <= BLOCK && written <= BLOCK);
        if read != 0 {
            assert_eq!(event.phase, StreamPhase::Decode);
        }
        if written != 0 {
            assert_eq!(event.phase, StreamPhase::Encode);
        }
        if event.phase == phase && (read == BLOCK || written == BLOCK) {
            blocks += 1;
        }
        previous = event;
    }
    assert!(blocks >= 3);
    previous
}

#[test]
fn byte_counts_follow_real_archive_payloads_and_edited_cells_in_all_six_formats() -> Result<()> {
    for format in FORMATS {
        let bytes = source(format)?;
        let (names, payload) = contents(&bytes)?;
        let opening = Trace::default();
        let (package, doc) = Package::open_workbook(&bytes, None, record(&opening))?;
        let loaded = measured(&opening, StreamPhase::Decode);
        assert_eq!(loaded.read_bytes, payload);
        assert_eq!(loaded.written_bytes, 0);
        assert!(loaded.peaks.index_bytes > names);
        assert_eq!(loaded.peaks.decoded_bytes, payload);
        let text_bytes = (0..ROWS).map(|r| text(r).len()).sum::<usize>();
        assert!(loaded.peaks.model_bytes >= text_bytes);
        assert!(loaded.peaks.model_bytes < 2 * text_bytes);
        check(&doc, 7.)?;
        let changed = edit(&doc)?;
        let writing = Trace::default();
        let output = package.encode_workbook(&changed, record(&writing))?;
        let written = measured(&writing, StreamPhase::Encode);
        assert_eq!(written.phase, StreamPhase::Verify);
        assert_eq!(written.read_bytes, 0);
        let (_, plain) = contents(&output)?;
        assert_eq!(written.written_bytes, plain);
        assert_eq!(written.peaks.decoded_bytes, payload.max(plain));
        assert!(written.peaks.model_bytes >= text_bytes);
        assert_eq!(doc.snapshot()?.version(), changed.version());
        assert!(doc.needs_write(&changed)?);
        let (_, reopened) = Package::open(&output)?;
        check(&reopened, 11.)?;
    }
    Ok(())
}

#[test]
fn cancelling_decode_model_encode_and_final_verification_never_publishes_an_output() -> Result<()> {
    for format in PAIR {
        let data = source(format)?;
        for phase in [StreamPhase::Index, StreamPhase::Decode, StreamPhase::Model] {
            let result = Package::open_workbook(&data, None, move |p| {
                p.phase == phase
                    && match phase {
                        StreamPhase::Index => p.peaks.index_bytes > 0,
                        StreamPhase::Decode => p.read_bytes >= BLOCK,
                        StreamPhase::Model => p.peaks.model_bytes >= BLOCK,
                        _ => false,
                    }
            });
            assert!(matches!(result, Err(Error::Cancelled)), "{phase:?}");
        }
        let (package, doc) = Package::open_workbook(&data, None, |_| false)?;
        let changed = edit(&doc)?;
        let progress = package.load_progress();
        let complete = Trace::default();
        let expected = package.encode_workbook(&changed, record(&complete))?;
        let events = complete.borrow();
        let last = events.last().unwrap().checkpoints;
        let middle = events
            .iter()
            .find(|p| p.written_bytes >= BLOCK)
            .unwrap()
            .checkpoints;
        let verifying = events
            .iter()
            .filter(|p| p.phase == StreamPhase::Verify)
            .nth(2)
            .unwrap()
            .checkpoints;
        for target in [middle, verifying, last] {
            let result = package.encode_workbook(&changed, move |p| p.checkpoints == target);
            assert_eq!(result, Err(Error::Cancelled));
            assert_eq!(package.load_progress(), progress);
            assert_eq!(doc.snapshot()?.version(), changed.version());
            assert!(doc.can_undo(changed.version())?);
            assert!(doc.needs_write(&changed)?);
        }
        let retry = package.encode_workbook(&changed, |_| false)?;
        assert_eq!(retry, expected);
        check(&Package::open(&retry)?.1, 11.)?;
    }
    Ok(())
}

#[test]
fn cancelled_second_batch_is_retryable_and_only_publish_warms_the_source_cache() -> Result<()> {
    for format in PAIR {
        let bytes = source(format)?;
        let first = Trace::default();
        let (mut package, doc) = Package::open_workbook(&bytes, Some(1), record(&first))?;
        let baseline = first.borrow().last().unwrap().peaks;
        let progress = package.load_progress();
        assert_eq!(progress.body.loaded, 1);
        assert_eq!(progress.body.total, 2);
        let previous = doc.snapshot()?;
        let interrupted = package.prepare_workbook_load(1, move |p| match format {
            Xlsx(_) => p.phase == StreamPhase::Decode && p.read_bytes >= BLOCK,
            _ => p.phase == StreamPhase::Model && p.peaks.model_bytes > baseline.model_bytes,
        });
        assert!(matches!(interrupted, Err(Error::Cancelled)));
        assert_eq!(package.load_progress(), progress);
        assert_eq!(doc.snapshot()?.version(), previous.version());
        assert_eq!(previous.model().order().len(), 1);
        let retry = Trace::default();
        let batch = package.prepare_workbook_load(1, record(&retry))?.unwrap();
        assert_eq!(package.load_progress(), progress);
        let complete = retry.borrow().last().copied().unwrap();
        assert!(complete.peaks.model_bytes >= baseline.model_bytes + BLOCK);
        if matches!(format, Xlsx(_)) {
            assert!(complete.read_bytes > BLOCK);
        }
        package.publish_load(&doc, batch)?;
        assert_eq!(package.load_progress().body.loaded, 2);
        check(&doc, 7.)?;
        assert!(package.prepare_workbook_load(1, |_| false)?.is_none());
        let count = Trace::default();
        Package::open_workbook(&bytes, None, record(&count))?;
        assert_eq!(
            complete.peaks.model_bytes,
            count.borrow().last().unwrap().peaks.model_bytes
        );
    }
    Ok(())
}

fn with_opaque_part(bytes: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(bytes))?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..source.len() {
        zip.raw_copy_file(source.by_index(i)?)?;
    }
    zip.start_file(EXTRA, SimpleFileOptions::default())?;
    zip.write_all(data)?;
    Ok(zip.finish()?.into_inner())
}

#[test]
fn cancelled_lazy_reads_during_copy_do_not_cache_the_cancellation_or_a_partial_payload()
-> Result<()> {
    let payload: Vec<_> = (0..BLOCK * 3 + 19).map(|i| i as u8).collect();
    for format in PAIR {
        let data = with_opaque_part(&source(format)?, &payload)?;
        let (package, doc) = Package::open_workbook(&data, Some(2), |_| false)?;
        assert!(package.parts().any(|p| p.name == EXTRA && !p.loaded));
        let snapshot = doc.snapshot()?;
        let before = package.load_progress();
        let attempt = package.encode_workbook(&snapshot, |p| {
            p.phase == StreamPhase::Decode && p.read_bytes >= BLOCK
        });
        assert_eq!(attempt, Err(Error::Cancelled));
        assert_eq!(package.load_progress(), before);
        let complete = package.encode_workbook(&snapshot, |_| false)?;
        let mut archive = ZipArchive::new(Cursor::new(complete))?;
        let mut preserved = Vec::new();
        archive.by_name(EXTRA)?.read_to_end(&mut preserved)?;
        assert_eq!(preserved, payload);
        assert_eq!(package.part(EXTRA)?, payload);
    }
    Ok(())
}

#[test]
fn file_position_survives_observer_cancellation_unwind_and_success() -> Result<()> {
    let mut file = File::open(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/analysis.xlsx"
    ))?;
    let position = file.seek(SeekFrom::Start(7))?;
    let result = Package::open_workbook_file(&file, None, None, |p| p.checkpoints == 2);
    assert!(matches!(result, Err(Error::Cancelled)));
    assert_eq!(file.stream_position()?, position);
    let panic = std::panic::catch_unwind(|| {
        let _ = Package::open_workbook_file(&file, None, None, |p| {
            assert_ne!(p.checkpoints, 2);
            false
        });
    });
    assert!(panic.is_err());
    assert_eq!(file.stream_position()?, position);
    let (package, doc) = Package::open_workbook_file(&file, None, None, |_| false)?;
    assert!(doc.snapshot()?.model().sheet_by_name("Pivot").is_some());
    package.check_source(&file)?;
    assert_eq!(file.stream_position()?, position);
    Ok(())
}

#[test]
fn observer_reentry_and_independent_threads_do_not_share_progress_or_cancellation() -> Result<()> {
    let bytes = source(Xlsx(Transitional))?;
    let nested = bytes.clone();
    let seen = Rc::new(Cell::new(false));
    let done = seen.clone();
    let (_, opened) = Package::open_workbook(&bytes, None, move |p| {
        if p.phase == StreamPhase::Decode && !done.replace(true) {
            assert!(Package::open(&nested).is_ok());
            let inner = Package::open_workbook(&nested, None, |step| step.checkpoints == 1);
            assert!(matches!(inner, Err(Error::Cancelled)));
        }
        false
    })?;
    assert!(seen.get());
    check(&opened, 7.)?;
    std::thread::scope(|scope| {
        let interrupted = scope.spawn(|| {
            matches!(
                Package::open_workbook(&bytes, None, |p| p.read_bytes >= BLOCK),
                Err(Error::Cancelled)
            )
        });
        let ordinary = scope.spawn(|| Package::open(&bytes).is_ok());
        assert!(interrupted.join().unwrap());
        assert!(ordinary.join().unwrap());
    });
    assert!(matches!(
        Package::open_workbook(&bytes, Some(0), |_| false),
        Err(Error::InvalidRange)
    ));
    let (docx, doc) = Package::create(FileFormat::Docx(Strict))?;
    assert_eq!(
        docx.encode_workbook(&doc.snapshot()?, |_| false),
        Err(Error::Unsupported)
    );
    Ok(())
}
