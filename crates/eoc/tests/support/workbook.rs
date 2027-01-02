#![allow(dead_code)]
//! Opening, editing and saving whole workbooks.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use eoc::model::{Model, ModelError, ObjectId, Snapshot, Transaction};
use eoc::{SaveTarget, Session};
use zip::ZipArchive;

pub type Files = BTreeMap<String, Vec<u8>>;

pub fn parts(package: &[u8]) -> Files {
    let mut zip = ZipArchive::new(Cursor::new(package)).unwrap();
    (0..zip.len())
        .map(|index| {
            let mut file = zip.by_index(index).unwrap();
            let name = String::from_utf8(file.name_raw().to_vec()).unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}

/// Opens the file, edits it in one step and returns what is saved.
pub fn save(
    source: &[u8],
    edit: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
) -> (Snapshot, Vec<u8>) {
    let mut session = Session::default();
    let id = session.open_bytes(source).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let after = doc.edit(base.version(), edit).unwrap();
    let bytes = session.encode(&after, SaveTarget::NewFile).unwrap();
    keep(&bytes);
    (after, bytes)
}

/// EOC_OFFICE_FILES names a folder for the saved workbooks, which bench/office/excel_files.py can open.
fn keep(bytes: &[u8]) {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    if let Some(folder) = std::env::var_os("EOC_OFFICE_FILES") {
        let test = std::thread::current().name().unwrap().replace("::", "-");
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(folder).join(format!("{test}-{count:03}.xlsx"));
        std::fs::write(path, bytes).unwrap();
    }
}

pub fn open(source: &[u8]) -> Snapshot {
    let mut session = Session::default();
    let id = session.open_bytes(source).unwrap();
    session.document(id).unwrap().snapshot().unwrap()
}

pub fn sheet(model: &Model, name: &str) -> ObjectId {
    model.sheet_by_name(name).unwrap()
}

pub fn text<'a>(files: &'a Files, path: &str) -> &'a str {
    std::str::from_utf8(&files[path]).unwrap()
}
