//! Runs the developer examples on the shared sample files and reopens what they saved.
#[path = "../examples/document.rs"]
#[allow(dead_code)]
mod document;
#[path = "../examples/presentation.rs"]
#[allow(dead_code)]
mod presentation;
#[path = "../examples/workbook.rs"]
#[allow(dead_code)]
mod workbook;

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use eoc::model::{CellValue, Object, Snapshot};
use eoc::{FindScope, Search, SearchOptions, Session};

type Example = fn(&Path, &Path, Option<&Path>) -> Result<String, Box<dyn Error>>;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

/// Run one example twice. The second run must refuse the folder and leave the first result alone.
fn check(
    example: Example,
    name: &str,
    printed: &str,
    files: &[&str],
) -> (Session<'static>, Snapshot) {
    let input = fixtures().join("entries").join(name);
    let before = fs::read(&input).unwrap();
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("example-{}-{name}", std::process::id()));
    let fonts = fixtures().join("fonts");
    assert_eq!(example(&input, &folder, Some(&fonts)).unwrap(), printed);
    assert!(example(&input, &folder, Some(&fonts)).is_err());
    let mut found: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    found.sort();
    assert_eq!(found, files);
    for file in files {
        let bytes = fs::read(folder.join(file)).unwrap();
        let start: &[u8] = match file.rsplit('.').next().unwrap() {
            "png" => b"\x89PNG\r\n\x1a\n",
            "pdf" => b"%PDF-",
            _ => b"PK\x03\x04",
        };
        assert!(bytes.starts_with(start) && bytes.len() > 500, "{file}");
    }
    assert_eq!(fs::read(&input).unwrap(), before);
    let name = files.iter().find(|name| name.starts_with("saved")).unwrap();
    let saved = fs::read(folder.join(name)).unwrap();
    fs::remove_dir_all(folder).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&saved).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn count(session: &Session<'_>, snapshot: &Snapshot, text: &str) -> usize {
    let search = Search::new(text, SearchOptions::default()).unwrap();
    session
        .find_text(snapshot.version(), &search, FindScope::Document, || false)
        .unwrap()
        .len()
}

#[test]
fn the_document_example_edits_lays_out_draws_and_saves() {
    let files = ["page-1.png", "pages.pdf", "saved.docx"];
    let (session, saved) = check(document::run, "order.docx", "replaced 1 pages 1", &files);
    assert_eq!(
        (
            count(&session, &saved, "R-18"),
            count(&session, &saved, "R-17")
        ),
        (1, 0)
    );
}

#[test]
fn the_workbook_example_edits_calculates_draws_and_saves() {
    let files = ["page-1.png", "saved.xlsx"];
    let (_, saved) = check(workbook::run, "region.xlsx", "C2 50", &files);
    let table = saved.model().sheet_by_name("Data").unwrap();
    let Object::Table(sheet) = saved.model().object(table).unwrap() else {
        panic!("Data")
    };
    assert_eq!(sheet.value(1, 1), CellValue::Number(25.));
}

#[test]
fn the_presentation_example_edits_plays_draws_and_saves() {
    let files = ["saved.pptx", "slide-1.png"];
    let (session, saved) = check(
        presentation::run,
        "order.pptx",
        "replaced 1 shown 1",
        &files,
    );
    assert_eq!(
        (
            count(&session, &saved, "R-18"),
            count(&session, &saved, "R-17")
        ),
        (1, 0)
    );
}
