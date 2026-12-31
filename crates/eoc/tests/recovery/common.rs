use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eoc::model::{
    CellAddress, CellValue, DocumentId, Drawing, EditTarget, Object, Shape, Snapshot,
};
use eoc::recovery::{
    BranchId, Capture, Error, Evidence, Finding, Hooks, Limits, Recovery, RecoveryLog, Schedule,
    Store, Written,
};
use eoc::storage::{OperationId, Resolution};
use eoc::table::edit::set_value;
use eoc::{DocumentApp, FileFormat, Fingerprint, Session};

pub type Result<T = ()> = std::result::Result<T, Error>;

pub static NEVER: AtomicBool = AtomicBool::new(false);
pub const DUE: Schedule = Schedule {
    first_edit_ms: 1_000,
    due_ms: 11_000,
    queued_ms: 11_020,
};

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "eoc-recovery-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn store(&self) -> Store {
        Store::open(&self.0.join("points")).unwrap()
    }

    pub fn branch(&self, id: BranchId) -> PathBuf {
        self.0.join("points").join(id.to_string())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("{}: {error}", self.0.display());
        }
    }
}

pub fn files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// Files of one kind in a branch, oldest first.
pub fn parts(branch: &Path, kind: &str) -> Vec<PathBuf> {
    files(branch)
        .into_iter()
        .filter(|path| path.extension().is_some_and(|e| e == kind))
        .collect()
}

pub fn flip(path: &Path, from_end: usize) {
    let mut bytes = fs::read(path).unwrap();
    let at = bytes.len() - from_end;
    bytes[at] ^= 0x40;
    fs::write(path, bytes).unwrap();
}

pub fn truncate(path: &Path) {
    let bytes = fs::read(path).unwrap();
    fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
}

pub fn drawing(text: &str) -> Object {
    Object::Drawing(Drawing {
        left_emu: 360_000,
        top_emu: 720_000,
        width_emu: 3_600_000,
        height_emu: 1_440_000,
        shape: Shape::TextBox(text.into()),
    })
}

/// Set the only text of a small document made with `Session::create`.
pub fn set_text(session: &Session<'_>, id: DocumentId, text: &str) -> Result<Snapshot> {
    let app = session.input(id)?.app();
    let document = session.document(id)?;
    let base = document.snapshot()?;
    let first = base.model().order().first().copied();
    Ok(document.edit(base.version(), |tx| match (app, first) {
        (DocumentApp::Doc, Some(id)) => tx.replace(id, Object::Paragraph(text.into())),
        (DocumentApp::Table, Some(table)) => set_value(
            tx,
            CellAddress {
                table,
                row: 0,
                column: 0,
            },
            CellValue::Text(text.into()),
        ),
        (DocumentApp::Show, Some(id)) => tx.replace(id, drawing(text)),
        (_, None) => tx.insert(drawing(text)).map(drop),
    })?)
}

pub fn text(session: &Session<'_>, id: DocumentId) -> Result<String> {
    let snapshot = session.document(id)?.snapshot()?;
    let first = snapshot.model().order()[0];
    let target = match snapshot.model().object(first)? {
        Object::Table(_) => EditTarget::Cell(CellAddress {
            table: first,
            row: 0,
            column: 0,
        }),
        _ => EditTarget::Object(first),
    };
    Ok(target.text(snapshot.model())?.to_owned())
}

pub fn write_at(log: &RecoveryLog, capture: &Capture, wall_ms: u64) -> Result<Written> {
    let now = Cell::new(DUE.queued_ms);
    let tick = || {
        now.set(now.get() + 5);
        now.get()
    };
    let hooks = Hooks {
        progress: &|_| {},
        monotonic_ms: &tick,
        wall_ms: &|| wall_ms,
    };
    log.write(capture, DUE, hooks, &NEVER)
}

pub fn point(session: &Session<'_>, log: &RecoveryLog) -> Result<Written> {
    let snapshot = session.document(log.document())?.snapshot()?;
    let capture = session.capture_recovery(log, &snapshot, None)?.unwrap();
    write_at(log, &capture, 1_800_000_000_000)
}

pub fn start(session: &Session<'_>, id: DocumentId, store: &Store) -> Result<RecoveryLog> {
    session.start_recovery(id, store, None, None, Limits::default())
}

pub fn no_record(_: OperationId) -> Option<Resolution> {
    None
}

pub const AFTER_HOST_LOSS: Evidence<'static> = Evidence {
    last_revision: None,
    outcome: &no_record,
    observe: &Fingerprint::at,
    branches: &[],
};

pub fn inspect(store: &Store, id: BranchId) -> Result<Recovery> {
    store.inspect(id, &AFTER_HOST_LOSS)
}

pub fn finding(store: &Store, id: BranchId) -> Result<Finding> {
    Ok(inspect(store, id)?.finding().clone())
}

/// Rebuild the chosen point in a session that has never seen the document.
pub fn rebuilt(store: &Store, id: BranchId) -> Result<String> {
    let mut session = Session::default();
    let restored = inspect(store, id)?.restore(&mut session, None)?;
    text(&session, restored.document)
}

pub fn formats() -> [FileFormat; 7] {
    use eoc::Conformance::{Strict, Transitional};
    use eoc::OdfVersion::V1_4;
    [
        FileFormat::Docx(Transitional),
        FileFormat::Docx(Strict),
        FileFormat::Xlsx(Transitional),
        FileFormat::Pptx(Transitional),
        FileFormat::Odt(V1_4),
        FileFormat::Ods(V1_4),
        FileFormat::Odp(V1_4),
    ]
}
