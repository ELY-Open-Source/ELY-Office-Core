use std::cell::Cell;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use eoc::model::{
    AnimatedBox, AnimationFormula, Capability, CellValue, DiagnosticKind, Document, DocumentId,
    Drawing, FormulaInput, MediaCaption, MediaKind, MediaSource, Model, ModelError, Object, Shape,
    SlideMedia, SlideObjectSettings, SlideSize, Snapshot, VectorPath,
};
use eoc::{Conformance, DocumentApp, FileError, FileFormat, Input, OdfVersion, Session, Source};
use eoc_io::Package;

use super::container::{unzip, zip};
use super::ooxml::{self, Kind, TRANSITIONAL};
use super::rng::{Rng, digest};
use super::run::Case;
use super::snippets::{self, CHART_LINK};
use super::{clips, images, legacy, observe, odf, packages, ranges, shows, streams};

pub type Verdict = Result<u64, String>;

pub struct Target {
    pub name: &'static str,
    pub generate: fn(&mut Rng) -> Case,
    pub check: fn(&Case) -> Verdict,
}

const PASSWORD: &str = "test-only-robust";
const FONT: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
const BOOK: &[u8] = include_bytes!("corpus/xlsx/seed-analysis.xlsx");
const SEALED_OFFICE: &[u8] = include_bytes!("corpus/encrypted-ooxml/seed-agile.docx");
const SEALED_ODF: &[u8] = include_bytes!("corpus/encrypted-odf/seed-argon2.odt");

pub fn code(error: impl std::fmt::Debug) -> String {
    let text = format!("{error:?}");
    text.split(['(', ' ', '{']).next().unwrap().to_owned()
}

struct Scratch(PathBuf);

impl Scratch {
    // None when a virus scanner takes a damaged file for an exploit and blocks it.
    fn new(bytes: &[u8]) -> Option<(Self, std::fs::File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "eoc-robust-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        let mut file = std::fs::File::create_new(&path).unwrap();
        file.write_all(bytes).unwrap();
        // A network share may settle the write time later, which would read as a changed source.
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 30))
            .unwrap();
        drop(file);
        match std::fs::File::open(&path) {
            Ok(file) => Some((Self(path), file)),
            Err(error) if cfg!(windows) && matches!(error.raw_os_error(), Some(225 | 226)) => {
                eprintln!("file checks skipped: {error}");
                None
            }
            Err(error) => panic!("{error}"),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).unwrap();
    }
}

type Opened = Result<(Package, Document), FileError>;

fn finish(opened: Opened, units: usize) -> Opened {
    let (mut package, document) = opened?;
    loop {
        let before = document.snapshot()?.version();
        let progress = package.load_progress().body;
        let step = match package.prepare_load(units) {
            Ok(Some(batch)) => package.publish_load(&document, batch),
            Ok(None) => return Ok((package, document)),
            Err(error) => Err(error),
        };
        if let Err(error) = step {
            assert_eq!(
                document.snapshot()?.version(),
                before,
                "a failed batch was published"
            );
            assert_eq!(
                package.load_progress().body,
                progress,
                "a failed batch moved the cursor"
            );
            return Err(error);
        }
    }
}

type Seen = Result<(String, bool), FileError>;

fn seen(opened: &Opened) -> Seen {
    let (package, document) = opened.as_ref().map_err(|error| *error)?;
    let parts = package.load_progress().parts;
    let content = observe::content(&document.snapshot()?);
    Ok((content, parts.loaded == parts.total))
}

fn session(
    open: impl FnOnce(&mut Session<'_>) -> Result<DocumentId, FileError>,
    units: usize,
) -> Seen {
    let mut session = Session::default();
    let id = open(&mut session)?;
    while let Some(batch) = session.prepare_load(id, units)? {
        session.publish_load(id, batch)?;
    }
    let parts = session.load_progress(id)?.parts;
    let content = observe::content(&session.document(id)?.snapshot()?);
    Ok((content, parts.loaded == parts.total))
}

// A block-wise open may skip parts it has not read. Any other difference must be an error on both sides.
fn same(label: &str, whole: &Seen, other: &Seen) {
    match (whole, other) {
        (Ok((a, _)), Ok((b, _))) => {
            assert!(a == b, "{label} differs: {}", first_difference(a, b));
        }
        (Err(_), Err(_)) => {}
        (Ok(_), Err(error)) => panic!("{label} rejects what the whole read accepts: {error:?}"),
        (Err(error), Ok((_, complete))) => {
            assert!(
                !complete,
                "{label} accepts what the whole read rejects: {error:?}"
            );
        }
    }
}

fn first_difference(a: &str, b: &str) -> String {
    let (left, right) = a
        .lines()
        .zip(b.lines())
        .find(|(left, right)| left != right)
        .unwrap_or((
            a.lines().last().unwrap_or(""),
            b.lines().last().unwrap_or(""),
        ));
    let at = left
        .char_indices()
        .zip(right.chars())
        .find(|((_, x), y)| x != y)
        .map_or(0, |((at, _), _)| at);
    let show = |line: &str| {
        line.get(at..)
            .unwrap_or(line)
            .chars()
            .take(200)
            .collect::<String>()
    };
    format!("{:?} / {:?}", show(left), show(right))
}

fn media((package, document): &(Package, Document)) -> Vec<Option<MediaSource>> {
    let snapshot = document.snapshot().unwrap();
    let source = |&id| {
        let media = package.slide_media(&snapshot, id).ok().flatten()?;
        Some(media.source)
    };
    snapshot.model().order().iter().map(source).collect()
}

/// Sheets that arrive after an edit leave it in place, and undo gives the file as it was read whole.
fn early_edit(bytes: &[u8], units: usize) {
    let (package, whole) = Package::open(bytes).unwrap();
    let input = package.input();
    if input.app() != DocumentApp::Table || whole.is_read_only() {
        return;
    }
    let original = observe::content(&whole.snapshot().unwrap());
    let (package, early) = Package::open_first_bytes(bytes, units).unwrap();
    let (Ok(expected), Ok(_)) = (edited(input, &whole), edited(input, &early)) else {
        return;
    };
    let Ok((_, early)) = finish(Ok((package, early)), units) else {
        return;
    };
    let after = early.snapshot().unwrap();
    let (a, b) = (observe::content(&expected), observe::content(&after));
    assert!(
        a == b,
        "an early edit differs: {}",
        first_difference(&a, &b)
    );
    let back = early.undo(after.version()).unwrap();
    let back = observe::content(&back);
    assert!(
        original == back,
        "undoing an early edit differs: {}",
        first_difference(&original, &back)
    );
}

fn paths(bytes: &[u8], opened: &Opened) {
    let whole = &seen(opened);
    let units = [1, 2, 3, 7][digest(bytes) as usize % 4];
    let blocks = finish(Package::open_first_bytes(bytes, units), units);
    same("the block-wise read", whole, &seen(&blocks));
    same(
        "the session read",
        whole,
        &session(|s| s.open_bytes(bytes), units),
    );
    same(
        "the session block-wise read",
        whole,
        &session(|s| s.open_first_bytes(bytes, units), units),
    );
    if whole.is_ok() {
        early_edit(bytes, units);
    }
    let other = ranges::on_engine(bytes).map(|content| (content, true));
    same("the engine read", whole, &other);
    let Some((_scratch, file)) = Scratch::new(bytes) else {
        return;
    };
    let source = Source {
        file: &file,
        credential: None,
    };
    same("the file read", whole, &seen(&Package::open_file(&file)));
    if let (Ok(whole), Ok(blocks)) = (opened, &blocks) {
        assert!(media(whole) == media(blocks), "block-wise media differs");
    }
    let blocks = finish(Package::open_first(&file, units), units);
    same("the file block-wise read", whole, &seen(&blocks));
    let mut session = Session::default();
    let other = session.open(source);
    // Each model counts its objects on, so the error may name another number.
    let plain = |error: FileError| {
        let text = format!("{error:?}");
        let parts = text.split("ObjectId(").enumerate();
        let kept =
            parts.map(|(n, part)| part.trim_start_matches(|c: char| n > 0 && c.is_ascii_digit()));
        kept.collect::<Vec<_>>().join("ObjectId(")
    };
    assert_eq!(
        other.err().map(plain),
        opened.as_ref().err().copied().map(plain)
    );
    if let Ok((package, _)) = opened {
        package.check_source(&file).unwrap();
        assert_eq!(
            eoc::probe_file(&file, None).unwrap(),
            eoc::probe(bytes, None).unwrap()
        );
    }
}

fn stream_blocks(source: Source<'_>) -> Seen {
    let mut session = Session::default();
    let id = session.open_workbook(source, Some(1), |_| false)?;
    while let Some(batch) = session.prepare_workbook_load(id, 1, |_| false)? {
        let before = session.load_progress(id)?.body;
        let stopped = session.prepare_workbook_load(id, 1, |_| true);
        assert_eq!(stopped.err(), Some(FileError::Cancelled));
        assert_eq!(session.load_progress(id)?.body, before);
        session.publish_load(id, batch)?;
    }
    let content = observe::content(&session.document(id)?.snapshot()?);
    Ok((content, true))
}

fn streamed(bytes: &[u8], opened: &Opened) {
    let whole = &seen(opened);
    let steps = Rc::new(Cell::new(0));
    let count = steps.clone();
    let opened = Package::open_workbook(bytes, None, move |_| {
        count.set(count.get() + 1);
        false
    });
    same("the streamed read", whole, &seen(&opened));
    if let Some((_scratch, file)) = Scratch::new(bytes) {
        let source = Source {
            file: &file,
            credential: None,
        };
        same("the streamed file read", whole, &stream_blocks(source));
    }
    let bytewise = session(|s| s.open_workbook_bytes(bytes, None, |_| false), 1);
    same("the streamed session read", whole, &bytewise);
    let stop = 1 + digest(bytes) as usize % steps.get().max(1);
    let mut seen = 0;
    let cancelled = Package::open_workbook(bytes, None, move |_| {
        seen += 1;
        seen == stop
    });
    assert_eq!(
        cancelled.err(),
        Some(FileError::Cancelled),
        "checkpoint {stop}"
    );
    let Ok((package, document)) = &opened else {
        return;
    };
    let snapshot = document.snapshot().unwrap();
    let mut seen = 0;
    if package.encode(&snapshot).is_ok() {
        let result = package.encode_workbook(&snapshot, move |_| {
            seen += 1;
            seen == 3
        });
        assert_eq!(result.err(), Some(FileError::Cancelled));
        assert!(
            package.encode_workbook(&snapshot, |_| false).unwrap()
                == package.encode(&snapshot).unwrap()
        );
    }
}

fn edited(input: Input, document: &Document) -> Result<Snapshot, FileError> {
    const MARK: &str = "robust-mark-文";
    let before = document.snapshot()?;
    let model = before.model();
    let textbox = Drawing {
        left_emu: 360_000,
        top_emu: 360_000,
        width_emu: 3_600_000,
        height_emu: 720_000,
        shape: Shape::TextBox(MARK.into()),
    };
    let paragraph = |&id| matches!(model.object(id), Ok(Object::Paragraph(_)));
    let after = document.edit(before.version(), |tx| match input.app() {
        // The first paragraph of a document takes over its default page, which is a wider change.
        DocumentApp::Doc if !model.order().iter().any(paragraph) => {
            Err(ModelError::InvalidLocation)
        }
        DocumentApp::Doc => tx.insert(Object::Paragraph(MARK.into())).map(drop),
        DocumentApp::Table => {
            let id = model.order()[0];
            let Object::Table(table) = model.object(id)? else {
                panic!("a workbook starts with {:?}", model.object(id)?);
            };
            let mut table = table.clone();
            table
                .set_value(700, 9, CellValue::Text(MARK.into()))
                .map_err(|_| eoc::model::ModelError::InvalidLocation)?;
            tx.replace(id, Object::Table(table))
        }
        DocumentApp::Show if model.slides().is_empty() => Err(ModelError::InvalidLocation),
        DocumentApp::Show => {
            // Saving names an unnamed object, so the edit gives it one.
            let id = tx.insert_on_slide(model.slides()[0], textbox)?;
            let settings = SlideObjectSettings {
                name: "robust".into(),
                ..tx.model().slide_object_settings(id)?.clone()
            };
            tx.set_slide_object_settings(id, settings)
        }
    })?;
    assert!(observe::text(&after).contains(MARK));
    Ok(after)
}

fn reopen(case: &Case, bytes: &[u8]) -> (Package, Document) {
    let opened = if case.sealed {
        Package::open_bytes(bytes, Some(PASSWORD.as_bytes()), None)
    } else {
        Package::open(bytes)
    };
    opened.unwrap_or_else(|error| panic!("the written file does not open: {error:?}"))
}

fn check_saved(case: &Case, snapshot: &Snapshot, saved: Result<Vec<u8>, FileError>, exact: bool) {
    let bytes = match saved {
        Ok(bytes) => bytes,
        Err(error) if case.valid => panic!("a valid document cannot be saved: {error:?}"),
        Err(_) => return,
    };
    let (_, document) = reopen(case, &bytes);
    let after = document.snapshot().unwrap();
    if exact {
        let (a, b) = (observe::content(snapshot), observe::content(&after));
        assert!(
            a == b,
            "saving changed the content: {}",
            first_difference(&a, &b)
        );
    }
    observe::contains(&observe::text(&after), &case.expect).unwrap();
}

fn save(package: &Package, snapshot: &Snapshot) -> Result<Vec<u8>, FileError> {
    let input = package.input();
    if !matches!(input, Input::Import(_)) {
        return package.encode(snapshot);
    }
    let plan = package.plan_conversion(snapshot, input.app().default_format())?;
    if plan.requires_confirmation() {
        assert_eq!(
            package.encode(snapshot),
            Err(FileError::ConfirmationRequired)
        );
    }
    plan.encode_confirmed()
}

fn round_trip(case: &Case, package: &Package, document: &Document) {
    let before = document.snapshot().unwrap();
    let input = package.input();
    if document.is_read_only() {
        assert_eq!(package.encode(&before), Err(FileError::ReadOnly));
        assert_eq!(
            edited(input, document).err(),
            Some(FileError::Model(eoc::model::ModelError::ReadOnly))
        );
        return;
    }
    let native = !matches!(input, Input::Import(_));
    let saved = save(package, &before);
    if !case.sealed {
        assert!(
            saved == save(package, &before),
            "two saves of one version differ"
        );
    }
    check_saved(case, &before, saved, native);
    let first = observe::content(&before);
    match edited(input, document) {
        Ok(after) => {
            check_saved(case, &after, save(package, &after), native);
            let back = document.undo(after.version()).unwrap();
            assert!(
                observe::content(&back) == first,
                "undo does not restore the opened content"
            );
        }
        Err(error) => {
            let repeated = input.app() == DocumentApp::Table && nameless(before.model());
            assert!(
                !case.valid || repeated && error == LOCKED,
                "a valid document cannot be edited: {error:?}"
            );
            assert_eq!(document.snapshot().unwrap().version(), before.version());
        }
    }
    if !case.sealed {
        convert(case, package, document);
        if native {
            ranges::share(case, package, &before);
        }
    }
}

/// The refusal of a wider change while the file holds something that is only kept.
const LOCKED: FileError = FileError::Model(ModelError::Restricted {
    object: None,
    level: Capability::Preserve,
    reason: DiagnosticKind::UnsupportedObject,
});

/// Whether a sheet of this workbook lost its name, because another one has it already.
fn nameless(model: &Model) -> bool {
    model.order().iter().any(|&id| model.sheet(id).is_none())
}

/// No other format stores a repeated sheet name. Before ODF 1.4 there is no error value without a
/// formula.
fn exceeds(snapshot: &Snapshot, format: FileFormat) -> bool {
    let model = snapshot.model();
    let old = matches!(format, FileFormat::Ods(OdfVersion::V1_2 | OdfVersion::V1_3));
    if format.app() != DocumentApp::Table {
        return false;
    }
    if nameless(model) {
        return true;
    }
    old && model.order().iter().any(|&id| match model.object(id) {
        Ok(Object::Table(table)) => table
            .cells()
            .any(|((row, column), _)| matches!(table.value(row, column), CellValue::Error(_))),
        _ => false,
    })
}

fn convert(case: &Case, package: &Package, document: &Document) {
    const VERSIONS: [OdfVersion; 4] = [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ];
    let snapshot = document.snapshot().unwrap();
    let app = package.input().app();
    let key = digest(&case.bytes) as usize;
    let mut targets: Vec<FileFormat> = VERSIONS.iter().map(|&v| app.odf(v)).collect();
    targets.push(app.ooxml(Conformance::Strict));
    targets.push(app.ooxml(Conformance::Transitional));
    targets.retain(|&format| {
        !matches!(package.input(), Input::Document(f) | Input::Template(f) if f == format)
    });
    let format = targets[key / 4 % targets.len()];
    let bytes = match package
        .plan_conversion(&snapshot, format)
        .and_then(|plan| plan.encode_confirmed())
    {
        Ok(bytes) => bytes,
        Err(FileError::Unrepresentable | LOCKED) if exceeds(&snapshot, format) => return,
        Err(error) => {
            assert!(!case.valid, "cannot convert to {format:?}: {error:?}");
            return;
        }
    };
    let (other, converted) = reopen(case, &bytes);
    assert_eq!(other.input(), Input::Document(format));
    let text = observe::text(&converted.snapshot().unwrap());
    observe::contains(&text, &case.expect).unwrap_or_else(|error| panic!("{format:?}: {error}"));
}

fn document(case: &Case) -> Verdict {
    let bytes = &case.bytes;
    let whole = if case.sealed {
        Package::open_bytes(bytes, Some(PASSWORD.as_bytes()), None)
    } else {
        Package::open(bytes)
    };
    let table = matches!(&whole, Ok((package, _)) if package.input().app() == DocumentApp::Table
        && !matches!(package.input(), Input::Import(_) | Input::MacroEnabled(_)));
    if !case.sealed {
        paths(bytes, &whole);
        if table {
            streamed(bytes, &whole);
        }
    }
    let (package, document) = match whole {
        Ok(opened) => opened,
        Err(error) if case.valid => panic!("a valid input is rejected: {error:?}"),
        Err(error) => return Err(code(error)),
    };
    if case.sealed {
        let opened = session(|s| s.open_encrypted_bytes(bytes, PASSWORD.as_bytes()), 1);
        same("the session read", &seen(&Ok((package, document))), &opened);
        return sealed_document(case);
    }
    finish_document(case, &package, &document)
}

fn sealed_document(case: &Case) -> Verdict {
    let (package, document) = reopen(case, &case.bytes);
    assert_eq!(
        Package::open(&case.bytes).err(),
        Some(FileError::CredentialRequired)
    );
    let wrong = Package::open_bytes(&case.bytes, Some(b"test-only-other"), None);
    assert!(wrong.is_err());
    for (given, expected) in [
        (Some(PASSWORD.as_bytes()), Ok(())),
        (
            Some(&b"test-only-other"[..]),
            Err(FileError::InvalidCredential),
        ),
        (None, Err(FileError::CredentialRequired)),
    ] {
        assert_eq!(package.check_credential(given), expected);
    }
    finish_document(case, &package, &document)
}

// An embedded workbook is a document of its own, opened from a part of its parent.
fn embedded(case: &Case, package: &Package, snapshot: &Snapshot) {
    let count = match package.word_chart_count() {
        Ok(count) => count,
        Err(error) => return assert!(!case.valid, "{error:?}"),
    };
    assert!(!case.valid || case.embedded == count);
    for index in 0..count {
        let Ok((chart, data, id)) = outcome(case, package.open_word_chart(index)) else {
            continue;
        };
        let before = data.snapshot().unwrap();
        assert!(matches!(before.model().object(id), Ok(Object::Chart(_))));
        let edit = data.edit(before.version(), |tx| {
            let Object::Chart(old) = tx.model().object(id)? else {
                return Err(ModelError::InvalidLocation);
            };
            let mut new = old.clone();
            new.title = "robust".into();
            tx.replace(id, Object::Chart(new))
        });
        let Ok(after) = outcome(case, edit) else {
            continue;
        };
        let saved = package.encode_with_word_charts(snapshot, &[(&chart, &after)]);
        let Ok(bytes) = outcome(case, saved) else {
            continue;
        };
        let (other, _) = reopen(case, &bytes);
        let (_, data, id) = other.open_word_chart(index).unwrap();
        let data = data.snapshot().unwrap();
        let Object::Chart(chart) = data.model().object(id).unwrap() else {
            panic!("the embedded chart is gone");
        };
        assert_eq!(chart.title, "robust");
    }
}

fn finish_document(case: &Case, package: &Package, document: &Document) -> Verdict {
    let snapshot = document.snapshot().unwrap();
    observe::contains(&observe::text(&snapshot), &case.expect).unwrap();
    for part in package.parts() {
        assert!(
            !part.name.split(['/', '\\']).any(|step| step == "..") && !part.name.starts_with('/'),
            "a part leaves the container: {:?}",
            part.name
        );
    }
    let content = observe::content(&snapshot);
    round_trip(case, package, document);
    if package.input().app() == DocumentApp::Doc
        && !matches!(package.input(), Input::Import(_))
        && !document.is_read_only()
    {
        embedded(case, package, &snapshot);
    }
    if matches!(package.input(), Input::MacroEnabled(_)) {
        clean(case, package, &snapshot);
    }
    Ok(digest(content.as_bytes()))
}

fn clean(case: &Case, package: &Package, snapshot: &Snapshot) {
    let bytes = match package.plan_macro_free_copy(snapshot) {
        Ok(plan) => {
            assert_eq!(plan.encode(false), Err(FileError::ConfirmationRequired));
            plan.encode(true)
        }
        Err(error) => Err(error),
    };
    match bytes {
        Ok(bytes) => {
            let (copy, document) = reopen(case, &bytes);
            assert!(matches!(copy.input(), Input::Document(_)));
            assert!(!copy.parts().any(|part| part.name.contains("vbaProject")));
            let text = observe::text(&document.snapshot().unwrap());
            assert_eq!(text, observe::text(snapshot));
        }
        Err(error) => assert!(!case.valid, "no macro-free copy: {error:?}"),
    }
}

fn delimited(case: &Case) -> Verdict {
    use eoc::delimited::{Dialect, Options};
    let format = if case.bytes.contains(&b'\t') && !case.bytes.contains(&b',') {
        eoc::ImportFormat::Tsv
    } else {
        eoc::ImportFormat::Csv
    };
    let extension = if format == eoc::ImportFormat::Tsv {
        "tsv"
    } else {
        "csv"
    };
    let probed = eoc::probe(&case.bytes, Some(extension));
    let opened = Dialect::detect(&case.bytes, format).and_then(|dialect| {
        Options::new(dialect)
            .preview(&case.bytes)
            .map(|p| (dialect, p))
    });
    let (dialect, preview) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            assert!(!case.valid, "{error:?}");
            return Err(code(error));
        }
    };
    assert_eq!(probed.unwrap().input, Input::Import(format));
    if let Some((_scratch, file)) = Scratch::new(&case.bytes) {
        let other = Options::new(dialect).preview_file(&file).unwrap();
        assert_eq!(
            (preview.table(), preview.dimensions()),
            (other.table(), other.dimensions())
        );
    }
    let (package, document) = preview.open().unwrap();
    let snapshot = document.snapshot().unwrap();
    observe::contains(&observe::text(&snapshot), &case.expect).unwrap();
    let content = observe::content(&snapshot);
    round_trip(case, &package, &document);
    if let Err(error) = eoc::MergeData::csv(&case.bytes) {
        eprintln!("merge input: {error:?}");
    }
    Ok(digest(content.as_bytes()))
}

fn merge_records(case: &Case) -> Verdict {
    use eoc::delimited::{Dialect, RecordEnding};
    let first = eoc::MergeData::csv(&case.bytes);
    let second = eoc::MergeData::delimited(&case.bytes, Dialect::CSV, RecordEnding::LfOrCrLf);
    assert_eq!(first.as_ref().err(), second.as_ref().err());
    records(first)
}

fn records(data: Result<eoc::MergeData, FileError>) -> Verdict {
    let data = data.map_err(code)?;
    let mut text = data.headers().join("\u{1}");
    for record in 1..=data.record_count().min(100) {
        for column in 0..data.headers().len() {
            text.push_str(data.value(record, column).unwrap());
        }
    }
    assert!(data.value(0, 0).is_err() && data.value(data.record_count() + 1, 0).is_err());
    Ok(digest(text.as_bytes()))
}

fn merge_sheet(case: &Case) -> Verdict {
    records(eoc::MergeData::worksheet(&case.bytes, "S1"))
}

fn merge_book(rng: &mut Rng) -> Case {
    match rng.below(3) {
        0 => ooxml::workbook(rng, Kind::Document),
        1 => odf::sheet(rng, false),
        _ => legacy::xls(rng),
    }
    .uncertain()
}

fn damaged(rng: &mut Rng) -> Case {
    let whole = match rng.below(3) {
        0 => ooxml::word(rng, Kind::Document),
        1 => ooxml::workbook(rng, Kind::Document),
        _ => odf::text(rng, false),
    };
    let mut parts = unzip(&whole.bytes).unwrap();
    parts.retain(|(name, _)| name != "_rels/.rels" && name != "mimetype");
    Case::valid(zip(&parts, false), whole.expect)
}

fn repair(case: &Case) -> Verdict {
    let fixed = match eoc::repair_copy(&case.bytes) {
        Ok(fixed) => fixed,
        Err(error) if case.valid => panic!("a reparable package is rejected: {error:?}"),
        Err(error) => return Err(code(error)),
    };
    assert!(!fixed.repairs.is_empty());
    assert!(
        eoc::repair_copy(&fixed.bytes).is_err(),
        "a repaired copy needs another repair"
    );
    let (_, document) = reopen(case, &fixed.bytes);
    let snapshot = document.snapshot().unwrap();
    observe::contains(&observe::text(&snapshot), &case.expect).unwrap();
    Ok(digest(observe::content(&snapshot).as_bytes()))
}

fn external(case: &Case) -> Verdict {
    let mut session = Session::default();
    let id = session.open_bytes(BOOK).unwrap();
    let before = session.document(id).unwrap().snapshot().unwrap();
    let link = session.external_links(&before).unwrap()[0].id;
    let grant = session.authorize_external(id, link).unwrap();
    let result = grant.update(before.version(), &case.bytes);
    let after = session.document(id).unwrap().snapshot().unwrap();
    match result {
        Ok(snapshot) => {
            assert_eq!(after.version(), snapshot.version());
            assert_eq!(
                snapshot.model().external(link).unwrap(),
                Some(&case.bytes[..])
            );
            assert_eq!(snapshot.version().external, before.version().external + 1);
            Ok(digest(observe::content(&snapshot).as_bytes()))
        }
        Err(error) => {
            assert!(!case.valid, "{error:?}");
            assert_eq!(after.version(), before.version());
            assert!(observe::content(&after) == observe::content(&before));
            Err(code(error))
        }
    }
}

fn external_cache(rng: &mut Rng) -> Case {
    let mut rows = String::new();
    for row in 1..2 + rng.below(4) {
        rows.push_str(&format!(r#"<row r="{row}">"#));
        for column in ["A", "B", "C"] {
            let (kind, value) = match rng.below(4) {
                0 => ("str", rng.pick(&["alpha", "文档 42", "한글"]).to_owned()),
                1 => ("b", rng.below(2).to_string()),
                2 => ("e", "#N/A".to_owned()),
                _ => ("n", rng.between(-1000, 1000).to_string()),
            };
            rows.push_str(&format!(
                r#"<cell r="{column}{row}" t="{kind}"><v>{value}</v></cell>"#
            ));
        }
        rows.push_str("</row>");
    }
    let xml = format!(
        r#"<sheetDataSet xmlns="{TRANSITIONAL}/spreadsheetml/2006/main"><sheetData sheetId="0">{rows}</sheetData></sheetDataSet>"#
    );
    Case::valid(xml.into_bytes(), vec![])
}

fn utf8(case: &Case) -> String {
    String::from_utf8_lossy(&case.bytes).into_owned()
}

fn outcome<T>(case: &Case, result: Result<T, impl std::fmt::Debug>) -> Result<T, String> {
    result.map_err(|error| {
        assert!(!case.valid, "a valid input is rejected: {error:?}");
        code(error)
    })
}

// The first pass may respell a formula, for example 21. as 21.0 or a union with parentheses.
fn exchange(case: &Case, a1: &str) {
    use eoc::table::formula::{from_open_formula, parse, to_open_formula};
    let Ok(open) = outcome(case, to_open_formula(a1)) else {
        return;
    };
    let second = from_open_formula(&open).unwrap();
    parse(&second).unwrap_or_else(|error| panic!("{open:?} became {second:?}: {error:?}"));
    let open = to_open_formula(&second).unwrap();
    let third = from_open_formula(&open).unwrap();
    assert!(
        third == second,
        "a repeated exchange respells {second:?} as {third:?}"
    );
}

fn formula(case: &Case) -> Verdict {
    use eoc::model::format::Locale;
    use eoc::table::formula::{
        FormulaBar, Notation, from_excel_formula, parse, to_excel_formula, transpose,
    };
    let text = utf8(case);
    let notations = [Locale::DeDe, Locale::EsEs].map(Notation::of);
    for notation in notations {
        if let Ok(typed) = notation.read(&text) {
            assert_eq!(typed.len(), text.len());
        }
    }
    let parsed = outcome(case, parse(&text))?;
    assert_eq!(parsed.source(), text);
    let again = parsed.shifted(0, 0).unwrap();
    assert_eq!(
        parse(&again).unwrap().nodes().len(),
        parsed.nodes().len(),
        "{text:?} {again:?}"
    );
    if let Ok(shown) = outcome(case, from_excel_formula(&text)) {
        assert_eq!(from_excel_formula(&shown).as_deref(), Ok(&*shown));
    }
    for notation in notations {
        let shown = notation.show(&text).unwrap();
        assert_eq!(notation.read(&shown).as_deref(), Ok(&*text), "{shown:?}");
    }
    for to in [(3, 5), (700, 900), (0, 0)] {
        if let Ok(turned) = transpose(&text, (3, 5), to) {
            parse(&turned).unwrap_or_else(|error| panic!("{text:?} became {turned:?}: {error:?}"));
        }
    }
    if text.starts_with('=') {
        exchange(case, &text);
        if let Ok(stored) = outcome(case, to_excel_formula(&text)) {
            parse(&stored).unwrap();
        }
    }
    assert!(FormulaBar::new(&text).is_ok() || !case.valid);
    for notation in notations {
        if let Ok(bar) = outcome(case, FormulaBar::with_notation(&text, notation)) {
            bar.parameter_hint();
            assert!(bar.commit().is_ok() || !text.starts_with('='), "{text:?}");
        }
    }
    Ok(digest(format!("{:?}", parsed.nodes()).as_bytes()))
}

fn open_formula(case: &Case) -> Verdict {
    use eoc::table::formula::{from_open_formula, parse};
    let text = utf8(case);
    let a1 = outcome(case, from_open_formula(&text))?;
    parse(&a1).unwrap_or_else(|error| panic!("{text:?} became {a1:?}: {error:?}"));
    exchange(case, &a1);
    Ok(digest(a1.as_bytes()))
}

/// UTF-16 units as an old workbook can cut them, with many halves of characters.
fn halves_case(rng: &mut Rng) -> Case {
    let units = (0..rng.below(40)).map(|_| match rng.below(4) {
        0 => rng.between(0xd800, 0xdbff) as u16,
        1 => rng.between(0xdc00, 0xdfff) as u16,
        2 => rng.between(0xfdc0, 0xffff) as u16,
        _ => rng.between(0x20, 0x7e) as u16,
    });
    Case::valid(units.flat_map(u16::to_le_bytes).collect(), vec![])
}

fn halves(case: &Case) -> Verdict {
    use eoc::model::halves;
    let (pairs, _) = case.bytes.as_chunks();
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    for text in [halves::from_units(units), utf8(case)] {
        let pieces = halves::pieces(&text);
        let units: Vec<u16> = pieces
            .iter()
            .flat_map(|piece| match piece {
                Ok(part) => part.encode_utf16().collect(),
                Err(half) => vec![*half],
            })
            .collect();
        assert!(halves::units(&text).eq(units.iter().copied()), "{text:?}");
        assert!(
            pieces
                .windows(2)
                .all(|pair| pair.iter().any(Result::is_err))
        );
        let joined = halves::join(text.clone());
        assert_eq!(halves::join(joined.clone()), joined);
        for outside in [halves::visible(&text), halves::without(&text)] {
            let pieces = halves::pieces(&outside);
            assert!(pieces.iter().all(Result::is_ok), "{text:?}");
        }
    }
    Ok(digest(&case.bytes))
}

fn number_format(case: &Case) -> Verdict {
    use eoc::model::{
        CalculatedValue::{Boolean, Number, Text},
        DateSystem,
        format::{Culture, Locale, NumberFormat, display, parse_number, text_number},
    };
    let text = utf8(case);
    let mut out = String::new();
    if let Some(value) = text_number(&text, Culture::default()) {
        assert!(value.is_finite());
        out.push_str(&value.to_string());
    }
    if let Ok(value) = parse_number(&text, Locale::default()) {
        assert!(value.is_finite());
        out.push_str(&value.to_string());
    }
    outcome(case, NumberFormat::parse(&text))?;
    for value in [
        Number(0.0),
        Number(-1234.5678),
        Number(45_000.75),
        Number(1e300),
        Text("a文".into()),
        Boolean(true),
    ] {
        out.push_str(
            &match display(&value, &text, Locale::default(), DateSystem::Excel1900) {
                Ok(shown) => shown,
                Err(error) => code(error),
            },
        );
        out.push('\u{1}');
    }
    Ok(digest(out.as_bytes()))
}

fn omml(case: &Case) -> Verdict {
    let equation = outcome(case, eoc::math::read_omml(&utf8(case)))?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let xml = eoc::math::write_omml(&equation, class).unwrap();
        assert_eq!(eoc::math::read_omml(&xml).unwrap(), equation);
    }
    Ok(digest(format!("{equation:?}").as_bytes()))
}

fn mathml(case: &Case) -> Verdict {
    let equation = outcome(case, eoc::math::read_mathml(&utf8(case)))?;
    let xml = eoc::math::write_mathml(&equation).unwrap();
    assert_eq!(eoc::math::read_mathml(&xml).unwrap(), equation);
    Ok(digest(format!("{equation:?}").as_bytes()))
}

fn omml_case(rng: &mut Rng) -> Case {
    let equation = snippets::equation(rng, 4);
    let class = [Conformance::Strict, Conformance::Transitional][rng.below(2)];
    Case::valid(
        eoc::math::write_omml(&equation, class)
            .unwrap()
            .into_bytes(),
        vec![],
    )
}

fn mathml_case(rng: &mut Rng) -> Case {
    let equation = snippets::equation(rng, 4);
    Case::valid(
        eoc::math::write_mathml(&equation).unwrap().into_bytes(),
        vec![],
    )
}

fn chart(case: &Case) -> Verdict {
    let text = utf8(case);
    let (mut model, sheet) = snippets::sheets();
    let names = [(sheet, "S1")];
    let odf = text.contains("urn:oasis:");
    let read = |xml: &str| {
        if odf {
            eoc::chart::read_odf(xml, &names)
        } else {
            eoc::chart::read_ooxml(xml, &names)
        }
    };
    let value = outcome(case, read(&text))?;
    let id = match model.insert(Object::Chart(value.clone())) {
        Ok(id) => id,
        Err(error) => panic!("a decoded chart breaks the model: {error:?}"),
    };
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let written = if odf {
        eoc::chart::write_odf(&snapshot, id, &names, OdfVersion::V1_4)
    } else {
        eoc::chart::write_ooxml(&snapshot, id, &names, Conformance::Transitional, None)
    };
    if let Ok(xml) = outcome(case, written) {
        assert_eq!(read(&xml).unwrap(), value);
    }
    Ok(digest(
        format!("{value:?}")
            .replace(&format!("{sheet:?}"), "")
            .as_bytes(),
    ))
}

fn embedded_chart(case: &Case) -> Verdict {
    let parts = unzip(&case.bytes).ok_or("Container")?;
    let part = |name: &str| {
        parts
            .iter()
            .find(|(other, _)| other == name)
            .map(|(_, data)| data)
    };
    let (Some(xml), Some(book)) = (part("chart.xml"), part("book.xlsx")) else {
        return Err("Container".into());
    };
    let xml = String::from_utf8_lossy(xml);
    let (package, document, id) = outcome(case, eoc::chart::read_embedded(&xml, book, CHART_LINK))?;
    let mut session = Session::default();
    session.open_embedded_chart(&xml, book, CHART_LINK).unwrap();
    let snapshot = document.snapshot().unwrap();
    if let Ok((xml, book)) = eoc::chart::write_embedded(&package, &snapshot, id, CHART_LINK) {
        let (_, again, _) = eoc::chart::read_embedded(&xml, &book, CHART_LINK).unwrap();
        let (a, b) = (
            observe::content(&snapshot),
            observe::content(&again.snapshot().unwrap()),
        );
        assert!(a == b, "{}", first_difference(&a, &b));
    }
    Ok(digest(observe::content(&snapshot).as_bytes()))
}

fn picture(case: &Case) -> Verdict {
    use eoc::render::{decode_image, picture_data, stored_picture};
    let decoded = decode_image(&case.bytes, 0);
    let data = picture_data(Arc::from(&case.bytes[..]));
    let stored = stored_picture(Arc::from(&case.bytes[..]));
    let image = outcome(case, decoded)?;
    let size = (image.page.width, image.page.height);
    let data = data.unwrap();
    assert_eq!((data.width_px(), data.height_px()), size);
    assert_eq!(stored.unwrap(), data);
    assert_eq!(image.page.rgba.len(), size.0 as usize * size.1 as usize * 4);
    assert!(decode_image(&case.bytes, image.page_count).is_err());
    if image.page_count > 1 {
        let last = image.page_count - 1;
        if let Ok(other) = outcome(case, decode_image(&case.bytes, last)) {
            assert_eq!(
                (other.page_index, other.page_count),
                (last, image.page_count)
            );
        }
    }
    use eoc::render::ImageFormat::{Bmp, Gif, Png, WebP};
    if case.valid && matches!(image.format, Bmp | Gif | Png | WebP) {
        let reference = image::load_from_memory(&case.bytes).unwrap().into_rgba8();
        assert_eq!(
            (reference.dimensions(), reference.as_raw()),
            (size, &image.page.rgba)
        );
    }
    Ok(digest(&image.page.rgba))
}

fn font_case(_: &mut Rng) -> Case {
    Case::valid(FONT.to_vec(), vec![])
}

/// A folder scan reads font files in parallel, on another path than a single file.
fn discovered(bytes: &[u8]) -> (usize, usize) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("eoc-robust-fonts-{}-{number}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("font.ttf"), bytes).unwrap();
    let found = eoc::text::Fonts::default().discover(&folder);
    std::fs::remove_dir_all(folder).unwrap();
    (found.faces.len(), found.failures.len())
}

fn font(case: &Case) -> Verdict {
    use eoc::text::{Fonts, Paragraph, TextStyle};
    let found = discovered(&case.bytes);
    let mut fonts = Fonts::default();
    let before = fonts.environment();
    let ids = match fonts.add_embedded_as("Robust", Arc::from(&case.bytes[..])) {
        Ok(ids) => ids,
        Err(error) => {
            assert!(!case.valid, "{error:?}");
            assert_eq!(fonts.environment(), before);
            assert_eq!(fonts.faces().count(), 0);
            assert_eq!(found, (0, 1), "a folder scan accepts what is refused");
            return Err(code(error));
        }
    };
    let mut plain = Fonts::default();
    let count = plain
        .add_embedded(Arc::from(&case.bytes[..]))
        .map(|ids| ids.len());
    assert_eq!(count.ok(), Some(ids.len()));
    assert_eq!(found, (ids.len(), 0));
    if let Some((scratch, _file)) = Scratch::new(&case.bytes) {
        let loaded = Fonts::default().load_file(&scratch.0).unwrap();
        assert_eq!(loaded.len(), ids.len());
    }
    let mut out = String::new();
    // Row heights of worksheets read the metrics tables by themselves.
    let families = ["Robust".to_owned()];
    for size in [1, 1100, 40_900] {
        let style = TextStyle::default().style;
        let metrics = fonts.pixel_metrics(&families, style, size, 600);
        out.push_str(&format!("{metrics:?}"));
    }
    for id in ids {
        out.push_str(&format!(
            "{:?} {:?}",
            fonts.info(id).unwrap(),
            fonts.covers(id, 'f')
        ));
    }
    let style = TextStyle {
        families: vec!["Robust".into()],
        size_emu: 127_000,
        ..TextStyle::default()
    };
    let shaped = fonts.layout(
        "office ffi é文",
        &style,
        &[],
        &Paragraph::new(1_270_000, 150_000),
    );
    if let Ok(layout) = outcome(case, shaped) {
        out.push_str(&format!("{layout:?}"));
    }
    Ok(digest(out.as_bytes()))
}

fn spelling(case: &Case) -> Verdict {
    use eoc::doc::{Spelling, SpellingLanguage};
    let text = utf8(case);
    let language = SpellingLanguage::from_tag("en-US").unwrap();
    let mut service = Spelling::default();
    let result = service.load_user_words(language, &text);
    let words: Vec<_> = service.user_words(language).map(str::to_owned).collect();
    if let Err(error) = result {
        assert!(!case.valid, "{error:?}");
        assert!(words.is_empty());
        return Err(code(error));
    }
    let mut dictionary = Spelling::default();
    assert_eq!(dictionary.load(language, &text).is_ok(), !text.is_empty());
    let mut again = Spelling::default();
    again.load_user_words(language, &words.join("\n")).unwrap();
    assert!(
        again
            .user_words(language)
            .eq(words.iter().map(String::as_str))
    );
    for word in &case.expect {
        assert!(words.contains(word), "{word:?}");
    }
    Ok(digest(words.join("\n").as_bytes()))
}

fn captions(case: &Case) -> Verdict {
    use eoc::show::media::{Command, Player};
    let mut media = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: Arc::from(&b"clip"[..]),
        },
    );
    media.duration_ms = Some(60_000);
    media.captions.push(MediaCaption {
        language: "en".into(),
        webvtt: Arc::from(&case.bytes[..]),
    });
    media.selected_caption = Some(0);
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 640_000,
        height_emu: 360_000,
        shape: Shape::Rectangle,
    };
    let object = model.insert_on_slide(page, drawing).unwrap();
    outcome(case, model.record_slide_media(object, media))?;
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut player = outcome(case, Player::open(&snapshot, page, object, 60_000, None))?;
    let mut out = String::new();
    let mut seen = Vec::new();
    player.command(Command::Play, 0).unwrap();
    player.command(Command::Pause, 0).unwrap();
    for position in (0..30_000).step_by(100) {
        player.command(Command::Seek(position), position).unwrap();
        for cue in player.captions() {
            assert!(cue.start_ms <= position && position < cue.end_ms);
            if !seen.contains(&(cue.start_ms, cue.text.clone())) {
                out.push_str(&format!("{cue:?}"));
                seen.push((cue.start_ms, cue.text.clone()));
            }
        }
    }
    Ok(digest(out.as_bytes()))
}

fn motion_case(rng: &mut Rng) -> Case {
    let mut path = "M 0 0".to_owned();
    for _ in 0..1 + rng.below(6) {
        let mut number = || format!("{}", rng.between(-100, 100) as f64 / 100.0);
        path.push_str(&match number().len() % 2 {
            0 => format!(" L {} {}", number(), number()),
            _ => format!(
                " C {} {} {} {} {} {}",
                number(),
                number(),
                number(),
                number(),
                number(),
                number()
            ),
        });
    }
    Case::valid(path.into_bytes(), vec![])
}

fn motion(case: &Case) -> Verdict {
    let size = SlideSize {
        width_emu: 9_144_000,
        height_emu: 6_858_000,
    };
    let path = outcome(case, VectorPath::motion(&utf8(case), size))?;
    Ok(digest(format!("{path:?}").as_bytes()))
}

fn animated_case(rng: &mut Rng) -> Case {
    let term = |rng: &mut Rng| {
        let number = format!("{}", rng.between(0, 400) as f64 / 100.0);
        let known = rng.pick(&[
            "#ppt_x",
            "ppt_y",
            "#ppt_w",
            "ppt_h",
            "style.rotation",
            "pi",
            "$",
        ]);
        match rng.below(4) {
            0 => number,
            1 => format!("sin(2*pi*$*{number})"),
            2 => format!("max({known},-{number})"),
            _ => (*known).to_owned(),
        }
    };
    let mut text = term(rng);
    for _ in 0..rng.below(6) {
        let operator = rng.pick(&["+", "-", "*", "/", "%", "^"]);
        text = format!("({text}){operator}{}", term(rng));
    }
    Case::valid(text.into_bytes(), vec![])
}

fn animated(case: &Case) -> Verdict {
    let formula = outcome(case, AnimationFormula::parse(&utf8(case)))?;
    let place = AnimatedBox {
        x: 0.5,
        y: 0.4,
        width: 0.2,
        height: 0.1,
        angle: 30.,
    };
    let value = formula.evaluate(&FormulaInput {
        value: 0.25,
        resting: place,
        current: AnimatedBox { x: 0.7, ..place },
    });
    assert!(value.is_none_or(f64::is_finite));
    Ok(digest(format!("{value:?}").as_bytes()))
}

fn pivot_formula_case(rng: &mut Rng) -> Case {
    let term = |rng: &mut Rng| {
        rng.pick(&[
            "Units",
            "units",
            "'Unit Cost'",
            "'It''s'",
            "Twice",
            "2.5",
            "MAX(Units,'Unit Cost')",
            "IF(Units>3,\"Units\",1)",
            "ROUND('It''s'/3,1)",
        ])
        .to_owned()
    };
    let mut text = term(rng);
    for _ in 0..rng.below(5) {
        let operator = rng.pick(&["+", "-", "*", "/", "^", "&", ">"]);
        text = format!("({text}){operator}{}", term(rng));
    }
    Case::valid(text.into_bytes(), vec![])
}

/// The formula of a calculated field as a file holds it, in a report over three columns.
fn pivot_formula(case: &Case) -> Verdict {
    use eoc::model::{
        CalculatedValue, CellAddress, CellRange, PivotCache, PivotField, PivotFormula,
        PivotFunction, PivotLayout, PivotMeasure, PivotReport,
    };
    let names = ["Region", "Units", "Unit Cost", "It's"].map(String::from);
    let rows = [("East", 4., 1.5, 0.), ("West", 2., -3., 7.)].map(|(region, a, b, c)| {
        let numbers = [a, b, c].map(CalculatedValue::Number);
        let mut row = vec![CalculatedValue::Text(region.into())];
        row.extend(numbers);
        row
    });
    let cache = PivotCache::new(names.to_vec(), rows).unwrap();
    let workbook = eoc::table::workbook::new_workbook().unwrap();
    let table = workbook.snapshot().unwrap().model().order()[0];
    let source = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 3,
        column_count: 4,
    };
    let anchor = CellAddress {
        table,
        row: 0,
        column: 6,
    };
    let mut layout = PivotLayout::new("P", source, anchor);
    layout.report = Some(PivotReport::default());
    layout.rows.push(PivotField::new(0));
    layout.calculated = [("Own", utf8(case)), ("Twice", "Own*2".into())]
        .map(|(name, formula)| PivotFormula {
            name: name.into(),
            formula,
        })
        .to_vec();
    for (field, caption) in [(4, "First"), (5, "Second")] {
        let value = PivotMeasure::new(field, PivotFunction::Sum, caption);
        layout.values.push(value);
    }
    let report = outcome(case, eoc::table::pivot::summarize(&layout, &cache))?;
    let range = report.range;
    let mut out = String::new();
    for row in 0..range.row_count {
        for column in 0..range.column_count {
            let value = report.cell(row, column);
            if let Some(CalculatedValue::Number(number)) = value {
                assert!(number.is_finite());
            }
            out.push_str(&format!("{value:?} "));
        }
    }
    Ok(digest(out.as_bytes()))
}

fn locale(case: &Case) -> Verdict {
    let text = utf8(case);
    let link = MediaSource::from_link(text.clone()).map(|source| format!("{source:?}"));
    let locale = eoc::model::format::Locale::from_tag(&text).map(|locale| format!("{locale:?}"));
    let language = eoc::doc::SpellingLanguage::from_tag(&text).map(|found| found.tag().to_owned());
    let name = eoc::model::valid_sheet_name(&text);
    // 15 March 2023, as the labels of a pivot group could write it.
    let system = eoc::table::format::DateSystem::Excel1900;
    let pattern = eoc::table::pivot::date_pattern(&[(45_000., &text)], system);
    if let Some(tag) = &language {
        assert!(tag.eq_ignore_ascii_case(&text));
    }
    Ok(digest(
        format!("{link:?} {locale:?} {language:?} {name} {pattern:?}").as_bytes(),
    ))
}

fn locale_case(rng: &mut Rng) -> Case {
    let value = rng.pick(&[
        "en-US",
        "zh-CN",
        "de-DE",
        "file:///a/b.mp4",
        "https://example.org/a.mp4",
        "media/a.mp4",
        "C:\\a\\b.mp4",
        "//host/a",
        "Sheet1",
        "a'b",
        "[x]",
        "3/15/2023",
        "15.03.23",
        "2023-03-15",
    ]);
    Case::valid(value.as_bytes().to_vec(), vec![])
}

fn search(case: &Case) -> Verdict {
    use eoc::text::Position;
    const TEXT: &str = "alpha Beta 42 文档 e\u{301} 👩‍💻 a&b alpha";
    let query = utf8(case);
    let mut out = String::new();
    let mut accepted = 0;
    for options in [
        eoc::SearchOptions::default(),
        eoc::SearchOptions {
            regex: true,
            ..Default::default()
        },
    ] {
        match eoc::Search::new(&query, options) {
            Ok(search) => {
                accepted += 1;
                match search.scan(TEXT, None, Some("$0"), || false) {
                    Ok(matches) => out.push_str(&format!("{matches:?}")),
                    Err(error) => out.push_str(&code(error)),
                }
                assert!(search.scan(TEXT, None, None, || true).is_err());
            }
            Err(error) => out.push_str(&code(error)),
        }
    }
    let end = eoc::text::boundaries(&query).last();
    assert!(end.is_none_or(|at| eoc::text::boundary(&query, Position::Utf8(at.utf8)).is_some()));
    if accepted == 0 {
        return Err("SearchError".into());
    }
    Ok(digest(out.as_bytes()))
}

fn search_case(rng: &mut Rng) -> Case {
    let value = rng.pick(&[
        "alpha", "文", "[a-z]+", "a.b", "(B)eta", "\\d{2}", "^a", "e\u{301}",
    ]);
    Case::valid(value.as_bytes().to_vec(), vec![])
}

macro_rules! targets {
    ($($name:literal: $generate:expr => $check:expr,)*) => {
        pub const TARGETS: &[Target] = &[$(Target {
            name: $name,
            generate: $generate,
            check: $check,
        }),*];
    };
}

fn sealed(bytes: &[u8]) -> Case {
    let mut case = Case::valid(bytes.to_vec(), vec!["sealed 文".into()]);
    case.sealed = true;
    case
}

targets! {
    "docx": |rng| ooxml::word(rng, Kind::Document) => document,
    "odt": |rng| odf::text(rng, false) => document,
    "doc": legacy::doc => document,
    "rtf": snippets::rtf => document,
    "txt": snippets::plain => document,
    "dotx": |rng| ooxml::word(rng, Kind::Template) => document,
    "ott": |rng| odf::text(rng, true) => document,
    "xlsx": |rng| ooxml::workbook(rng, Kind::Document) => document,
    "ods": |rng| odf::sheet(rng, false) => document,
    "xls": legacy::xls => document,
    "xltx": |rng| ooxml::workbook(rng, Kind::Template) => document,
    "ots": |rng| odf::sheet(rng, true) => document,
    "csv": |rng| snippets::delimited(rng, ',') => delimited,
    "tsv": |rng| snippets::delimited(rng, '\t') => delimited,
    "pptx": |rng| ooxml::deck(rng, Kind::Document) => document,
    "odp": |rng| odf::slides(rng, false) => document,
    "ppt": legacy::ppt => document,
    "potx": |rng| ooxml::deck(rng, Kind::Template) => document,
    "otp": |rng| odf::slides(rng, true) => document,
    "ppsx": |rng| ooxml::deck(rng, Kind::Slideshow) => document,
    "docm": |rng| ooxml::word(rng, Kind::Macro) => document,
    "xlsm": |rng| ooxml::workbook(rng, Kind::Macro) => document,
    "pptm": |rng| ooxml::deck(rng, Kind::Macro) => document,
    "encrypted-ooxml": |_| sealed(SEALED_OFFICE) => document,
    "encrypted-odf": |_| sealed(SEALED_ODF) => document,
    "repair": damaged => repair,
    "external-cache": external_cache => external,
    "clip-html": clips::html => clips::read_markup,
    "clip-rtf": snippets::rtf => clips::read_rich_text,
    "merge-text": |rng| snippets::delimited(rng, ',').uncertain() => merge_records,
    "merge-sheet": merge_book => merge_sheet,
    "formula": snippets::formula => formula,
    "open-formula": snippets::open_formula => open_formula,
    "pivot-formula": pivot_formula_case => pivot_formula,
    "number-format": snippets::number_format => number_format,
    "halves": halves_case => halves,
    "omml": omml_case => omml,
    "mathml": mathml_case => mathml,
    "chart-ooxml": snippets::chart => chart,
    "chart-odf": snippets::open_chart => chart,
    "chart-embedded": snippets::embedded_chart => embedded_chart,
    "image-png": |rng| images::raster(rng, image::ImageFormat::Png) => picture,
    "image-gray": images::grayscale_png => picture,
    "image-jpeg": |rng| images::raster(rng, image::ImageFormat::Jpeg) => picture,
    "image-gif": |rng| images::raster(rng, image::ImageFormat::Gif) => picture,
    "image-webp": |rng| images::raster(rng, image::ImageFormat::WebP) => picture,
    "image-bmp": |rng| images::raster(rng, image::ImageFormat::Bmp) => picture,
    "image-tiff": images::tiff => picture,
    "image-svg": images::svg => picture,
    "image-emf": images::emf => picture,
    "image-wmf": images::wmf => picture,
    "font": font_case => font,
    "word-list": snippets::words => spelling,
    "captions": snippets::captions => captions,
    "motion-path": motion_case => motion,
    "animation-formula": animated_case => animated,
    "labels": locale_case => locale,
    "search": search_case => search,
    "media-container": shows::clip => shows::container,
    "show-checkpoint": shows::record => shows::checkpoint,
    "recovery": streams::point => streams::streams,
    "clip": packages::package => packages::unpack,
}
