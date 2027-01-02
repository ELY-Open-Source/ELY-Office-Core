//! Generated and damaged calls through the C interface, compared with the same calls in Rust.
mod common;
#[path = "generated/operations.rs"]
mod operations;
#[path = "generated/refresh.rs"]
mod refresh;
#[allow(dead_code)]
#[path = "../../eoc/tests/robust/rng.rs"]
mod rng;

use std::cell::Cell;
use std::fs;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr::{from_mut, null, null_mut};

use common::{builds, scratch};
use eoc::{DocumentApp, FileFormat, SaveTarget, Session};
use eoc_ffi::*;
use rng::Rng;

const WORDS: &str = "a文é\n1";

fn seeds() -> u64 {
    std::env::var("EOC_ROBUST_CASES").map_or(200, |value| value.parse().unwrap())
}

/// A zeroed structure with its header.
fn sized<T: Copy>() -> T {
    // SAFETY: Every structure of eoc.h accepts zero bytes, and each used here starts with two u32.
    unsafe {
        let mut value: T = zeroed();
        from_mut(&mut value)
            .cast::<[u32; 2]>()
            .write([size_of::<T>() as u32, EOC_STRUCT_VERSION]);
        value
    }
}

fn message() -> String {
    let mut error: eoc_error = sized();
    // SAFETY: The structure is writable.
    assert_eq!(unsafe { eoc_last_error(&mut error) }, EOC_OK);
    let key = &error.key[..error.key_length as usize];
    key.iter()
        .map(|&c| char::from(c.to_ne_bytes()[0]))
        .collect()
}

/// No input may reach a panic, which the interface reports as an internal error.
fn done(status: eoc_status) -> bool {
    assert_ne!(status, EOC_INTERNAL_ERROR, "{}", message());
    status == EOC_OK
}

fn must(status: eoc_status) {
    assert!(done(status), "{}", message());
}

struct Host(eoc_engine);

impl Host {
    fn new() -> Self {
        let mut engine = 0;
        // SAFETY: Null options select the defaults, and the handle is writable.
        must(unsafe { eoc_engine_create(EOC_ABI_VERSION, null(), &mut engine) });
        Self(engine)
    }

    fn open(&self, bytes: &[u8]) -> Option<Paper> {
        let mut options: eoc_open_options = sized();
        (options.data, options.length) = (bytes.as_ptr(), bytes.len() as u64);
        let mut document = 0;
        // SAFETY: The options and the bytes stay readable during the call.
        done(unsafe { eoc_document_open(self.0, &options, &mut document) }).then(|| Paper(document))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        must(eoc_engine_close(self.0));
    }
}

struct Paper(eoc_document);

impl Drop for Paper {
    fn drop(&mut self) {
        must(eoc_document_close(self.0));
    }
}

type Texts = Vec<(u64, Option<String>)>;

/// # Safety
/// The text must point to readable bytes that live during the call.
unsafe fn owned(text: eoc_text) -> String {
    let data = match text.length {
        0 => &[],
        // SAFETY: The caller guarantees the range.
        n => unsafe { std::slice::from_raw_parts(text.data.cast(), n as usize) },
    };
    String::from_utf8(data.to_vec()).unwrap()
}

/// The first cells of a table, which is where the edits below go.
fn cells(snapshot: eoc_snapshot, object: u64) -> String {
    let mut out = String::new();
    for index in 0..9 {
        let target = eoc_target {
            object,
            row: index / 3,
            column: index % 3,
            kind: EOC_TARGET_CELL,
            reserved: 0,
        };
        let mut cell: eoc_cell_result = sized();
        // SAFETY: Both structures are valid, and a text lives as long as its snapshot.
        unsafe {
            if done(eoc_snapshot_cell(snapshot, &target, &mut cell)) {
                let text = owned(cell.text);
                out.push_str(&format!(
                    "{} {} {} {text};",
                    cell.state, cell.value_kind, cell.number
                ));
            }
        }
    }
    out
}

impl Paper {
    fn revision(&self) -> eoc_revision {
        let mut info: eoc_document_info = sized();
        // SAFETY: The structure is writable.
        must(unsafe { eoc_document_info_get(self.0, &mut info) });
        info.revision
    }

    /// The objects in order with the text of those that have one, or the cells of a table.
    fn objects(&self) -> Texts {
        let mut snapshot = 0;
        let mut info: eoc_snapshot_info = sized();
        // SAFETY: Handles and structures are writable, and a text lives as long as its snapshot.
        unsafe {
            must(eoc_document_snapshot(self.0, &mut snapshot));
            must(eoc_snapshot_info_get(snapshot, &mut info));
            let objects = (0..info.object_count)
                .map(|index| {
                    let mut object: eoc_object_info = sized();
                    must(eoc_snapshot_object(snapshot, index, &mut object));
                    let target = eoc_target {
                        object: object.object,
                        ..zeroed()
                    };
                    let mut text: eoc_text = zeroed();
                    let found = done(eoc_snapshot_text(snapshot, &target, &mut text));
                    let text = if object.kind == EOC_OBJECT_TABLE {
                        Some(cells(snapshot, object.object))
                    } else {
                        found.then(|| owned(text))
                    };
                    (object.object, text)
                })
                .collect();
            must(eoc_snapshot_release(snapshot));
            objects
        }
    }

    fn undo(&self) {
        let now = self.revision();
        let mut undone = now;
        // SAFETY: Both revisions are valid values.
        must(unsafe { eoc_document_undo(self.0, &now, &mut undone) });
    }
}

fn blank(rng: &mut Rng) -> Vec<u8> {
    use eoc::{Conformance::Transitional, OdfVersion::V1_4};
    let formats = [
        FileFormat::Docx(Transitional),
        FileFormat::Xlsx(Transitional),
        FileFormat::Pptx(Transitional),
        FileFormat::Odt(V1_4),
        FileFormat::Ods(V1_4),
        FileFormat::Odp(V1_4),
    ];
    empty(formats[rng.below(formats.len())])
}

fn empty(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let file = session.create(format).unwrap();
    let snapshot = session.document(file).unwrap().snapshot().unwrap();
    session.encode(&snapshot, SaveTarget::NewFile).unwrap()
}

fn damage(rng: &mut Rng, bytes: &mut Vec<u8>) {
    for _ in 0..rng.below(4) {
        let at = rng.below(bytes.len());
        match rng.below(3) {
            0 => bytes[at] ^= 1 << rng.below(8),
            1 => bytes.truncate(at.max(1)),
            _ => bytes.insert(at, rng.next() as u8),
        }
    }
}

#[test]
fn files_are_probed_and_opened_as_in_rust() {
    let host = Host::new();
    for seed in 0..seeds() {
        eprintln!("open seed {seed}");
        let mut rng = Rng::new(rng::mix(seed, "open"));
        let mut bytes = blank(&mut rng);
        damage(&mut rng, &mut bytes);
        let extension = rng.pick(&["", "docx", "xlsx", "ods", "文"]);
        let expected = eoc::probe(&bytes, (!extension.is_empty()).then_some(extension));
        let mut info: eoc_probe_info = sized();
        // SAFETY: Both ranges are readable and the structure is writable.
        let found = done(unsafe {
            eoc_probe(
                bytes.as_ptr(),
                bytes.len() as u64,
                extension.as_ptr().cast(),
                extension.len() as u64,
                &mut info,
            )
        });
        assert_eq!(found, expected.is_ok(), "{expected:?}");
        if let Ok(probe) = expected {
            assert_eq!(info.read_only, u32::from(probe.read_only));
            assert_eq!(info.extension_conflict, u32::from(probe.extension_conflict));
        }
        let expected = Session::default().open_bytes(&bytes);
        assert_eq!(
            host.open(&bytes).is_some(),
            expected.is_ok(),
            "{expected:?}"
        );
    }
}

fn edit(rng: &mut Rng, objects: &Texts) -> eoc_edit {
    let mut edit: eoc_edit = sized();
    edit.kind = rng.between(1, 5) as u32;
    if edit.kind != EOC_EDIT_INSERT_PARAGRAPH || rng.one_in(9) {
        edit.target = target(rng, objects, edit.kind == EOC_EDIT_SET_CELL);
    }
    if matches!(edit.kind, EOC_EDIT_REPLACE_TEXT | EOC_EDIT_MOVE_OBJECT) {
        edit.start = rng.below(4) as u64;
    }
    if edit.kind == EOC_EDIT_REPLACE_TEXT {
        edit.end = edit.start + rng.below(4) as u64;
    }
    if edit.kind <= EOC_EDIT_SET_CELL {
        // Some ends fall inside a character, which the interface must refuse.
        edit.text = WORDS.as_ptr().cast();
        edit.text_length = rng.below(WORDS.len() + 1) as u64;
    }
    if edit.kind == EOC_EDIT_SET_CELL {
        edit.value_kind = rng.below(7) as u32;
        edit.number = rng.below(3) as f64;
        if edit.value_kind == EOC_VALUE_NUMBER {
            edit.text_length = 0;
        }
    }
    match rng.below(20) {
        0 => edit.version = rng.below(3) as u32,
        // Never more than the real size, or the call would read past the array.
        1 => edit.size = rng.below(11) as u32 * 8,
        2 => edit.kind = rng.next() as u32,
        3 => edit.target.reserved = 1,
        4 => edit.text = null(),
        5 => edit.number = f64::NAN,
        _ => {}
    }
    edit
}

fn target(rng: &mut Rng, objects: &Texts, cell: bool) -> eoc_target {
    let object = match objects.len() {
        0 => rng.next(),
        _ if rng.one_in(9) => rng.next() % 9,
        count => objects[rng.below(count)].0,
    };
    let cell = cell != rng.one_in(9);
    let mut place = || if cell { rng.below(3) as u32 } else { 0 };
    eoc_target {
        object,
        row: place(),
        column: place(),
        kind: u32::from(cell),
        reserved: 0,
    }
}

#[test]
fn an_edit_list_is_applied_as_a_whole_or_not_at_all() {
    let host = Host::new();
    let mut accepted = 0;
    for seed in 0..seeds() {
        eprintln!("edit seed {seed}");
        let mut rng = Rng::new(rng::mix(seed, "edit"));
        let paper = host.open(&blank(&mut rng)).unwrap();
        for _ in 0..6 {
            let (before, objects) = (paper.revision(), paper.objects());
            let edits: Vec<_> = (0..1 + rng.below(3))
                .map(|_| edit(&mut rng, &objects))
                .collect();
            let mut expected = before;
            expected.revision += u64::from(rng.one_in(9));
            let mut changed = vec![0; edits.len()];
            let mut after = expected;
            let ids = if rng.one_in(3) {
                null_mut()
            } else {
                changed.as_mut_ptr()
            };
            // SAFETY: Every range is as long as declared, and `ids` has room for all edits.
            let applied = done(unsafe {
                eoc_document_edit(
                    paper.0,
                    &expected,
                    edits.as_ptr(),
                    edits.len() as u64,
                    ids,
                    &mut after,
                )
            });
            let now = paper.revision();
            let edited = paper.objects();
            if !applied || now.revision == before.revision {
                assert_eq!(now.revision, before.revision);
                assert_eq!(edited, objects);
                continue;
            }
            assert_eq!(expected.revision, before.revision);
            assert_eq!(after.revision, now.revision);
            assert_eq!(now.revision, before.revision + 1);
            // An edit that changes nothing gets a revision, but no step to undo.
            if edited == objects {
                continue;
            }
            accepted += 1;
            paper.undo();
            assert_eq!(paper.objects(), objects);
            let mut redone = now;
            // SAFETY: Both revisions are valid values.
            unsafe {
                assert!(!done(eoc_document_redo(paper.0, &now, &mut redone)));
                let from = paper.revision();
                must(eoc_document_redo(paper.0, &from, &mut redone));
            }
            assert_eq!(paper.objects(), edited);
        }
    }
    assert!(accepted > 0);
}

#[test]
fn typing_in_a_view_changes_the_document_once_or_not_at_all() {
    let host = Host::new();
    let mut typed = 0;
    for seed in 0..seeds() {
        eprintln!("view seed {seed}");
        let mut rng = Rng::new(rng::mix(seed, "view"));
        let paper = host.open(&blank(&mut rng)).unwrap();
        let mut view = 0;
        // SAFETY: The handle is writable.
        must(unsafe { eoc_view_attach(paper.0, 6_000_000, 9_000_000, &mut view) });
        for _ in 0..10 {
            let (before, objects) = (paper.revision(), paper.objects());
            let mut expected = before;
            expected.revision += u64::from(rng.one_in(9));
            let cell = rng.one_in(2);
            let place = target(&mut rng, &objects, cell);
            let (mode, offset) = (rng.below(4) as u32, rng.below(6) as u64);
            let length = rng.below(WORDS.len() + 1) as u64;
            let mut after = expected;
            // SAFETY: Every value is readable or writable, and the text is as long as declared.
            let changed = unsafe {
                let text = WORDS.as_ptr().cast();
                match rng.below(5) {
                    0 => {
                        done(eoc_view_select(view, &expected, &place, mode));
                        false
                    }
                    1 | 2 => {
                        done(eoc_view_select_text(view, &expected, &place, offset, mode));
                        false
                    }
                    3 => done(eoc_view_type_text(
                        view, &expected, text, length, &mut after,
                    )),
                    _ => done(eoc_view_delete_text(view, &expected, mode, &mut after)),
                }
            };
            let now = paper.revision();
            if now.revision == before.revision {
                assert_eq!(paper.objects(), objects);
                continue;
            }
            assert!(changed);
            typed += 1;
            assert_eq!(expected.revision, before.revision);
            assert_eq!(
                (after.revision, now.revision),
                (before.revision + 1, before.revision + 1)
            );
        }
        must(eoc_view_release(view));
    }
    assert!(typed > 0);
}

const SECRET: &[u8] = b"test-only";

/// A worker process with its documents.
struct Desk(eoc_worker, Cell<bool>);

impl Drop for Desk {
    fn drop(&mut self) {
        must(eoc_worker_close(self.0));
    }
}

fn start(host: &Host, program: &Path, folder: &Path, app: u32) -> Option<Desk> {
    let (program, folder) = (program.to_str().unwrap(), folder.to_str().unwrap());
    let mut options: eoc_worker_options = sized();
    options.program = program.as_ptr().cast();
    options.program_length = program.len() as u64;
    options.directory = folder.as_ptr().cast();
    options.directory_length = folder.len() as u64;
    options.app = app;
    let mut worker = 0;
    // SAFETY: The options and both paths stay readable, and the handle is writable.
    let status = unsafe { eoc_worker_start(host.0, &options, &mut worker) };
    if status == EOC_VERSION_MISMATCH {
        return None;
    }
    must(status);
    Some(Desk(worker, Cell::new(false)))
}

impl Desk {
    /// The features of a test run can differ from those of the clients, and only the worker of the
    /// same build is accepted. Cargo keeps test programs elsewhere, so the search begins at the clients.
    fn new(host: &Host, folder: &Path, app: u32) -> Self {
        let clients = &builds().worker;
        let name = clients.file_name().unwrap();
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let target = clients.ancestors().nth(2).unwrap();
        let mut programs = vec![clients.clone(), target.join(profile).join(name)];
        // With --target the programs lie below the name of the platform.
        for entry in fs::read_dir(target).unwrap() {
            let entry = entry.unwrap();
            let platform = entry.file_name();
            if platform
                .to_str()
                .unwrap()
                .starts_with(std::env::consts::ARCH)
            {
                programs.push(entry.path().join(profile).join(name));
            }
        }
        let mut programs = programs.iter().filter(|path| path.is_file());
        let desk = programs.find_map(|program| start(host, program, folder, app));
        desk.expect("no worker of this build")
    }

    /// Every second call runs as a task and must end the same way.
    fn turn(&self) -> bool {
        self.1.replace(!self.1.get())
    }

    fn open(&self, options: &eoc_worker_file_options) -> Option<u64> {
        let mut document = 0;
        if self.turn() {
            // SAFETY: The callers keep the path and the credential readable, and the handle is writable.
            let begun = unsafe { eoc_worker_open_file_async(self.0, options, &mut document) };
            return result(begun, document);
        }
        // SAFETY: The callers keep the path and the credential readable, and the number is writable.
        let opened = done(unsafe { eoc_worker_open_file(self.0, options, &mut document) });
        assert_eq!(opened, document != 0);
        opened.then_some(document)
    }

    fn info(&self, document: u64) -> eoc_worker_document_info {
        let mut info = sized();
        // SAFETY: The structure is writable.
        must(unsafe { eoc_worker_document_info_get(self.0, document, &mut info) });
        info
    }

    fn run(&self, document: u64, command: u32, text: &str) -> eoc_worker_state {
        let (revision, mut state) = (self.info(document).revision.revision, sized());
        let (text, length) = (text.as_ptr().cast(), text.len() as u64);
        // SAFETY: The text is as long as declared and the structure is writable.
        must(unsafe {
            eoc_worker_execute(
                self.0, document, revision, command, text, length, &mut state,
            )
        });
        state
    }
}

fn file(path: &str, secret: &[u8]) -> eoc_worker_file_options {
    let mut options: eoc_worker_file_options = sized();
    options.path = path.as_ptr().cast();
    options.path_length = path.len() as u64;
    options.credential = secret.as_ptr();
    options.credential_length = secret.len() as u64;
    options
}

/// The length of a path that ends within the last letter of the file's name.
fn broken(path: &Path) -> u64 {
    let end = path.extension().unwrap().len() + 2;
    (path.to_str().unwrap().len() - end) as u64
}

/// How many objects a file holds, or `None` when it cannot be read.
fn held(bytes: &[u8]) -> Option<u64> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).ok()?;
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    Some(snapshot.model().order().len() as u64)
}

/// Opens a file after a damaged call that must not open it.
fn opened(desk: &Desk, rng: &mut Rng, path: &Path) -> Option<u64> {
    let good = file(path.to_str().unwrap(), &[]);
    let mut bad = good;
    match rng.below(6) {
        0 => bad.version = 2 + rng.below(3) as u32,
        1 => bad.size = rng.below(5) as u32 * 8,
        2 => bad.path = null(),
        3 => bad.path_length = broken(path),
        4 => bad.path_length = 0,
        _ => bad.credential_length = 1 + rng.below(9) as u64,
    }
    if bad.credential_length != 0 {
        bad.credential = null();
    }
    assert_eq!(desk.open(&bad), None);
    desk.open(&good)
}

/// Where a document is saved: a new file, another one, its own, a missing folder or a folder.
fn place(rng: &mut Rng, folder: &Path, own: &Path, name: &str) -> (PathBuf, usize) {
    let kind = rng.below(5);
    let path = match kind {
        0 => folder.join(name),
        1 => {
            let path = folder.join(format!("taken-{name}"));
            fs::write(&path, "taken").unwrap();
            path
        }
        2 => own.to_path_buf(),
        3 => folder.join("missing").join(name),
        _ => {
            let path = folder.join(format!("folder-{name}"));
            fs::create_dir_all(&path).unwrap();
            path
        }
    };
    (path, kind)
}

#[test]
fn files_of_a_worker_open_as_in_rust_and_are_saved_whole_or_not_at_all() {
    use eoc::{Conformance::Transitional, OdfVersion::V1_4};
    let host = Host::new();
    let folder = scratch("worker-files");
    let (mut found, mut saved) = (0, 0);
    for (app, number) in [
        (DocumentApp::Doc, EOC_APP_DOC),
        (DocumentApp::Table, EOC_APP_TABLE),
        (DocumentApp::Show, EOC_APP_SHOW),
    ] {
        let desk = Desk::new(&host, &folder.join(format!("kept-{number}")), number);
        for seed in 0..seeds() / 4 {
            eprintln!("worker {app:?} seed {seed}");
            let mut rng = Rng::new(rng::mix(seed, &format!("worker {number}")));
            let (format, extension) = match (rng.one_in(2), app) {
                (true, DocumentApp::Doc) => (app.odf(V1_4), "odt"),
                (true, DocumentApp::Table) => (app.odf(V1_4), "ods"),
                (true, DocumentApp::Show) => (app.odf(V1_4), "odp"),
                (_, DocumentApp::Doc) => (app.ooxml(Transitional), "docx"),
                (_, DocumentApp::Table) => (app.ooxml(Transitional), "xlsx"),
                (_, DocumentApp::Show) => (app.ooxml(Transitional), "pptx"),
            };
            let whole = empty(format);
            let mut bytes = whole.clone();
            damage(&mut rng, &mut bytes);
            let mut own = folder.join(format!("{number}-{seed}-文.{extension}"));
            fs::write(&own, &bytes).unwrap();
            let expected = held(&bytes);
            let document = opened(&desk, &mut rng, &own);
            assert_eq!(document.is_some(), expected.is_some());
            let Some(document) = document else { continue };
            found += 1;
            for round in 0..3 {
                let state = if app == DocumentApp::Doc {
                    desk.run(document, EOC_WORKER_INSERT_PARAGRAPH, "more")
                } else {
                    desk.run(document, EOC_WORKER_INSPECT, "")
                };
                let name = format!("{number}-{seed}-{round}-文.{extension}");
                let (path, kind) = place(&mut rng, &folder, &own, &name);
                let replace = rng.below(3) as u32;
                let text = path.to_str().unwrap();
                let (mut length, cut) = (text.len() as u64, rng.one_in(6));
                if cut {
                    length = broken(&path);
                }
                let (before, mut info) = (fs::read(&path).ok(), sized());
                // SAFETY: The path is at least as long as declared and the structure is writable.
                let written = unsafe {
                    let text = text.as_ptr().cast();
                    if desk.turn() {
                        let mut task = 0;
                        let begun = eoc_worker_save_as_async(
                            desk.0, document, text, length, replace, &mut task,
                        );
                        result(begun, task).is_some()
                    } else {
                        done(eoc_worker_save_as(
                            desk.0, document, text, length, replace, &mut info,
                        ))
                    }
                };
                let allowed = match kind {
                    0 | 2 => !cut && replace < 2,
                    1 => !cut && replace == 1,
                    _ => false,
                };
                // A damaged file can open and still hold something that no new file may have.
                if bytes == whole || !allowed {
                    assert_eq!(written, allowed, "{kind} {replace} {cut} {}", message());
                }
                let after = fs::read(&path).ok();
                let now = desk.info(document);
                assert_eq!(now.revision.revision, state.revision);
                if written {
                    assert_eq!(held(&after.unwrap()), Some(state.object_count));
                    assert_eq!((now.modified, now.saved_revision), (0, state.revision));
                    (own, saved) = (path, saved + 1);
                } else {
                    assert_eq!(after, before);
                }
            }
            must(eoc_worker_discard_document(desk.0, document));
        }
    }
    assert!(found > 0 && saved > 0);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_lost_document_is_taken_over_only_with_its_own_branch_and_credential() {
    let host = Host::new();
    let folder = scratch("worker-lost");
    let params = msoffice_crypto::EncryptParams {
        spin_count: 1000,
        ..Default::default()
    };
    let plain = empty(DocumentApp::Doc.default_format());
    let secret = std::str::from_utf8(SECRET).unwrap();
    let sealed = msoffice_crypto::encrypt_ooxml_with_params(&plain, secret, params).unwrap();
    let path = folder.join("sealed.docx");
    fs::write(&path, &sealed).unwrap();
    let path = path.to_str().unwrap();
    let kept = folder.join("kept");

    let desk = Desk::new(&host, &kept, EOC_APP_DOC);
    for wrong in [&b""[..], b"test-onlY", b"test-only\0", b"\xff"] {
        assert_eq!(desk.open(&file(path, wrong)), None);
        assert_eq!(desk.open_bytes(&sealed, wrong), None);
    }
    let loose = desk.open_bytes(&sealed, SECRET).unwrap();
    assert_eq!(desk.info(loose).has_file, 0);
    must(eoc_worker_close_document(desk.0, loose));
    let document = desk.open(&file(path, SECRET)).unwrap();
    let state = desk.run(document, EOC_WORKER_INSERT_PARAGRAPH, "left behind");
    // Closing the worker keeps the change for the next one.
    drop(desk);

    let desk = Desk::new(&host, &kept, EOC_APP_DOC);
    let mut lost: eoc_worker_lost = sized();
    // SAFETY: The structure is writable.
    must(unsafe { eoc_worker_recover_lost(desk.0, &mut lost) });
    assert_eq!((lost.status, lost.document), (EOC_PASSWORD_REQUIRED, 0));
    must(eoc_buffer_release(lost.path));
    let recover = |branch: *const u64, secret: &[u8]| {
        let (mut document, length) = (0, secret.len() as u64);
        // SAFETY: The branch is null or two numbers, the credential is readable, the output writable.
        let found = done(unsafe {
            eoc_worker_recover_branch(desk.0, branch, secret.as_ptr(), length, &mut document)
        });
        assert_eq!(found, document != 0);
        found.then_some(document)
    };
    for seed in 0..seeds() / 8 {
        eprintln!("branch seed {seed}");
        let mut rng = Rng::new(rng::mix(seed, "branch"));
        let (mut branch, mut secret) = (lost.branch, SECRET.to_vec());
        match rng.below(4) {
            0 => branch[rng.below(2)] ^= 1 << rng.below(64),
            1 => secret.truncate(rng.below(SECRET.len())),
            2 => secret[rng.below(SECRET.len())] ^= 1 << rng.below(8),
            _ => branch = [rng.next(), rng.next()],
        }
        assert_eq!(recover(branch.as_ptr(), &secret), None);
    }
    assert_eq!(recover(null(), SECRET), None);
    let document = recover(lost.branch.as_ptr(), SECRET).unwrap();
    let again = desk.run(document, EOC_WORKER_INSPECT, "");
    assert_eq!(again.object_count, state.object_count);
    // The same branch gives the same document, and still only with its credential.
    assert_eq!(recover(lost.branch.as_ptr(), b"wrong"), None);
    assert_eq!(recover(lost.branch.as_ptr(), SECRET), Some(document));
    must(eoc_worker_discard_document(desk.0, document));
    drop(desk);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");

/// One file opened in this process and in a worker. Each side numbers its objects itself.
struct Twins<'a> {
    desk: &'a Desk,
    paper: Paper,
    document: u64,
    view: eoc_view,
    window: u64,
    /// What the generated calls really did: pasted, composed, found, replaced and pasted a clip.
    reached: &'a [Cell<u32>; 5],
}

#[derive(Clone, Copy)]
enum Insert {
    Paste,
    Compose,
}

fn note(reached: &Cell<u32>, happened: bool) {
    reached.set(reached.get() + u32::from(happened));
}

fn texts(objects: &Texts) -> Vec<&Option<String>> {
    objects.iter().map(|(_, text)| text).collect()
}

/// The same place on the other side. A number that names nothing here names nothing there.
fn twin(mut at: eoc_target, from: &Texts, to: &Texts) -> eoc_target {
    if at.object != 0 {
        let index = from.iter().position(|(id, _)| *id == at.object);
        at.object = index.map_or(u64::MAX, |index| to[index].0);
    }
    at
}

/// What a call that started a task came to. A save has nothing to take and gives 0.
fn result(begun: eoc_status, task: eoc_task) -> Option<u64> {
    if !done(begun) {
        return None;
    }
    let (mut info, mut value): (eoc_task_info, _) = (sized(), 0);
    // SAFETY: The structure and the handle are writable.
    unsafe {
        must(eoc_task_wait(task, EOC_WAIT_FOREVER));
        must(eoc_task_info_get(task, &mut info));
        assert_ne!(info.status, EOC_INTERNAL_ERROR);
        if !matches!(
            info.result,
            EOC_RESULT_NONE | EOC_RESULT_UNCHANGED | EOC_RESULT_REVISION
        ) {
            must(eoc_task_take(task, &mut value));
        }
    }
    must(eoc_task_release(task));
    (info.status == EOC_OK).then_some(value)
}

fn finished(task: eoc_task) -> eoc_task_info {
    let mut info: eoc_task_info = sized();
    // SAFETY: The structure is writable.
    unsafe {
        must(eoc_task_wait(task, EOC_WAIT_FOREVER));
        must(eoc_task_info_get(task, &mut info));
    }
    assert_ne!(info.status, EOC_INTERNAL_ERROR);
    must(eoc_task_release(task));
    info
}

/// The bytes of a buffer, which is released.
fn taken(buffer: eoc_buffer) -> Vec<u8> {
    // SAFETY: The bytes live until the release, and the structure is writable.
    unsafe {
        let mut bytes: eoc_bytes = zeroed();
        must(eoc_buffer_data(buffer, &mut bytes));
        let data = match bytes.length {
            0 => Vec::new(),
            n => std::slice::from_raw_parts(bytes.data, n as usize).to_vec(),
        };
        must(eoc_buffer_release(buffer));
        data
    }
}

fn edit_target() -> eoc_target {
    eoc_target {
        object: 0,
        row: 0,
        column: 0,
        kind: 0,
        reserved: 0,
    }
}

/// The matches of a search with the place of their object instead of its number.
fn matches(found: eoc_matches, objects: &Texts) -> Vec<(Option<usize>, [u64; 5])> {
    let mut out = Vec::new();
    loop {
        let (mut range, mut count): (eoc_selection, _) = (sized(), 0);
        // SAFETY: The structure and the number are writable.
        let more =
            done(unsafe { eoc_matches_get(found, out.len() as u64, &mut range, &mut count) });
        assert_eq!(more, (out.len() as u64) < count);
        if !more {
            break;
        }
        let at = range.target;
        let place = objects.iter().position(|(id, _)| *id == at.object);
        let (row, column) = (at.row.into(), at.column.into());
        out.push((
            place,
            [row, column, at.kind.into(), range.anchor, range.focus],
        ));
    }
    must(eoc_matches_release(found));
    out
}

impl Desk {
    fn open_bytes(&self, bytes: &[u8], secret: &[u8]) -> Option<u64> {
        let mut document = 0;
        let (length, secret_length) = (bytes.len() as u64, secret.len() as u64);
        if self.turn() {
            // SAFETY: Both ranges are readable and the handle is writable.
            let begun = unsafe {
                eoc_worker_open_bytes_async(
                    self.0,
                    bytes.as_ptr(),
                    length,
                    secret.as_ptr(),
                    secret_length,
                    &mut document,
                )
            };
            return result(begun, document);
        }
        // SAFETY: Both ranges are readable and the number is writable.
        let opened = done(unsafe {
            eoc_worker_open_bytes(
                self.0,
                bytes.as_ptr(),
                length,
                secret.as_ptr(),
                secret_length,
                &mut document,
            )
        });
        opened.then_some(document)
    }

    /// As `Paper::objects`, for a document of this worker.
    fn objects(&self, document: u64) -> Texts {
        let info = self.info(document);
        let now = info.revision;
        let text = |target: &eoc_target| {
            let mut buffer = 0;
            // SAFETY: Both values are readable and the handle is writable.
            let found =
                done(unsafe { eoc_worker_text(self.0, document, &now, target, &mut buffer) });
            found.then(|| String::from_utf8(taken(buffer)).unwrap())
        };
        let cells = |object| {
            let mut out = String::new();
            for index in 0..9 {
                let target = eoc_target {
                    object,
                    row: index / 3,
                    column: index % 3,
                    kind: EOC_TARGET_CELL,
                    reserved: 0,
                };
                let (mut cell, mut buffer): (eoc_cell_result, _) = (sized(), 0);
                // SAFETY: Every value is valid, and a text lives as long as its buffer.
                unsafe {
                    if done(eoc_worker_cell(
                        self.0,
                        document,
                        &now,
                        &target,
                        &mut cell,
                        &mut buffer,
                    )) {
                        let text = owned(cell.text);
                        must(eoc_buffer_release(buffer));
                        out.push_str(&format!(
                            "{} {} {} {text};",
                            cell.state, cell.value_kind, cell.number
                        ));
                    }
                }
            }
            out
        };
        (0..info.object_count)
            .map(|index| {
                let mut object: eoc_object_info = sized();
                // SAFETY: The revision is readable and the structure is writable.
                must(unsafe { eoc_worker_object(self.0, document, &now, index, &mut object) });
                let id = object.object;
                let target = eoc_target {
                    object: id,
                    row: 0,
                    column: 0,
                    kind: EOC_TARGET_OBJECT,
                    reserved: 0,
                };
                let found = text(&target);
                let table = object.kind == EOC_OBJECT_TABLE;
                (id, if table { Some(cells(id)) } else { found })
            })
            .collect()
    }
}

impl<'a> Twins<'a> {
    fn open(
        host: &Host,
        desk: &'a Desk,
        reached: &'a [Cell<u32>; 5],
        bytes: &[u8],
    ) -> Option<Self> {
        let paper = host.open(bytes);
        let document = desk.open_bytes(bytes, &[]);
        assert_eq!(document.is_some(), paper.is_some());
        let (paper, document) = (paper?, document?);
        let (mut view, mut window) = (0, 0);
        // SAFETY: The handle and the number are writable.
        unsafe {
            must(eoc_view_attach(paper.0, 6_000_000, 9_000_000, &mut view));
            must(eoc_worker_view_attach(
                desk.0,
                document,
                6_000_000,
                9_000_000,
                &mut window,
            ));
        }
        Some(Self {
            desk,
            paper,
            document,
            view,
            window,
            reached,
        })
    }

    /// Both sides hold the same content, which is returned with the numbers of each.
    fn same(&self) -> (Texts, Texts) {
        let (here, there) = (self.paper.objects(), self.desk.objects(self.document));
        assert_eq!(texts(&here), texts(&there));
        let mut info: eoc_document_info = sized();
        // SAFETY: The structure is writable.
        must(unsafe { eoc_document_info_get(self.paper.0, &mut info) });
        let other = self.desk.info(self.document);
        assert_eq!(
            (info.app, info.format, info.variant, info.revision.revision),
            (
                other.app,
                other.format,
                other.variant,
                other.revision.revision
            )
        );
        assert_eq!(
            (info.can_undo, info.can_redo),
            (other.can_undo, other.can_redo)
        );
        (here, there)
    }

    /// Gives the document the text that the selections aim at.
    fn fill(&self, app: DocumentApp) {
        let text = "a文é1";
        let mut edit: eoc_edit = sized();
        edit.kind = EOC_EDIT_INSERT_PARAGRAPH;
        if app == DocumentApp::Table {
            edit.kind = EOC_EDIT_SET_CELL;
            edit.value_kind = EOC_VALUE_TEXT;
            edit.target.object = self.paper.objects()[0].0;
            edit.target.kind = EOC_TARGET_CELL;
        }
        (edit.text, edit.text_length) = (text.as_ptr().cast(), text.len() as u64);
        self.apply(vec![edit], 0);
    }

    fn edit(&self, rng: &mut Rng) {
        let here = self.same().0;
        let late = u64::from(rng.one_in(9));
        let mut edits: Vec<_> = (0..1 + rng.below(3)).map(|_| edit(rng, &here)).collect();
        if rng.one_in(3) {
            let formula = "=A1+1";
            let edit = &mut edits[0];
            *edit = sized();
            edit.kind = EOC_EDIT_SET_CELL;
            edit.target = target(rng, &here, true);
            edit.value_kind = EOC_VALUE_FORMULA;
            edit.text = formula.as_ptr().cast();
            edit.text_length = formula.len() as u64;
        }
        self.apply(edits, late);
    }

    /// Applies the same edits on both sides, with a revision that is `late` ahead.
    fn apply(&self, mut edits: Vec<eoc_edit>, late: u64) {
        let (here, there) = self.same();
        let (mut local, mut remote) = (self.paper.revision(), self.desk.info(self.document));
        local.revision += late;
        remote.revision.revision += late;
        let mut others = edits.clone();
        for (edit, other) in edits.iter_mut().zip(&mut others) {
            other.target = twin(edit.target, &here, &there);
            edit.target = twin(edit.target, &here, &here);
        }
        let count = edits.len() as u64;
        let (mut changed, mut moved) = (vec![0; edits.len()], vec![0; edits.len()]);
        let (mut after, mut later) = (local, remote.revision);
        // SAFETY: Every range is as long as declared, and both lists have room for all edits.
        let (applied, repeated) = unsafe {
            (
                done(eoc_document_edit(
                    self.paper.0,
                    &local,
                    edits.as_ptr(),
                    count,
                    changed.as_mut_ptr(),
                    &mut after,
                )),
                done(eoc_worker_edit(
                    self.desk.0,
                    self.document,
                    &remote.revision,
                    others.as_ptr(),
                    count,
                    moved.as_mut_ptr(),
                    &mut later,
                )),
            )
        };
        assert_eq!(applied, repeated, "{}", message());
        let (here, there) = self.same();
        if applied {
            assert_eq!(after.revision, later.revision);
            let place = |objects: &Texts, id: u64| objects.iter().position(|(o, _)| *o == id);
            for (id, other) in changed.into_iter().zip(moved) {
                assert_eq!(place(&here, id), place(&there, other));
            }
        }
    }

    /// One call of every kind that has to succeed, at text that is there.
    fn plain(&self, rng: &mut Rng) {
        let counts = || [0, 1, 2, 3].map(|kind| self.reached[kind].get());
        let before = counts();
        self.input(rng, Some(Insert::Paste));
        self.input(rng, Some(Insert::Compose));
        self.find(rng, Some(false));
        self.find(rng, Some(true));
        assert_eq!(counts(), before.map(|count| count + 1));
    }

    /// Selects at two places. Returns whether something is selected. A plain call selects the first letter.
    fn select(&self, rng: &mut Rng, plain: bool) -> bool {
        let (here, there) = self.same();
        let now = self.paper.revision();
        let other = self.desk.info(self.document).revision;
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        for first in [true, false] {
            let cell = rng.one_in(2);
            let mut place = target(rng, &here, cell);
            if let Some((id, text)) = here.last().filter(|_| plain || rng.one_in(2)) {
                // Only the list of a table's cells ends like this.
                let table = text.as_ref().is_some_and(|text| text.ends_with(';'));
                place = edit_target();
                (place.object, place.kind) = (*id, u32::from(table));
            }
            let (at, to) = (twin(place, &here, &here), twin(place, &here, &there));
            let mut mode = if first { 0 } else { rng.below(4) as u32 };
            let mut offset = rng.below(6) as u64;
            if plain {
                (mode, offset) = (u32::from(!first), u64::from(first));
            }
            // SAFETY: Every value is readable.
            let (chosen, repeated) = unsafe {
                if !plain && rng.one_in(3) {
                    (
                        done(eoc_view_select(self.view, &now, &at, mode)),
                        done(eoc_worker_view_select(
                            desk, document, window, &other, &to, mode,
                        )),
                    )
                } else {
                    (
                        done(eoc_view_select_text(self.view, &now, &at, offset, mode)),
                        done(eoc_worker_view_select_text(
                            desk, document, window, &other, &to, offset, mode,
                        )),
                    )
                }
            };
            assert_eq!(chosen, repeated, "{}", message());
            if first && !chosen {
                return false;
            }
        }
        self.same_ranges();
        true
    }

    /// Both views have the same first text selection.
    fn same_ranges(&self) {
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let (mut range, mut twin_range): (eoc_selection, eoc_selection) = (sized(), sized());
        let (mut count, mut twin_count) = (0, 0);
        // SAFETY: Structures and numbers are writable.
        unsafe {
            let found = done(eoc_view_selection(self.view, 0, &mut range, &mut count));
            let repeated = done(eoc_worker_view_selection(
                desk,
                document,
                window,
                0,
                &mut twin_range,
                &mut twin_count,
            ));
            assert_eq!((found, count), (repeated, twin_count));
        }
        assert_eq!(
            (range.anchor, range.focus),
            (twin_range.anchor, twin_range.focus)
        );
    }

    /// Types or deletes at a selection.
    fn write(&self, rng: &mut Rng) {
        if !self.select(rng, false) {
            return;
        }
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let late = u64::from(rng.one_in(9));
        let (mut local, mut other) = (self.paper.revision(), self.desk.info(document).revision);
        local.revision += late;
        other.revision += late;
        let (length, direction) = (rng.below(WORDS.len() + 1) as u64, rng.below(3) as u32);
        let (mut after, mut later) = (local, other);
        let text = WORDS.as_ptr().cast();
        // SAFETY: The revisions are valid and the text is as long as declared.
        let (written, repeated) = unsafe {
            if rng.one_in(2) {
                (
                    done(eoc_view_type_text(
                        self.view, &local, text, length, &mut after,
                    )),
                    done(eoc_worker_view_type_text(
                        desk, document, window, &other, text, length, &mut later,
                    )),
                )
            } else {
                (
                    done(eoc_view_delete_text(
                        self.view, &local, direction, &mut after,
                    )),
                    done(eoc_worker_view_delete_text(
                        desk, document, window, &other, direction, &mut later,
                    )),
                )
            }
        };
        assert_eq!(written, repeated, "{}", message());
        assert_eq!(after.revision, later.revision);
        self.same();
    }

    /// Focus, actions, caret, copied text, and then a paste or a composition at a selection.
    fn input(&self, rng: &mut Rng, plain: Option<Insert>) {
        if !self.select(rng, plain.is_some()) {
            return;
        }
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let (now, other) = (self.paper.revision(), self.desk.info(document).revision);
        let focused = u32::from(plain.is_some() || !rng.one_in(6));
        must(eoc_view_set_focus(self.view, focused));
        must(eoc_worker_view_set_focus(desk, document, window, focused));
        let (mut info, mut twin_info): (eoc_view_info, eoc_view_info) = (sized(), sized());
        // SAFETY: Both structures are writable.
        unsafe {
            must(eoc_view_info_get(self.view, &mut info));
            must(eoc_worker_view_info_get(
                desk,
                document,
                window,
                &mut twin_info,
            ));
        }
        let facts = |info: &eoc_view_info| {
            let sizes = (info.targets, info.ranges, info.composition != 0);
            (sizes, info.focused, info.can_go_back)
        };
        assert_eq!(facts(&info), facts(&twin_info));
        for action in 0..12 {
            let (mut state, mut reason, mut twin_state, mut twin_reason) = (0, 0, 0, 0);
            // SAFETY: The revisions are readable and the numbers writable.
            let (told, repeated) = unsafe {
                let told = eoc_view_action(self.view, &now, action, &mut state, &mut reason);
                let told = done(told);
                let repeated = eoc_worker_view_action(
                    desk,
                    document,
                    window,
                    &other,
                    action,
                    &mut twin_state,
                    &mut twin_reason,
                );
                (told, done(repeated))
            };
            assert_eq!(
                (told, state, reason),
                (repeated, twin_state, twin_reason),
                "action {action} {}",
                message()
            );
        }
        let (index, movement) = (rng.below(3) as u64, rng.below(7) as u32);
        let extend = rng.below(3) as u32;
        let (mut text, mut twin_text) = (0, 0);
        // SAFETY: The revisions are readable and the handles writable.
        unsafe {
            let copied = done(eoc_view_copy_text(self.view, &now, index, &mut text));
            let repeated = done(eoc_worker_view_copy_text(
                desk,
                document,
                window,
                &other,
                index,
                &mut twin_text,
            ));
            assert_eq!(copied, repeated, "{}", message());
            if copied {
                assert_eq!(taken(text), taken(twin_text));
            }
            let moved = done(eoc_view_move_caret(self.view, &now, movement, extend));
            let repeated =
                eoc_worker_view_move_caret(desk, document, window, &other, movement, extend);
            assert_eq!(moved, done(repeated), "{}", message());
        }
        self.same_ranges();
        let insert = plain.unwrap_or(if rng.one_in(2) {
            Insert::Compose
        } else {
            Insert::Paste
        });
        match insert {
            Insert::Compose => self.compose(rng, &now, &other, plain.is_some()),
            Insert::Paste => self.paste(rng, &now, &other, plain.is_some()),
        }
        self.same();
    }

    fn paste(&self, rng: &mut Rng, now: &eoc_revision, other: &eoc_revision, plain: bool) {
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let mut texts = Vec::new();
        let count = if plain { 1 } else { rng.below(4) };
        for _ in 0..count {
            texts.push(eoc_text {
                data: WORDS.as_ptr().cast(),
                length: if plain {
                    4
                } else {
                    rng.below(WORDS.len() + 1) as u64
                },
            });
        }
        let (pointer, count) = (texts.as_ptr(), texts.len() as u64);
        let (mut after, mut later) = (*now, *other);
        // SAFETY: The texts are as many and as long as declared, and the revisions writable.
        let (pasted, repeated) = unsafe {
            (
                done(eoc_view_paste_text(
                    self.view, now, pointer, count, &mut after,
                )),
                done(eoc_worker_view_paste_text(
                    desk, document, window, other, pointer, count, &mut later,
                )),
            )
        };
        assert_eq!(pasted, repeated, "{}", message());
        note(&self.reached[0], pasted && after.revision > now.revision);
        assert_eq!(after.revision, later.revision);
    }

    fn compose(&self, rng: &mut Rng, now: &eoc_revision, other: &eoc_revision, plain: bool) {
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let (mut id, mut twin_id) = (0, 0);
        // SAFETY: The revisions are readable and the numbers writable.
        let (begun, repeated) = unsafe {
            (
                done(eoc_view_begin_composition(self.view, now, &mut id)),
                done(eoc_worker_view_begin_composition(
                    desk,
                    document,
                    window,
                    other,
                    &mut twin_id,
                )),
            )
        };
        assert_eq!(begun, repeated, "{}", message());
        if !begun {
            return;
        }
        let text = WORDS.as_ptr().cast();
        for _ in 0..rng.below(3) {
            let length = rng.below(WORDS.len() + 1) as u64;
            let wrong = u64::from(rng.one_in(6));
            // SAFETY: The text is as long as declared.
            unsafe {
                let updated = eoc_view_update_composition(self.view, id + wrong, text, length);
                let updated = done(updated);
                let repeated = eoc_worker_view_update_composition(
                    desk,
                    document,
                    window,
                    twin_id + wrong,
                    text,
                    length,
                    0,
                );
                assert_eq!(updated, done(repeated), "{}", message());
                // The caret lies behind the text, which only the worker shows and checks.
                assert!(!done(eoc_worker_view_update_composition(
                    desk, document, window, twin_id, text, 1, 2
                )));
            }
        }
        let (mut at, mut twin_at) = (edit_target(), edit_target());
        let (mut offset, mut twin_offset) = (0, 0);
        // SAFETY: Every output is writable.
        unsafe {
            let found = eoc_view_composition_anchor(self.view, id, &mut at, &mut offset);
            let found = done(found);
            let repeated = eoc_worker_view_composition_anchor(
                desk,
                document,
                window,
                twin_id,
                &mut twin_at,
                &mut twin_offset,
            );
            assert_eq!(found, done(repeated), "{}", message());
        }
        assert_eq!(
            (offset, at.row, at.column, at.kind),
            (twin_offset, twin_at.row, twin_at.column, twin_at.kind)
        );
        if !plain && rng.one_in(3) {
            must(eoc_view_cancel_composition(self.view, id));
            must(eoc_worker_view_cancel_composition(
                desk, document, window, twin_id,
            ));
            assert!(!done(eoc_view_cancel_composition(self.view, id)));
            assert!(!done(eoc_worker_view_cancel_composition(
                desk, document, window, twin_id
            )));
            return;
        }
        let length = if plain {
            4
        } else {
            rng.below(WORDS.len() + 1) as u64
        };
        let (mut after, mut later) = (*now, *other);
        // SAFETY: The text is as long as declared and the revisions writable.
        let (written, repeated) = unsafe {
            let written = eoc_view_commit_composition(self.view, id, text, length, &mut after);
            let written = done(written);
            let repeated = eoc_worker_view_commit_composition(
                desk, document, window, twin_id, text, length, &mut later,
            );
            (written, done(repeated))
        };
        assert_eq!(written, repeated, "{}", message());
        note(&self.reached[1], written);
        assert_eq!(after.revision, later.revision);
        if !written {
            must(eoc_view_cancel_composition(self.view, id));
            must(eoc_worker_view_cancel_composition(
                desk, document, window, twin_id,
            ));
        }
    }

    /// Searches or replaces with the same options on both sides. A plain call says whether it replaces.
    fn find(&self, rng: &mut Rng, plain: Option<bool>) {
        let (here, there) = self.same();
        let pattern = rng.pick(&["a", "文", "1", "é", "\n", "(a|1)", "[", "", "A", "n."]);
        let lend = |text: &str| eoc_text {
            data: text.as_ptr().cast(),
            length: text.len() as u64,
        };
        let mut options: eoc_find_options = sized();
        options.expected = self.paper.revision();
        options.expected.revision += u64::from(rng.one_in(9));
        options.pattern = lend(pattern);
        options.replacement = lend(rng.pick(&["", "x", "$1", "文a"]));
        (options.flags, options.scope) = (rng.below(17) as u32, rng.below(4) as u32);
        let cell = rng.one_in(2);
        let place = target(rng, &here, cell);
        (options.start, options.end) = (rng.below(4) as u64, rng.below(6) as u64);
        if plain.is_some() {
            options.expected = self.paper.revision();
            (options.pattern, options.replacement) = (lend("a"), lend("a1"));
            (options.flags, options.scope) = (0, EOC_FIND_DOCUMENT);
        }
        let mut other = options;
        options.target = twin(place, &here, &here);
        other.target = twin(place, &here, &there);
        other.expected = self.desk.info(self.document).revision;
        other.expected.revision += options.expected.revision - self.paper.revision().revision;
        let (desk, document) = (self.desk.0, self.document);
        let (mut task, mut twin_task) = (0, 0);
        if plain.unwrap_or_else(|| rng.one_in(3)) {
            // SAFETY: The options and their texts are readable and the handles writable.
            let (begun, repeated) = unsafe {
                (
                    done(eoc_document_replace_async(
                        self.paper.0,
                        &options,
                        &mut task,
                    )),
                    done(eoc_worker_replace_async(
                        desk,
                        document,
                        &other,
                        &mut twin_task,
                    )),
                )
            };
            assert_eq!(begun, repeated, "{}", message());
            if begun {
                let (mine, twins) = (finished(task), finished(twin_task));
                assert_eq!(
                    (mine.status == EOC_OK, mine.replaced),
                    (twins.status == EOC_OK, twins.replaced)
                );
                note(&self.reached[3], mine.replaced > 0);
            }
            self.same();
            return;
        }
        // SAFETY: The options and their texts are readable and the handles writable.
        let (found, repeated) = unsafe {
            let begun = eoc_document_find_async(self.paper.0, &options, &mut task);
            let found = result(begun, task);
            let begun = eoc_worker_find_async(desk, document, &other, &mut twin_task);
            (found, result(begun, twin_task))
        };
        let (found, repeated) = match (found, repeated) {
            (Some(found), Some(repeated)) => (found, repeated),
            (None, None) => return,
            different => panic!("{different:?} {}", message()),
        };
        let found = matches(found, &here);
        assert_eq!(found, matches(repeated, &there));
        note(&self.reached[2], !found.is_empty());
    }

    /// Copies, hands damaged and whole clips on and pastes them. The sides differ from here on.
    fn clips(&self, rng: &mut Rng, saved: bool) {
        let plain = rng.one_in(2);
        if !self.select(rng, plain) {
            return;
        }
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let now = self.desk.info(document).revision;
        let cut = rng.below(3) as u32;
        let mut clip: eoc_worker_clip = sized();
        // SAFETY: The revision is readable and the structure writable.
        let copied =
            done(unsafe { eoc_worker_view_copy(desk, document, window, &now, cut, &mut clip) });
        if !copied {
            return;
        }
        let part = |clip, format, index| {
            let mut part: eoc_clip_part = sized();
            // SAFETY: The structure is writable.
            let found = done(unsafe {
                eoc_worker_clip_get(desk, document, clip, format, index, &mut part)
            });
            found.then(|| (taken(part.data), part.start, part.end))
        };
        let text = part(clip.clip, EOC_CLIP_TEXT, 0).unwrap().0;
        assert!(part(clip.clip, EOC_CLIP_PICTURE, clip.pictures).is_none());
        assert!(part(clip.clip + 1, EOC_CLIP_TEXT, 0).is_none());
        if cut == 1 {
            let mut after = now;
            if rng.one_in(2) {
                let late = eoc_revision {
                    revision: now.revision + 1,
                    ..now
                };
                // SAFETY: Both revisions are valid values.
                unsafe {
                    assert!(!done(eoc_worker_finish_cut(
                        desk, document, clip.clip, &late, &mut after
                    )));
                    done(eoc_worker_finish_cut(
                        desk, document, clip.clip, &now, &mut after,
                    ));
                }
            } else {
                must(eoc_worker_abandon_cut(desk, document, clip.clip));
            }
            // A cut ends once.
            assert!(!done(eoc_worker_abandon_cut(desk, document, clip.clip)));
        }
        let whole = part(clip.clip, EOC_CLIP_PACKAGE, 0);
        assert!(whole.is_some() || !saved, "{}", message());
        for format in [EOC_CLIP_HTML, EOC_CLIP_RTF, EOC_CLIP_PACKAGE, 9] {
            let Some((mut data, start, end)) = part(clip.clip, format, 0) else {
                continue;
            };
            damage(rng, &mut data);
            let locale = rng.pick(&["en-US", "de-DE", "", "xx"]);
            let mut source: eoc_clip_source = sized();
            source.format = format;
            (source.data, source.length) = (data.as_ptr(), data.len() as u64);
            if format == EOC_CLIP_HTML {
                (source.start, source.end) = (start, end);
                source.year = 2027;
                source.locale = locale.as_ptr().cast();
                source.locale_length = locale.len() as u64;
            }
            let mut held: eoc_worker_clip = sized();
            // SAFETY: The source and its ranges are readable and the structure writable.
            done(unsafe { eoc_worker_hold_clip(desk, document, &source, &mut held) });
        }
        // A package is a file, which cannot hold what the document's own file cannot hold.
        let Some((whole, ..)) = whole else { return };
        let mut source: eoc_clip_source = sized();
        source.format = EOC_CLIP_PACKAGE;
        (source.data, source.length) = (whole.as_ptr(), whole.len() as u64);
        let (mut held, mut pasted): (eoc_worker_clip, eoc_worker_pasted) = (sized(), sized());
        // SAFETY: The source is readable and both structures are writable.
        unsafe {
            must(eoc_worker_hold_clip(desk, document, &source, &mut held));
            assert_eq!(part(held.clip, EOC_CLIP_TEXT, 0).unwrap().0, text);
            let now = self.desk.info(document).revision;
            let whole = done(eoc_worker_view_paste_clip(
                desk,
                document,
                window,
                &now,
                held.clip,
                &mut pasted,
            ));
            note(&self.reached[4], whole);
        }
    }

    fn calculate(&self, rng: &mut Rng) {
        let mut options: eoc_recalculate_options = sized();
        (options.now, options.seed) = (45_888., rng.next());
        options.command = rng.below(4) as u32;
        let mut other = options;
        options.cell_limit = 10_000;
        options.expected = self.paper.revision();
        other.expected = self.desk.info(self.document).revision;
        let (desk, document) = (self.desk.0, self.document);
        let (mut task, mut twin_task) = (0, 0);
        let mut bad = other;
        match rng.below(3) {
            0 => bad.cell_limit = 1,
            1 => bad.parallelism = 1,
            _ => bad.version = 9,
        }
        // SAFETY: The options are readable and the handles writable.
        let (begun, repeated) = unsafe {
            assert!(!done(eoc_worker_recalculate_async(
                desk,
                document,
                &bad,
                &mut twin_task
            )));
            (
                done(eoc_document_recalculate_async(
                    self.paper.0,
                    &options,
                    &mut task,
                )),
                done(eoc_worker_recalculate_async(
                    desk,
                    document,
                    &other,
                    &mut twin_task,
                )),
            )
        };
        assert_eq!(begun, repeated, "{}", message());
        if begun {
            let (here, there) = (finished(task), finished(twin_task));
            assert_eq!(
                (here.status == EOC_OK, here.failed_cells),
                (there.status == EOC_OK, there.failed_cells)
            );
        }
        self.same();
    }

    /// Sets a window as Rust would and draws it. Returns whether there was a picture.
    fn draw(&self, rng: &mut Rng) -> bool {
        use eoc::render::{Point, Viewport};
        const NUMBERS: [f64; 7] = [0., 0.5, 1., 2., -1., 95_250., f64::NAN];
        let usual = rng.one_in(2);
        let mut number = |usually: f64| {
            if usual {
                usually
            } else {
                NUMBERS[rng.below(NUMBERS.len())]
            }
        };
        let mut options: eoc_viewport = sized();
        (options.zoom, options.system_scale) = (number(0.5), number(1.));
        (options.scroll_x, options.scroll_y) = (number(0.), number(0.));
        (options.frozen_x, options.frozen_y) = (number(0.), number(0.));
        let least = usize::from(usual);
        options.width = (least + rng.below(200)) as u32;
        options.height = (least + rng.below(200)) as u32;
        options.right_to_left = if usual { 0 } else { rng.below(3) as u32 };
        let point = |x, y| Point { x, y };
        let expected = options.right_to_left < 2
            && Viewport::new(
                options.width,
                options.height,
                options.zoom,
                options.system_scale,
            )
            .and_then(|view| view.with_scroll(point(options.scroll_x, options.scroll_y)))
            .and_then(|view| view.with_frozen(point(options.frozen_x, options.frozen_y)))
            .is_ok();
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let now = self.desk.info(document).revision;
        let (mut pixels, mut tile, mut hit): (_, eoc_tile, eoc_worker_hit) = (0, sized(), sized());
        // SAFETY: Every value is readable or writable.
        unsafe {
            let set = done(eoc_worker_view_set_viewport(
                desk, document, window, &options,
            ));
            assert_eq!(set, expected, "{}", message());
            if !set {
                return false;
            }
            let (x, y) = (rng.below(220) as f64 - 10., rng.below(220) as f64 - 10.);
            done(eoc_worker_view_hit(desk, document, window, x, y, &mut hit));
            let mut late = now;
            late.revision += 1;
            self.marks(rng, &now, &late);
            assert!(!done(eoc_worker_view_paint(
                desk,
                document,
                window,
                &late,
                &mut pixels,
                &mut tile
            )));
            if !done(eoc_worker_view_paint(
                desk,
                document,
                window,
                &now,
                &mut pixels,
                &mut tile,
            )) {
                return false;
            }
        }
        assert_eq!(
            (tile.area.width, tile.area.height),
            (options.width, options.height)
        );
        let size = tile.stride * u64::from(options.height);
        assert_eq!(taken(pixels).len() as u64, size);
        true
    }

    /// Asks for the carets and selections with too little room, enough or too much.
    fn marks(&self, rng: &mut Rng, now: &eoc_revision, late: &eoc_revision) {
        let (desk, document, window) = (self.desk.0, self.document, self.window);
        let mut marks: [eoc_worker_mark; 4] = [sized(); 4];
        let damaged = rng.one_in(6);
        if damaged {
            marks[rng.below(4)].version = 2;
        }
        let capacity = if damaged { 4 } else { rng.below(5) };
        let (pointer, room, mut count) = (marks.as_mut_ptr(), capacity as u64, u64::MAX);
        // SAFETY: There is room for the marks, and every other value is readable or writable.
        unsafe {
            assert!(!done(eoc_worker_view_marks(
                desk, document, window, late, pointer, room, &mut count
            )));
            let found = done(eoc_worker_view_marks(
                desk, document, window, now, pointer, room, &mut count,
            ));
            if !found {
                assert_eq!(count, u64::MAX);
                return;
            }
        }
        assert!(!damaged);
        let (told, rest) = marks.split_at(capacity.min(count as usize));
        for mark in told {
            assert!(matches!(
                mark.kind,
                EOC_OVERLAY_CARET | EOC_OVERLAY_SELECTION
            ));
            assert!(mark.corners.iter().all(|corner| corner.is_finite()));
            assert_eq!(mark.kind == EOC_OVERLAY_CARET, mark.target.object == 0);
        }
        assert!(rest.iter().all(|mark| mark.kind == 0));
    }

    fn resources(&self, rng: &mut Rng) {
        let (desk, document) = (self.desk.0, self.document);
        let mut font = FONT.to_vec();
        damage(rng, &mut font);
        let (data, size) = (font.as_ptr(), font.len() as u64);
        let (word, length) = (rng.below(7) as u32, rng.below(WORDS.len() + 1) as u64);
        let text = WORDS.as_ptr().cast();
        // SAFETY: Both ranges are as long as declared.
        unsafe {
            assert_eq!(
                done(eoc_document_add_font(self.paper.0, data, size)),
                done(eoc_worker_add_font(desk, document, data, size))
            );
            assert_eq!(
                done(eoc_document_set_chart_word(
                    self.paper.0,
                    word,
                    text,
                    length
                )),
                done(eoc_worker_set_chart_word(
                    desk, document, word, text, length
                ))
            );
        }
        // Without a font that can be used nothing is drawn.
        let (data, size) = (FONT.as_ptr(), FONT.len() as u64);
        // SAFETY: The font is as long as declared.
        unsafe {
            must(eoc_document_add_font(self.paper.0, data, size));
            must(eoc_worker_add_font(desk, document, data, size));
        }
        self.same();
    }

    /// Encodes both sides and notes the bytes of the worker as stored. Returns whether its format can hold it.
    fn store(&self) -> bool {
        let (desk, document) = (self.desk.0, self.document);
        let now = self.desk.info(document).revision;
        let (mut snapshot, mut here, mut there) = (0, 0, 0);
        // SAFETY: The revision is readable and the handles are writable.
        let (saved, repeated) = unsafe {
            must(eoc_document_snapshot(self.paper.0, &mut snapshot));
            let saved = eoc_document_save(self.paper.0, snapshot, EOC_SAVE_NEW_FILE, &mut here);
            let saved = done(saved);
            must(eoc_snapshot_release(snapshot));
            (
                saved,
                if self.desk.turn() {
                    let mut task = 0;
                    let begun = eoc_worker_encode_async(desk, document, &now, &mut task);
                    let found = result(begun, task);
                    there = found.unwrap_or_default();
                    found.is_some()
                } else {
                    done(eoc_worker_encode(desk, document, &now, &mut there))
                },
            )
        };
        assert_eq!(saved, repeated, "{}", message());
        if !saved {
            return false;
        }
        assert_eq!(held(&taken(here)), held(&taken(there)));
        let mut wrong = now;
        wrong.revision += 1;
        // SAFETY: Both revisions are readable.
        unsafe {
            assert!(!done(eoc_worker_mark_saved(desk, document, &wrong)));
            must(eoc_worker_mark_saved(desk, document, &now));
        }
        assert_eq!(self.desk.info(document).modified, 0);
        true
    }
}

#[test]
fn a_document_of_a_worker_answers_every_call_as_one_of_this_process() {
    use eoc::{Conformance::Transitional, OdfVersion::V1_4};
    let host = Host::new();
    let folder = scratch("worker-twins");
    let reached = [const { Cell::new(0) }; 5];
    let (mut found, mut drawn) = (0, 0);
    for (app, number) in [
        (DocumentApp::Doc, EOC_APP_DOC),
        (DocumentApp::Table, EOC_APP_TABLE),
        (DocumentApp::Show, EOC_APP_SHOW),
    ] {
        let desk = Desk::new(&host, &folder.join(format!("kept-{number}")), number);
        for seed in 0..seeds() / 5 {
            eprintln!("twins {app:?} seed {seed}");
            let mut rng = Rng::new(rng::mix(seed, &format!("twins {number}")));
            let format = if rng.one_in(2) {
                app.odf(V1_4)
            } else {
                app.ooxml(Transitional)
            };
            let mut bytes = empty(format);
            let damaged = rng.one_in(4);
            if damaged {
                damage(&mut rng, &mut bytes);
            }
            let Some(twins) = Twins::open(&host, &desk, &reached, &bytes) else {
                continue;
            };
            found += 1;
            if app != DocumentApp::Show {
                twins.fill(app);
                if !damaged {
                    twins.plain(&mut rng);
                }
            }
            for _ in 0..8 {
                match rng.below(11) {
                    0..3 => twins.edit(&mut rng),
                    3 | 4 => twins.write(&mut rng),
                    5 | 6 => twins.input(&mut rng, None),
                    7 | 8 => twins.find(&mut rng, None),
                    9 if desk.info(twins.document).can_undo == 1 => {
                        twins.paper.undo();
                        desk.run(twins.document, EOC_WORKER_UNDO, "");
                        twins.same();
                    }
                    _ => twins.calculate(&mut rng),
                }
            }
            twins.resources(&mut rng);
            drawn += u32::from(twins.draw(&mut rng));
            let saved = twins.store();
            twins.clips(&mut rng, saved);
            must(eoc_worker_view_release(
                desk.0,
                twins.document,
                twins.window,
            ));
            must(eoc_worker_discard_document(desk.0, twins.document));
        }
    }
    assert!(found > 0 && drawn > 0);
    eprintln!("reached {reached:?}");
    assert!(reached.iter().all(|times| times.get() > 0), "{reached:?}");
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn quotas_are_taken_whole_or_not_at_all() {
    let host = Host::new();
    let read = || {
        let mut quotas: eoc_quotas = sized();
        // SAFETY: The structure is writable.
        must(unsafe { eoc_engine_quotas_get(host.0, &mut quotas) });
        [
            quotas.memory,
            quotas.document_memory,
            quotas.task_memory,
            quotas.temporary_disk,
            quotas.high,
            quotas.low,
            quotas.reserved_memory,
            quotas.retained_scratch,
            quotas.reclaim_ms.into(),
            quotas.recovery_ms.into(),
        ]
    };
    let (mut taken, mut refused) = (0, 0);
    for seed in 0..seeds() {
        let mut rng = Rng::new(rng::mix(seed, "quotas"));
        let mut number = || match rng.below(4) {
            0 => 0,
            1 => rng.below(9) as u64,
            2 => rng.next(),
            _ => u64::MAX,
        };
        let mut quotas: eoc_quotas = sized();
        (quotas.memory, quotas.reserved_memory) = (number(), number());
        (quotas.high, quotas.low) = (number(), number());
        (quotas.document_memory, quotas.task_memory) = (number(), number());
        (quotas.temporary_disk, quotas.retained_scratch) = (number(), number());
        (quotas.reclaim_ms, quotas.recovery_ms) = (number() as u32, number() as u32);
        if rng.one_in(9) {
            quotas.version = 2;
        }
        let before = read();
        // SAFETY: The structure is readable.
        let set = done(unsafe { eoc_engine_quotas_set(host.0, &quotas) });
        let after = read();
        let limit = |bytes| if bytes == 0 { u64::MAX } else { bytes };
        let shown = |bytes| if bytes == u64::MAX { 0 } else { bytes };
        let ordinary = limit(quotas.memory).saturating_sub(quotas.reserved_memory);
        assert_eq!(set, quotas.version == 1 && ordinary > 0, "{}", message());
        if !set {
            refused += 1;
            assert_eq!(after, before);
            continue;
        }
        taken += 1;
        let high = limit(quotas.high).min(ordinary);
        let expected = [
            shown(quotas.memory),
            shown(quotas.document_memory),
            shown(quotas.task_memory),
            shown(quotas.temporary_disk),
            shown(high),
            shown(limit(quotas.low).min(high)),
            quotas.reserved_memory,
            quotas.retained_scratch,
            quotas.reclaim_ms.into(),
            quotas.recovery_ms.into(),
        ];
        assert_eq!(after, expected);
    }
    assert!(taken > 0 && refused > 0);
}
