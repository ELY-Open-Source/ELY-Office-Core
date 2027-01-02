//! Acceptance flow A16: a macro-free copy with nested documents, then an export of a selected part.

use eoc::doc::PrintOptions;
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{CellAddress, CellRange, CellValue, ParagraphFlow, ParagraphProperties};
use eoc::table::edit::set_value;
use eoc::text::Fonts;

use super::clean::{BOOK, DOCM, PPTM, XLSM, embed, project};
use super::*;

#[path = "../range_support/scan.rs"]
mod scan;

const LETTER: &str = "application/vnd.ms-word.document.macroEnabled.12";
const OUTSIDE: &str = "746187001";
const NESTED: &str = "746187002";
const INNER: &str = "746187003";
const MACROS: [&str; 3] = ["vbaProject", "macroEnabled", "project.bin"];

/// A macro file that holds a macro workbook, which holds a macro letter.
fn source(app: DocumentApp, mime: &str) -> Result<Vec<u8>> {
    let letter = openxml(Doc, Transitional, DOCM)?;
    let page = part(&letter, "entry/body.xml")?.replace(ORIGINAL, INNER);
    let letter = project(&with_parts(
        &letter,
        &[("entry/body.xml", page.as_bytes())],
    )?)?;
    let book = openxml(Table, Transitional, XLSM)?;
    let texts = part(&book, "grid/s.xml")?.replace(ORIGINAL, NESTED);
    let book = project(&with_parts(&book, &[("grid/s.xml", texts.as_bytes())])?)?;
    let book = embed(&book, "deep.docm", LETTER, &letter)?;
    let outer = project(&openxml(app, Transitional, mime)?)?;
    embed(&outer, "nested.xlsm", BOOK, &book)
}

/// Adds a page, sheet or slide that is not part of the later selection.
fn extend(session: &Session<'_>, start: &Snapshot, app: DocumentApp) -> Result<Snapshot> {
    let doc = session.document(start.version().document)?;
    Ok(doc.edit(start.version(), |tx| {
        match app {
            Doc => {
                let id = tx.insert(Object::Paragraph(OUTSIDE.into()))?;
                tx.set_paragraph_properties(
                    id,
                    ParagraphProperties {
                        flow: ParagraphFlow {
                            page_break_before: Some(true),
                            ..ParagraphFlow::default()
                        },
                        ..ParagraphProperties::default()
                    },
                )?;
            }
            Table => {
                let tables = tx.model().order().to_vec();
                for (table, row, column) in [(tables[0], 9, 1), (tables[1], 0, 0)] {
                    let cell = CellAddress { table, row, column };
                    set_value(tx, cell, CellValue::Text(OUTSIDE.into()))?;
                }
            }
            Show => {
                let page = tx.insert_slide(1)?;
                tx.insert_on_slide(
                    page,
                    Drawing {
                        left_emu: 360_000,
                        top_emu: 360_000,
                        width_emu: 3_600_000,
                        height_emu: 720_000,
                        shape: Shape::TextBox(OUTSIDE.into()),
                    },
                )?;
            }
        }
        Ok(())
    })?)
}

fn select(session: &Session<'_>, snapshot: &Snapshot, app: DocumentApp) -> Result<Vec<u8>> {
    let target = app.default_format();
    match app {
        Doc => {
            let mut fonts = Fonts::default();
            let face = include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf");
            fonts.add_embedded(face.as_slice().into()).unwrap();
            let output =
                DocumentOutput::new(snapshot, &mut fonts, &PrintOptions::default()).unwrap();
            let pages = PageSelection {
                ranges: std::iter::once(1..=1).collect(),
                ..PageSelection::default()
            };
            let pages = output.range(&pages).unwrap();
            session
                .plan_document_range(snapshot, pages, target, Default::default())?
                .encode()
        }
        Table => {
            let area = CellRange {
                table: snapshot.model().order()[0],
                first_row: 0,
                first_column: 0,
                row_count: 4,
                column_count: 3,
            };
            session
                .plan_sheet_range(snapshot, &[area], target, Default::default())?
                .encode()
        }
        Show => {
            let first = snapshot.model().slides()[0];
            session
                .plan_slide_range(snapshot, &[first], target, Default::default())?
                .encode()
        }
    }
}

#[test]
fn a16_a_clean_copy_and_its_selected_part_hold_no_macro_and_nothing_unselected() -> Result<()> {
    for (app, mime) in [(Doc, DOCM), (Table, XLSM), (Show, PPTM)] {
        let bytes = source(app, mime)?;
        assert!(scan::find(&bytes, INNER).is_some() && scan::find(&bytes, "vbaProject").is_some());
        // `with_file` also checks that the source file still has the same bytes at the end.
        let clean = with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let start = session.document(id)?.snapshot()?;
            let clean = session.plan_macro_free_copy(&start)?.encode(true)?;
            session.check_source(id, file)?;
            Ok(clean)
        })?;
        for word in MACROS {
            assert_eq!(scan::find(&clean, word), None, "{app:?} {word}");
        }
        // The nested documents stay, two levels deep.
        for word in [ORIGINAL, NESTED, INNER] {
            assert!(scan::find(&clean, word).is_some(), "{app:?} {word}");
        }

        with_file(&clean, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            assert!(!doc.is_read_only());
            let whole = extend(&session, &doc.snapshot()?, app)?;
            let all = session.encode(&whole, SaveTarget::NewFile)?;
            for word in [OUTSIDE, NESTED, INNER] {
                assert!(scan::find(&all, word).is_some(), "{app:?} {word}");
            }
            let part = select(&session, &whole, app)?;
            scan::absent(&part, &[OUTSIDE, NESTED, INNER]);
            scan::absent(&part, &MACROS);
            scan::own_numbers(&part);
            assert!(scan::find(&part, ORIGINAL).is_some(), "{app:?}");
            assert!(!Package::open(&part)?.1.is_read_only());
            assert_eq!(doc.snapshot()?.version(), whole.version());
            session.check_source(id, file)
        })?;
    }
    Ok(())
}
