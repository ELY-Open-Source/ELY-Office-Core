//! Generated and damaged calls through the C interface, compared with the same calls in Rust.
mod common;
#[allow(dead_code)]
#[path = "../../eoc/tests/robust/rng.rs"]
mod rng;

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
struct Desk(eoc_worker);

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
    Some(Desk(worker))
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

    fn open(&self, options: &eoc_worker_file_options) -> Option<u64> {
        let mut document = 0;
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
        let (revision, mut state) = (self.info(document).revision, sized());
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
                let written = done(unsafe {
                    let text = text.as_ptr().cast();
                    eoc_worker_save_as(desk.0, document, text, length, replace, &mut info)
                });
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
                assert_eq!(now.revision, state.revision);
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
    fs::write(&path, sealed).unwrap();
    let path = path.to_str().unwrap();
    let kept = folder.join("kept");

    let desk = Desk::new(&host, &kept, EOC_APP_DOC);
    for wrong in [&b""[..], b"test-onlY", b"test-only\0", b"\xff"] {
        assert_eq!(desk.open(&file(path, wrong)), None);
    }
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
