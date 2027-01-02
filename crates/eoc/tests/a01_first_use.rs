//! Acceptance flow A01: create, open, edit, print, save and reopen one file of each format.

#[path = "../../eoc-export/tests/support/plain.rs"]
mod plain;
use std::fs::{self, File};
use std::sync::atomic::AtomicBool;

use eoc::doc::PrintOptions;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::export::show::{Options, Output};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{
    CellAddress, CellValue, Drawing, EditTarget, Model, Object, Shape, SlideSize, Snapshot,
    Transaction,
};
use eoc::storage::{Storage, Target, Write};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::text::{Fonts, TextStyle};
use eoc::{
    Conformance::{Strict, Transitional},
    DocumentApp,
    FileFormat::{self, Docx, Odp, Ods, Odt, Pptx, Xlsx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session, Source,
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn fail(error: impl std::fmt::Debug) -> Box<dyn std::error::Error> {
    format!("{error:?}").into()
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    fonts
}

fn style() -> TextStyle {
    TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    }
}

/// Writes one text into the first paragraph, cell or text box.
fn write(tx: &mut Transaction<'_>, text: &str) -> std::result::Result<(), eoc::model::ModelError> {
    if let Some(&page) = tx.model().slides().first() {
        let boxes = tx.model().page_objects()?.remove(&page).unwrap_or_default();
        if let Some(&id) = boxes.first() {
            let Object::Drawing(mut drawing) = tx.model().object(id)?.clone() else {
                unreachable!()
            };
            drawing.shape = Shape::TextBox(text.into());
            return tx.replace(id, Object::Drawing(drawing));
        }
        tx.set_slide_size(SlideSize {
            width_emu: 9_144_000,
            height_emu: 6_858_000,
        })?;
        let drawing = Drawing {
            left_emu: 360_000,
            top_emu: 360_000,
            width_emu: 7_200_000,
            height_emu: 1_440_000,
            shape: Shape::TextBox(text.into()),
        };
        return tx.insert_on_slide(page, drawing).map(drop);
    }
    let first = tx.model().order()[0];
    match tx.model().object(first)? {
        Object::Table(_) => eoc::table::edit::set_value(
            tx,
            CellAddress {
                table: first,
                row: 0,
                column: 0,
            },
            CellValue::Text(text.into()),
        ),
        _ => tx.replace(first, Object::Paragraph(text.into())),
    }
}

fn read(model: &Model) -> Result<String> {
    if let Some(page) = model.slides().first() {
        let id = model.page_objects().map_err(fail)?[page][0];
        return Ok(EditTarget::Object(id).text(model).map_err(fail)?.to_owned());
    }
    let first = model.order()[0];
    Ok(match model.object(first).map_err(fail)? {
        Object::Table(table) => match table.value(0, 0) {
            CellValue::Text(text) => text,
            other => return Err(fail(other)),
        },
        _ => EditTarget::Object(first)
            .text(model)
            .map_err(fail)?
            .to_owned(),
    })
}

/// The number of pages that the file prints, read back from the PDF.
fn print(snapshot: &Snapshot, app: DocumentApp) -> Result<usize> {
    let mut faces = fonts();
    let never = &mut || false;
    let bytes = match app {
        DocumentApp::Doc => {
            let options = PrintOptions {
                default_style: style(),
                ..PrintOptions::default()
            };
            let output = DocumentOutput::new(snapshot, &mut faces, &options).map_err(fail)?;
            let job = output.select(&PageSelection::default()).map_err(fail)?;
            job.pdf(never).map_err(fail)?
        }
        DocumentApp::Table => {
            let context = Context {
                now: 46_022.5,
                seed: 1,
                cell_limit: 4096,
            };
            let sheet = snapshot.model().order()[0];
            let output = SheetOutput::new(snapshot, sheet, Locale::EnUs, &context, 16, never)
                .map_err(fail)?;
            let options = SheetOptions {
                screen: 96,
                style: style(),
                allow_omissions: false,
                values: Default::default(),
            };
            SheetPages::new(
                &[output],
                &mut faces,
                &options,
                &PageSelection::default(),
                never,
            )
            .map_err(fail)?
            .pdf(never)
            .map_err(fail)?
        }
        DocumentApp::Show => {
            faces.alias("Arial", "EOC-Latn").map_err(fail)?;
            let slides = snapshot.model().slides().to_vec();
            Output::new(snapshot, &slides, &mut faces, &Options::default())
                .map_err(fail)?
                .pdf(never)
                .map_err(fail)?
        }
    };
    assert!(bytes.starts_with(b"%PDF-1.7"));
    Ok(String::from_utf8_lossy(&plain::plain(&bytes))
        .matches("/Type /Page ")
        .count())
}

#[test]
fn a01_every_format_is_created_edited_printed_saved_and_reopened() -> Result {
    let folder = std::env::temp_dir().join(format!("eoc-a01-{}", std::process::id()));
    fs::create_dir_all(&folder)?;
    let storage = Storage::open(&folder.join("records"))?;
    let formats: [(DocumentApp, &[FileFormat]); 3] = [
        (
            DocumentApp::Doc,
            &[
                Docx(Strict),
                Docx(Transitional),
                Odt(V1_2),
                Odt(V1_3),
                Odt(V1_4),
                Odt(V1_4Extended),
            ],
        ),
        (
            DocumentApp::Table,
            &[
                Xlsx(Strict),
                Xlsx(Transitional),
                Ods(V1_2),
                Ods(V1_3),
                Ods(V1_4),
                Ods(V1_4Extended),
            ],
        ),
        (
            DocumentApp::Show,
            &[
                Pptx(Strict),
                Pptx(Transitional),
                Odp(V1_2),
                Odp(V1_3),
                Odp(V1_4),
                Odp(V1_4Extended),
            ],
        ),
    ];
    for (app, formats) in formats {
        for (number, &format) in formats.iter().enumerate() {
            let what = format!("{format:?}");
            let path = folder.join(format!("{app:?}-{number}"));
            let mut session = Session::default();
            let id = session.create(format).map_err(fail)?;
            let doc = session.document(id).map_err(fail)?;
            let blank = doc.snapshot().map_err(fail)?;
            let first = doc
                .edit(blank.version(), |tx| write(tx, "R-17"))
                .map_err(fail)?;
            assert_eq!(print(&first, app)?, 1, "{what}");
            let bytes = session.encode(&first, SaveTarget::NewFile).map_err(fail)?;
            let target = Target::new_file(&path).map_err(fail)?;
            let write_job = Write::copy(&first, bytes, target).map_err(fail)?;
            storage
                .commit(write_job, &AtomicBool::new(false))
                .map_err(fail)?;

            // Open the file, change it, print it and check both the old and the new state.
            let file = File::open(&path)?;
            let mut session = Session::default();
            let id = session
                .open(Source {
                    file: &file,
                    credential: None,
                })
                .map_err(fail)?;
            let doc = session.document(id).map_err(fail)?;
            let opened = doc.snapshot().map_err(fail)?;
            assert_eq!(read(opened.model())?, "R-17", "{what}");
            let second = doc
                .edit(opened.version(), |tx| write(tx, "R-18"))
                .map_err(fail)?;
            assert_eq!(print(&second, app)?, 1, "{what}");
            let bytes = session.encode(&second, SaveTarget::NewFile).map_err(fail)?;
            let mut last = Session::default();
            let id = last.open_bytes(&bytes).map_err(fail)?;
            let saved = last.document(id).map_err(fail)?.snapshot().map_err(fail)?;
            assert_eq!(read(saved.model())?, "R-18", "{what}");
            assert_eq!(last.input(id).map_err(fail)?, eoc::Input::Document(format));
        }
    }
    fs::remove_dir_all(&folder)?;
    Ok(())
}
