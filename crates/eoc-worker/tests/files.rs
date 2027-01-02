#[allow(dead_code)]
#[path = "common/paper.rs"]
mod paper;

use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::Arc;

use eoc::desk::{Answer, Basis, Command, Operation, Query, Question};
use eoc::model::{
    CellAddress, CellValue, Crop, Drawing, EMU_PER_LOGICAL_PX, ModelError, Object, Picture, Shape,
};
use eoc::render::{ImageError, picture_data};
use eoc::{Conformance, Credential, FileError, FileFormat, SaveTarget, Session};
use eoc_worker::{
    CommitState, DocumentHandle, Error, ErrorCode, Exceeded, Limits, Quota, SessionHandle, Start,
    Surface, Worker, local_handshake,
};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

#[derive(Debug)]
#[expect(dead_code, reason = "shown when a test fails")]
struct Failure(String);

type Result<T = ()> = std::result::Result<T, Failure>;

macro_rules! failures {
    ($($error:ty),+) => {$(
        impl From<$error> for Failure {
            fn from(error: $error) -> Self {
                Self(format!("{error:?}"))
            }
        }
    )+};
}

failures!(
    Error,
    Exceeded,
    eoc_worker::Failure,
    FileError,
    ModelError,
    ZipError,
    std::io::Error,
    std::string::FromUtf8Error
);

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"/>"#;
const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
const PPTX: FileFormat = FileFormat::Pptx(Conformance::Transitional);
const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("eoc-{name}-{}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn file(&self, name: &str, bytes: &[u8]) -> std::io::Result<File> {
        let path = self.0.join(name);
        fs::write(&path, bytes)?;
        File::open(path)
    }

    fn scratch(&self, bytes: &[u8]) -> std::io::Result<File> {
        let path = self.0.join("scratch");
        fs::write(&path, bytes)?;
        File::options().read(true).write(true).open(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("stage=test_cleanup os={:?}", error.raw_os_error());
        }
    }
}

fn blank(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok(session.encode(&snapshot, SaveTarget::NewFile)?)
}

fn slides() -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(PPTX)?;
    let document = session.document(id)?;
    let edited = document.edit(document.snapshot()?.version(), |tx| {
        tx.insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 40 * EMU_PER_LOGICAL_PX as u64,
            height_emu: 30 * EMU_PER_LOGICAL_PX as u64,
            shape: Shape::Picture(Picture {
                data: picture_data(SVG.into()).unwrap(),
                crop: Crop::default(),
                alt_text: String::new(),
            }),
        }))?;
        Ok(())
    })?;
    Ok(session.encode(&edited, SaveTarget::NewFile)?)
}

fn workbook(rows: u32, value: impl Fn(u32) -> CellValue) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(XLSX)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let sheet = start.model().order()[0];
    let edited = document.edit(start.version(), |tx| {
        for row in 0..rows {
            let at = CellAddress {
                table: sheet,
                row,
                column: 0,
            };
            eoc::table::edit::set_value(tx, at, value(row))?;
        }
        Ok(())
    })?;
    Ok(session.encode(&edited, SaveTarget::NewFile)?)
}

/// Copies a package, lets the caller replace part bytes and appends further parts.
fn repack(
    bytes: &[u8],
    change: impl Fn(&str, Vec<u8>) -> Vec<u8>,
    extra: &[(String, Vec<u8>)],
) -> Result<Vec<u8>> {
    let mut input = ZipArchive::new(Cursor::new(bytes))?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for index in 0..input.len() {
        let mut file = input.by_index(index)?;
        let name = file.name()?.into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        output.start_file(&name, options.compression_method(file.compression()))?;
        output.write_all(&change(&name, data))?;
    }
    for (name, data) in extra {
        output.start_file(name, options)?;
        output.write_all(data)?;
    }
    Ok(output.finish()?.into_inner())
}

fn start() -> std::result::Result<Worker, Error> {
    Worker::start(
        Path::new(env!("CARGO_BIN_EXE_eoc-worker")),
        Start::OnDemand,
        local_handshake(),
    )
}

fn lowered(quota: Quota, value: u64) -> Limits {
    let mut limits = Limits::default();
    limits.set(quota, value).unwrap();
    limits
}

fn refused<T>(result: std::result::Result<T, eoc_worker::Failure>, expected: Exceeded) {
    let failure = result.err().expect("a refusal");
    assert_eq!(failure.code, ErrorCode::ResourceLimit);
    assert_eq!(failure.quota, Some(expected));
    assert_eq!(failure.commit, CommitState::NotCommitted);
}

/// A second session whose document must stay editable and savable after every refusal.
struct Peer {
    session: SessionHandle,
    document: DocumentHandle,
    size: u64,
}

impl Peer {
    fn open(worker: &mut Worker, folder: &Folder) -> Result<Self> {
        let session = worker.open_session()?;
        let document = worker.open_file(session, &folder.file("peer", &blank(DOCX)?)?)?;
        let size = worker
            .save_file(session, document, 0, &folder.scratch(b"")?)?
            .bytes;
        Ok(Self {
            session,
            document,
            size,
        })
    }

    fn check(&self, worker: &mut Worker, folder: &Folder) -> Result {
        let scratch = folder.scratch(b"")?;
        let saved = worker.save_file(self.session, self.document, 0, &scratch)?;
        assert_eq!((saved.revision, saved.bytes), (0, self.size));
        assert_eq!(scratch.metadata()?.len(), self.size);
        Ok(())
    }
}

#[test]
fn granted_handles_open_and_save_without_changing_the_source() -> Result {
    let folder = Folder::new("grant")?;
    let bytes = workbook(3, |row| CellValue::Text(format!("row {row}")))?;
    let mut source = folder.file("source", &bytes)?;
    source.seek(SeekFrom::Start(5))?;
    let mut worker = start()?;
    let session = worker.open_session()?;
    let other = worker.open_session()?;
    let document = worker.open_file(session, &source)?;
    assert_eq!(source.stream_position()?, 5);

    let scratch = folder.scratch(b"previous output that is longer than nothing")?;
    for (owner, revision, stale) in [(session, 1, true), (other, 0, false)] {
        match worker.save_file(owner, document, revision, &scratch) {
            Err(error) if error.code == ErrorCode::StaleRevision => assert!(stale),
            Err(error) if error.code == ErrorCode::InvalidHandle => assert!(!stale),
            result => panic!("{result:?}"),
        }
        assert_eq!(scratch.metadata()?.len(), 43);
    }
    let saved = worker.save_file(session, document, 0, &scratch)?;
    let output = fs::read(folder.0.join("scratch"))?;
    assert_eq!(saved.bytes, output.len() as u64);
    let mut check = Session::default();
    let id = check.open_bytes(&output)?;
    let snapshot = check.document(id)?.snapshot()?;
    let Object::Table(sheet) = snapshot.model().object(snapshot.model().order()[0])? else {
        panic!("sheet");
    };
    assert_eq!(sheet.value(2, 0), CellValue::Text("row 2".into()));
    assert_eq!(fs::read(folder.0.join("source"))?, bytes);

    let read_only = folder.file("locked", b"kept")?;
    assert!(worker.save_file(session, document, 0, &read_only).is_err());
    assert_eq!(fs::read(folder.0.join("locked"))?, b"kept");
    Ok(())
}

#[test]
fn a_document_just_above_a_limit_is_refused_and_every_other_session_can_save() -> Result {
    let folder = Folder::new("limits")?;
    let mut worker = start()?;
    let peer = Peer::open(&mut worker, &folder)?;
    let session = worker.open_session()?;
    let nested = format!("={}1{}", "ABS(".repeat(9), ")".repeat(9));
    let mut generation = 0;
    let book = workbook(1, |_| CellValue::Formula(nested.clone()))?;
    for (quota, bytes, expected) in [
        (Quota::ExpandedBytes, blank(DOCX)?, None),
        (Quota::RelationDepth, slides()?, None),
        (Quota::XmlDepth, slides()?, None),
        (Quota::ImagePixels, slides()?, Some(1200)),
        (Quota::FormulaDepth, book, Some(9)),
    ] {
        let source = folder.file("source", &bytes)?;
        worker.set_limits(session, Limits::default())?;
        worker.open_file(session, &source)?;
        let used = worker.quotas(session)?.last_task.used.get(quota);
        assert!(used > 1, "{quota:?}");
        if let Some(expected) = expected {
            assert_eq!(used, expected, "{quota:?}");
        }
        for limit in [used + 1, used] {
            worker.set_limits(session, lowered(quota, limit))?;
            let document = worker.open_file(session, &source)?;
            let report = worker.quotas(session)?;
            assert_eq!(report.limits.get(quota), limit);
            assert_eq!(report.last_task.used.get(quota), used);
            assert_eq!(report.last_task.exceeded, None);
            worker.close_document(session, document)?;
        }
        worker.set_limits(session, lowered(quota, used - 1))?;
        let expected = Exceeded {
            quota,
            limit: used - 1,
            requested: used,
        };
        refused(worker.open_file(session, &source), expected);
        assert_eq!(worker.quotas(session)?.last_task.exceeded, Some(expected));
        // Bytes shared over the link run under the same limits.
        generation += 1;
        let shared = worker.share(session, 1, generation, &Arc::new(bytes))?;
        refused(worker.open_document(session, &shared), expected);
        worker.set_limits(session, lowered(quota, used))?;
        let document = worker.open_document(session, &shared)?;
        assert_eq!(worker.quotas(session)?.last_task.used.get(quota), used);
        worker.close_document(session, document)?;
        peer.check(&mut worker, &folder)?;
    }
    Ok(())
}

#[test]
fn pictures_of_a_view_stop_at_the_pixel_limit_and_name_it() -> Result {
    let mut worker = start()?;
    let session = worker.open_session()?;
    let document = worker.create_document(session, DOCX)?;
    let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    let font = worker.share(session, 1, 1, &Arc::new(font.to_vec()))?;
    worker.attach_font(session, document, &font)?;
    for (view, size) in (1..).zip([(10, 9), (10, 10), (10, 11), (4096, 4097)]) {
        paper::attach(&mut worker, session, document, view, size)?;
    }
    let none = Surface::default();
    let quota = Quota::ImagePixels;
    worker.set_limits(session, lowered(quota, 100))?;
    for (view, accepted) in [(1, true), (2, true), (3, false)] {
        let result = worker.paint(session, document, view, 0, &none);
        if accepted {
            assert!(result.is_ok());
        } else {
            let requested = 110;
            refused(
                result,
                Exceeded {
                    quota,
                    limit: 100,
                    requested,
                },
            );
        }
    }
    // One picture of a view is smaller than the largest image a document may contain.
    worker.set_limits(session, Limits::default())?;
    let limit = eoc_worker::MAX_FRAME_PIXEL_BYTES as u64 / 4;
    let result = worker.paint(session, document, 4, 0, &none);
    refused(
        result,
        Exceeded {
            quota,
            limit,
            requested: 4096 * 4097,
        },
    );
    Ok(())
}

#[test]
fn lent_files_work_across_a_replaced_link_and_are_not_kept_open() -> Result {
    let folder = Folder::new("relink")?;
    let mut worker = start()?;
    let peer = Peer::open(&mut worker, &folder)?;
    let session = worker.open_session()?;
    let bytes = slides()?;
    for round in 0..20 {
        let source = folder.file("source", &bytes)?;
        let document = worker.open_file(session, &source)?;
        worker.disconnect()?;
        if round % 2 == 0 {
            worker.reconnect()?;
        }
        let scratch = folder.scratch(b"")?;
        let saved = worker.save_file(session, document, 0, &scratch)?;
        assert_eq!(scratch.metadata()?.len(), saved.bytes);
        worker.close_document(session, document)?;
        drop((source, scratch));
        for name in ["source", "scratch"] {
            let moved = folder.0.join("moved");
            fs::rename(folder.0.join(name), &moved)?;
            // Windows refuses this while any process still has the file open.
            fs::remove_file(&moved)?;
            assert!(!moved.exists());
        }
    }
    peer.check(&mut worker, &folder)?;
    Ok(worker.shutdown()?)
}

#[test]
fn output_above_the_scratch_limit_leaves_the_granted_file_untouched() -> Result {
    let folder = Folder::new("scratch")?;
    let mut worker = start()?;
    let peer = Peer::open(&mut worker, &folder)?;
    let session = worker.open_session()?;
    let document = worker.open_file(session, &folder.file("source", &slides()?)?)?;
    let size = worker
        .save_file(session, document, 0, &folder.scratch(b"")?)?
        .bytes;
    for limit in [size + 1, size] {
        worker.set_limits(session, lowered(Quota::ScratchBytes, limit))?;
        let scratch = folder.scratch(b"")?;
        let saved = worker.save_file(session, document, 0, &scratch)?;
        assert_eq!((saved.bytes, scratch.metadata()?.len()), (size, size));
        let used = worker.quotas(session)?.last_task.used;
        assert_eq!(used.get(Quota::ScratchBytes), size);
    }
    worker.set_limits(session, lowered(Quota::ScratchBytes, size - 1))?;
    let scratch = folder.scratch(b"previous")?;
    let expected = Exceeded {
        quota: Quota::ScratchBytes,
        limit: size - 1,
        requested: size,
    };
    refused(worker.save_file(session, document, 0, &scratch), expected);
    refused(worker.export(session, document, 0), expected);
    assert_eq!(fs::read(folder.0.join("scratch"))?, b"previous");
    peer.check(&mut worker, &folder)?;
    worker.set_limits(session, Limits::default())?;
    assert_eq!(
        worker.save_file(session, document, 0, &scratch)?.bytes,
        size
    );
    assert_eq!(worker.export(session, document, 0)?.total(), size);
    Ok(())
}

#[test]
fn time_and_memory_stop_a_large_load_but_keep_accepted_edits() -> Result {
    let folder = Folder::new("time")?;
    let mut worker = start()?;
    let peer = Peer::open(&mut worker, &folder)?;
    let session = worker.open_session()?;
    let edited = worker.create_document(session, DOCX)?;
    paper::run(&mut worker, session, edited, &paper::write(0, "kept"))?;
    let count = paper::objects(&mut worker, session, edited, 1)?;
    let book = workbook(20_000, |row| CellValue::Text(format!("value {row}")))?;
    let source = folder.file("source", &book)?;
    let document = worker.open_file(session, &source)?;
    let used = worker.quotas(session)?.last_task.used;
    worker.close_document(session, document)?;
    assert!(used.get(Quota::TaskMillis) > 1);
    for quota in [Quota::TaskMillis, Quota::MemoryBytes] {
        worker.set_limits(session, lowered(quota, 1))?;
        let failure = worker.open_file(session, &source).err().unwrap();
        let error = failure.quota.unwrap();
        assert_eq!(failure.code, ErrorCode::ResourceLimit);
        assert_eq!((error.quota, error.limit), (quota, 1));
        assert!(error.requested > 1);
        peer.check(&mut worker, &folder)?;
        worker.set_limits(session, Limits::default())?;
        assert_eq!(paper::objects(&mut worker, session, edited, 1)?, count);
    }
    let mut limits = Limits::default();
    limits.set(Quota::TaskMillis, Quota::TaskMillis.ceiling())?;
    worker.set_limits(session, limits)?;
    worker.open_file(session, &source)?;
    let undo = paper::request(1, eoc::desk::Command::Undo);
    assert_eq!(paper::run(&mut worker, session, edited, &undo)?, 2);
    Ok(())
}

#[test]
fn platform_defaults_hold_at_their_exact_value() -> Result {
    let folder = Folder::new("defaults")?;
    let mut worker = start()?;
    let session = worker.open_session()?;
    let base = blank(DOCX)?;
    worker.open_file(session, &folder.file("source", &base)?)?;
    let used = worker.quotas(session)?.last_task.used;
    let room = Quota::ExpandedBytes.platform_default() - used.get(Quota::ExpandedBytes);
    for (size, accepted) in [(room, true), (room + 1, false)] {
        // Noise in a small share of the bytes keeps the package below the compression limit.
        let mut data = vec![0; size as usize];
        let mut state = 1u32;
        for byte in &mut data[..size as usize / 64] {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *byte = (state >> 24) as u8;
        }
        let padding = ("customXml/padding.bin".into(), data);
        let bytes = repack(&base, |_, data| data, &[padding])?;
        let opened = worker.open_file(session, &folder.file("source", &bytes)?);
        assert_eq!(opened.is_ok(), accepted);
        let report = worker.quotas(session)?.last_task;
        assert_eq!(
            report.exceeded.map(|e| e.quota),
            (!accepted).then_some(Quota::ExpandedBytes)
        );
    }

    let relations = |target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="next" Type="https://example.invalid/next" Target="{target}"/></Relationships>"#
        )
        .into_bytes()
    };
    for (steps, accepted) in [(15, true), (16, true), (17, false)] {
        let mut extra = Vec::new();
        for step in 1..=steps {
            extra.push((format!("chain/{step}.xml"), b"<x/>".to_vec()));
            if step < steps {
                let next = relations(&format!("{}.xml", step + 1));
                extra.push((format!("chain/_rels/{step}.xml.rels"), next));
            }
        }
        let bytes = repack(
            &base,
            |name, data| {
                if name != "_rels/.rels" {
                    return data;
                }
                String::from_utf8(data)
                    .unwrap()
                    .replace(
                        "</Relationships>",
                        r#"<Relationship Id="chain" Type="https://example.invalid/next" Target="chain/1.xml"/></Relationships>"#,
                    )
                    .into_bytes()
            },
            &extra,
        )?;
        let opened = worker.open_file(session, &folder.file("source", &bytes)?);
        assert_eq!(opened.is_ok(), accepted, "{steps}");
        let used = worker.quotas(session)?.last_task.used;
        assert_eq!(used.get(Quota::RelationDepth), steps);
    }

    for (height, accepted) in [(8191, true), (8192, true), (8193, false)] {
        let svg =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8192" height="{height}"/>"#);
        match picture_data(svg.into_bytes().into()) {
            Ok(data) => assert!(accepted && data.height_px() == height),
            Err(error) => assert!(!accepted && error == ImageError::ResourceLimit),
        }
    }
    Ok(())
}

const CHILD: &str = "EOC_LOG_TEST_CHILD";
/// The last three are keys: of a sealed file, of files that Excel protected, and a wrong one.
const SECRETS: [&str; 7] = [
    "canarybody",
    "canaryname",
    "canaryauthor",
    "canarysecret",
    "test-only-robust",
    "test-only 1",
    "canarykey",
];

/// Opens sealed files and protected sheets with right and wrong keys, whole and damaged.
fn keys(worker: &mut Worker, session: SessionHandle, folder: &Folder) -> Result {
    let key = |text: &str| Credential::new(text.as_bytes().to_vec());
    let sealed = [
        &include_bytes!("../../eoc/tests/robust/corpus/encrypted-ooxml/seed-agile.docx")[..],
        &include_bytes!("../../eoc/tests/robust/corpus/encrypted-odf/seed-argon2.odt")[..],
    ];
    for whole in sealed {
        let mut changed = whole.to_vec();
        let middle = changed.len() / 2;
        changed[middle] ^= 0x40;
        for (bytes, damaged) in [(whole, false), (&changed, true), (&whole[..middle], true)] {
            for (text, right) in [("test-only-robust", true), ("canarykey", false)] {
                let file = folder.file("canaryname", bytes)?;
                let opened = worker.open_protected_file(session, &file, &key(text));
                assert_eq!(opened.is_ok(), right && !damaged);
            }
        }
    }
    let excel = include_bytes!("../../../tests/fixtures/keys/new-ascii.xlsx");
    let damage = |old: &'static str, new: &'static str| {
        repack(
            excel,
            move |name, data| match name {
                "xl/worksheets/sheet1.xml" | "xl/workbook.xml" => String::from_utf8(data)
                    .unwrap()
                    .replace(old, new)
                    .into_bytes(),
                _ => data,
            },
            &[],
        )
    };
    let cases = [
        (excel.to_vec(), true),
        (damage("SHA-512", "canarykey")?, false),
        (damage("altValue=\"", "altValue=\"canarykey!")?, false),
        (
            damage("pinCount=\"100000\"", "pinCount=\"4000000000\"")?,
            false,
        ),
    ];
    for (bytes, whole) in cases {
        let document = worker.open_file(session, &folder.file("canaryname", &bytes)?)?;
        let question = Question {
            basis: Basis::revision(0),
            query: Query::Objects { first: 0, count: 1 },
        };
        let Answer::Objects(objects) = worker.ask(session, document, &question)? else {
            panic!("no list of objects");
        };
        let sheet = objects[0].id;
        for (text, right) in [("canarykey", false), ("Test-only 1", true)] {
            let steps = vec![
                Operation::ProtectSheet {
                    sheet,
                    protect: false,
                    key: Some(key(text)),
                },
                Operation::ProtectStructure {
                    protect: false,
                    key: Some(key(text)),
                },
            ];
            let request = paper::request(0, Command::Transaction(steps));
            let lifted = worker.apply(session, document, &request);
            assert_eq!(lifted.is_ok(), right && whole, "{lifted:?}");
        }
    }
    Ok(())
}

fn hostile_inputs() -> Result {
    let folder = Folder::new("canaryname")?;
    let mut worker = start()?;
    let session = worker.open_session()?;
    let secret = format!("=CANARYBODY(\"{}\")", SECRETS.join(" "));
    let good = workbook(2, |row| match row {
        0 => CellValue::Formula(secret.clone()),
        _ => CellValue::Text(SECRETS.join(" ")),
    })?;
    let document = worker.open_file(session, &folder.file("canaryname", &good)?)?;
    worker.save_file(session, document, 0, &folder.scratch(b"")?)?;
    let base = blank(DOCX)?;
    let change = |old: &'static str, new: &'static str| {
        repack(
            &base,
            move |name, data| match name {
                "word/document.xml" => String::from_utf8(data)
                    .unwrap()
                    .replacen(old, new, 1)
                    .into_bytes(),
                _ => data,
            },
            &[],
        )
    };
    let outside = vec![("../canaryname.xml".to_owned(), b"canarybody".to_vec())];
    let cases = [
        change(
            "<w:document",
            "<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///canaryname\">]><w:document",
        )?,
        change("</w:body>", "canarybody & canaryauthor</w:body>")?,
        change("<w:body>", "<w:body><canarybody>")?,
        repack(&base, |_, data| data, &outside)?,
        b"\x01\x02canarybody\x00canaryauthor".to_vec(),
        good[..good.len() / 2].to_vec(),
    ];
    for (number, bytes) in cases.iter().enumerate() {
        let result = worker.open_file(session, &folder.file("canaryname", bytes)?);
        assert!(
            matches!(
                result.err().map(|failure| failure.code),
                Some(ErrorCode::Corrupt | ErrorCode::Unsupported)
            ),
            "{number}"
        );
    }
    keys(&mut worker, session, &folder)?;
    worker.disconnect()?;
    worker.reconnect()?;
    worker.set_limits(session, lowered(Quota::XmlDepth, 1))?;
    assert!(
        worker
            .open_file(session, &folder.file("canaryname", &good)?)
            .is_err()
    );
    Ok(worker.shutdown()?)
}

fn anonymous(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.,()".contains(&b))
}

#[test]
fn worker_logs_hold_stages_counts_and_codes_but_no_document_data() -> Result {
    if std::env::var_os(CHILD).is_some() {
        return hostile_inputs();
    }
    let output = Process::new(std::env::current_exe()?)
        .args([
            "--exact",
            "worker_logs_hold_stages_counts_and_codes_but_no_document_data",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .output()?;
    let log = String::from_utf8(output.stderr)?;
    assert!(output.status.success(), "{log}");
    for stage in ["ready", "file", "quota", "reconnected", "exit"] {
        assert!(log.contains(&format!("stage={stage} ")), "{stage}\n{log}");
    }
    let lower = log.to_lowercase();
    let folder = std::env::temp_dir().to_string_lossy().to_lowercase();
    for secret in SECRETS.iter().copied().chain([folder.as_str()]) {
        assert!(!lower.contains(secret), "{log}");
    }
    for line in log.lines() {
        let fields: Vec<_> = line.split(' ').collect();
        assert!(fields[0].starts_with("stage="), "{line}");
        assert!(
            fields.iter().all(|field| field
                .split_once('=')
                .is_some_and(|(key, value)| anonymous(key) && anonymous(value))),
            "{line}"
        );
    }
    Ok(())
}
