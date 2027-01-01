//! Compiles the C examples against both libraries and runs them on the shared sample files.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Language, Link, builds, compile, output, run, scratch};
use eoc::model::{CellValue, Object};
use eoc::{FindScope, Search, SearchOptions, Session};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn sample(name: &str) -> PathBuf {
    Path::new(CRATE)
        .join("../../tests/fixtures/entries")
        .join(name)
}

fn program(folder: &Path, name: &str, link: Link) -> PathBuf {
    let source = Path::new(CRATE)
        .join("examples/c")
        .join(name)
        .with_extension("c");
    compile(folder, &source, "include", Language::C, link)
}

/// How often the texts occur in the file a client saved.
fn counts<const N: usize>(path: &Path, texts: [&str; N]) -> [usize; N] {
    let mut session = Session::default();
    let id = session.open_bytes(&fs::read(path).unwrap()).unwrap();
    let version = session.document(id).unwrap().snapshot().unwrap().version();
    texts.map(|text| {
        let search = Search::new(text, SearchOptions::default()).unwrap();
        let hits = session.find_text(version, &search, FindScope::Document, || false);
        hits.unwrap().len()
    })
}

fn check(name: &str, body: impl Fn(&Path, &Path)) {
    for link in [Link::Static, Link::Dynamic] {
        let folder = scratch(&format!("example-{name}-{link:?}"));
        let program = program(&folder, name, link);
        body(&folder, &program);
        assert!(!run(&program, &[]).status.success());
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn the_document_example_edits_and_saves() {
    check("document", |folder, program| {
        let (input, saved) = (sample("order.docx"), folder.join("saved.docx"));
        assert_eq!(output(program, &[&input, &saved]), "changed 1\n");
        assert_eq!(counts(&saved, ["R-18", "R-17", "typed"]), [1, 0, 0]);
        assert!(!run(program, &[&input, &saved]).status.success());
    });
}

#[test]
fn the_workbook_example_edits_calculates_and_saves() {
    check("workbook", |folder, program| {
        let saved = folder.join("saved.xlsx");
        assert_eq!(
            output(program, &[&sample("region.xlsx"), &saved]),
            "C2 =A2*B2 50\n"
        );
        let mut session = Session::default();
        let id = session.open_bytes(&fs::read(saved).unwrap()).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        let table = snapshot.model().sheet_by_name("Data").unwrap();
        let Object::Table(sheet) = snapshot.model().object(table).unwrap() else {
            panic!("Data")
        };
        assert_eq!(sheet.value(1, 1), CellValue::Number(25.));
        assert_eq!(sheet.value(1, 2), CellValue::Formula("=A2*B2".into()));
    });
}

#[test]
fn the_presentation_example_edits_draws_and_saves() {
    let font = Path::new(CRATE).join("../../tests/fixtures/fonts/Latn/font.ttf");
    check("presentation", |folder, program| {
        let (saved, picture) = (folder.join("saved.pptx"), folder.join("slide.pam"));
        let printed = output(program, &[&sample("order.pptx"), &saved, &picture, &font]);
        assert_eq!(printed, "shapes 2 hit 1\n");
        assert_eq!(counts(&saved, ["R-18", "R-17"]), [1, 0]);
        let bytes = fs::read(&picture).unwrap();
        let end = bytes
            .windows(7)
            .position(|part| part == b"ENDHDR\n")
            .unwrap()
            + 7;
        let pixels = &bytes[end..];
        assert_eq!(pixels.len(), 960 * 720 * 4);
        let inked = pixels.chunks(4).filter(|pixel| pixel[3] > 0).count();
        assert!((500..960 * 720 / 4).contains(&inked), "{inked}");
    });
}

#[test]
fn the_worker_example_uses_the_worker_of_this_build() {
    check("worker", |folder, program| {
        let printed = output(program, &[&builds().worker, &folder.join("kept")]);
        assert_eq!(printed, "revision 1 objects 2\n");
    });
}
