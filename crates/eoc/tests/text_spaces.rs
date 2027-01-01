//! Spaces, tabs and line breaks in texts that EOC writes. Office and ODF drop some of them unless the file marks them,
//! and EOC's own reader does not, so the files themselves are checked. EOC_OFFICE_FILES names a folder for the results.
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use eoc::model::{
    Banner, BannerItem, BannerRun, BannerStyle, CalculatedValue, CellAddress, CellRange, CellValue,
    Comment, CommentTarget, DefinedName, Drawing, EditTarget, FilterColumn, FilterCondition,
    HeaderFooter, HeaderRun, Object, ObjectId, PageBanners, Section, Shape, SheetBanners,
    SheetPrintSettings, SlideSize, Snapshot, Transaction,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::{organize, print, workbook};
use eoc::{
    Conformance::{self, Strict, Transitional},
    DocumentApp, FileFormat, OdfVersion, SaveTarget, Session,
};
use roxmltree::{Document, Node};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const TEXTS: [&str; 16] = [
    " before",
    "after ",
    "  both  ",
    "two  inside",
    " ",
    "   ",
    "\ttab before",
    "tab\tinside",
    "tab after\t",
    "\nline before",
    "line\ninside",
    "line after\n",
    "line \n and spaces",
    "两 端 ",
    "\u{3000}wide\u{3000}",
    "plain",
];
const CONTEXT: Context = Context {
    now: 46_387.75,
    seed: 57,
    cell_limit: 65_536,
};

fn parts(package: &[u8]) -> Vec<(String, String)> {
    let mut zip = ZipArchive::new(Cursor::new(package)).unwrap();
    let mut found = Vec::new();
    for index in 0..zip.len() {
        let mut file = zip.by_index(index).unwrap();
        let name = String::from_utf8(file.name_raw().to_vec()).unwrap();
        let mut text = String::new();
        if file.read_to_string(&mut text).is_ok() && text.starts_with('<') {
            found.push((name, text));
        }
    }
    found
}

/// Whether one of the characters that XML files lose stands at an end.
fn open_ended(text: &str) -> bool {
    text.trim_matches([' ', '\t', '\n', '\r']) != text
}

fn keeps_space(node: Node<'_, '_>) -> bool {
    let set = node.ancestors().find_map(|n| n.attribute((XML, "space")));
    set == Some("preserve")
}

/// Texts of the file that another program would read with fewer spaces.
fn fragile(package: &[u8]) -> Vec<String> {
    let mut found = Vec::new();
    for (name, text) in parts(package) {
        let doc = Document::parse(&text).unwrap();
        for node in doc.descendants().filter(|n| n.is_text()) {
            let (Some(parent), Some(text)) = (node.parent_element(), node.text()) else {
                continue;
            };
            let space = parent.tag_name().namespace().unwrap_or_default();
            let tag = parent.tag_name().name();
            let paragraph = parent.ancestors().any(|n| {
                n.tag_name().namespace() == Some("urn:oasis:names:tc:opendocument:xmlns:text:1.0")
                    && matches!(n.tag_name().name(), "p" | "h")
            });
            let lost = if paragraph {
                text.contains(['\t', '\n', '\r']) || text.contains("  ") || open_ended(text)
            } else if space.contains("spreadsheetml") || space.contains("wordprocessingml") {
                let written = matches!(
                    tag,
                    "t" | "v"
                        | "f"
                        | "delText"
                        | "instrText"
                        | "definedName"
                        | "formula1"
                        | "formula2"
                        | "formula"
                        | "calculatedColumnFormula"
                        | "oddHeader"
                        | "oddFooter"
                        | "evenHeader"
                        | "evenFooter"
                        | "firstHeader"
                        | "firstFooter"
                );
                // Word has elements of their own for these two.
                let control = space.contains("wordprocessingml") && text.contains(['\t', '\n']);
                written && (control || open_ended(text) && !keeps_space(parent))
            } else {
                false
            };
            if lost {
                found.push(format!("{name} {tag} {text:?}"));
            }
        }
    }
    found
}

fn keep(name: &str, format: FileFormat, bytes: &[u8]) {
    if let Some(folder) = std::env::var_os("EOC_OFFICE_FILES") {
        let label: String = format!("{format:?}")
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        let end = match format.app() {
            _ if label.starts_with("Od") => &label[..3],
            DocumentApp::Doc => "docx",
            DocumentApp::Table => "xlsx",
            DocumentApp::Show => "pptx",
        };
        let path = PathBuf::from(folder).join(format!("{name}-{label}.{}", end.to_lowercase()));
        std::fs::write(path, bytes).unwrap();
    }
}

/// Saves the edit and checks the file. Gives the bytes and what EOC reads from them.
fn save(
    name: &str,
    source: &[u8],
    edit: impl FnOnce(&mut Transaction<'_>) -> Result<(), eoc::model::ModelError>,
) -> (Vec<u8>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(source).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let after = doc.edit(base.version(), edit).unwrap();
    let bytes = session.encode(&after, SaveTarget::NewFile).unwrap();
    checked(name, bytes)
}

fn checked(name: &str, bytes: Vec<u8>) -> (Vec<u8>, Snapshot) {
    assert_eq!(fragile(&bytes), Vec::<String>::new(), "{name}");
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let eoc::Input::Document(format) = session.input(id).unwrap() else {
        panic!("{name}")
    };
    keep(name, format, &bytes);
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (bytes, snapshot)
}

fn blank(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    session.encode(&snapshot, SaveTarget::NewFile).unwrap()
}

fn formats(app: DocumentApp) -> Vec<FileFormat> {
    let classes = [Transitional, Strict].map(|class: Conformance| app.ooxml(class));
    let versions = [OdfVersion::V1_2, OdfVersion::V1_4].map(|version| app.odf(version));
    classes.into_iter().chain(versions).collect()
}

fn is_xlsx(format: FileFormat) -> bool {
    matches!(format, FileFormat::Xlsx(_))
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn column(state: &Snapshot, column: u32) -> Vec<String> {
    let table = workbook::table(state.model(), state.model().order()[0]).unwrap();
    (0..TEXTS.len() as u32)
        .map(|row| match table.value(row, column) {
            CellValue::Text(text) => text,
            other => panic!("{row} {other:?}"),
        })
        .collect()
}

fn fill(
    tx: &mut Transaction<'_>,
    column: u32,
    reverse: bool,
) -> Result<(), eoc::model::ModelError> {
    let id = tx.model().order()[0];
    for (row, index) in (0..TEXTS.len()).enumerate() {
        let index = if reverse {
            TEXTS.len() - 1 - index
        } else {
            index
        };
        let text = CellValue::Text(TEXTS[index].into());
        set_value(tx, at(id, row as u32, column), text)?;
    }
    Ok(())
}

fn with_part(package: &[u8], path: &str, change: impl Fn(&str) -> String) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts(package) {
        zip.start_file(&name, SimpleFileOptions::default()).unwrap();
        let text = if name == path { change(&text) } else { text };
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn cells_keep_every_space_when_they_are_new_rewritten_or_converted() {
    for format in formats(DocumentApp::Table) {
        let (first, state) = save("cells-new", &blank(format), |tx| fill(tx, 0, false));
        assert_eq!(column(&state, 0), TEXTS);
        let (_, state) = save("cells-over", &first, |tx| fill(tx, 0, true));
        assert!(column(&state, 0).iter().rev().eq(TEXTS.iter()));
        // Inline texts of other programs have no mark as long as they need none.
        if is_xlsx(format) {
            let bare = with_part(&first, "xl/worksheets/sheet1.xml", |text| {
                text.replace(r#" xml:space="preserve""#, "")
                    .replace("<t>plain</t>", r#"<t xml:space="default">plain</t>"#)
            });
            let (_, state) = save("cells-inline", &bare, |tx| fill(tx, 0, true));
            assert!(column(&state, 0).iter().rev().eq(TEXTS.iter()));
        }
        let mut session = Session::default();
        let id = session.open_bytes(&first).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        for target in formats(DocumentApp::Table) {
            if target != format {
                let plan = session.plan_conversion(&snapshot, target).unwrap();
                let (_, state) = checked("cells-converted", plan.encode_confirmed().unwrap());
                assert_eq!(column(&state, 0), TEXTS, "{format:?} {target:?}");
            }
        }
    }
}

#[test]
fn shared_texts_of_excel_are_replaced_with_their_spaces() {
    let source = include_bytes!("../../../tests/fixtures/charts/excel/chart-line.xlsx");
    let (_, state) = save("cells-shared", source, |tx| {
        let id = tx.model().order()[0];
        let table = workbook::table(tx.model(), id)?;
        let texts: Vec<_> = table
            .cells()
            .filter(|((row, column), _)| matches!(table.value(*row, *column), CellValue::Text(_)))
            .map(|(place, _)| place)
            .collect();
        assert!(!texts.is_empty());
        for (row, column) in texts {
            set_value(tx, at(id, row, column), CellValue::Text(" x ".into()))?;
        }
        Ok(())
    });
    let table = workbook::table(state.model(), state.model().order()[0]).unwrap();
    assert!(
        table.cells().any(|((row, column), _)| {
            table.value(row, column) == CellValue::Text(" x ".into())
        })
    );
}

#[test]
fn results_formulas_names_and_filters_keep_their_spaces() {
    for format in formats(DocumentApp::Table) {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let base = doc.snapshot().unwrap();
        let sheet = base.model().order()[0];
        let filled = doc
            .edit(base.version(), |tx| {
                fill(tx, 0, false)?;
                for row in 0..TEXTS.len() as u32 {
                    let formula = format!("= A{}&\"\" ", row + 1);
                    set_value(tx, at(sheet, row, 1), CellValue::Formula(formula))?;
                }
                workbook::define_name(tx, None, "spaced", "= 1 + 2 ")
            })
            .unwrap();
        let report = Calculator::default()
            .calculate(doc, filled.version(), Command::Save, CONTEXT)
            .unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        let bytes = session
            .encode(&report.snapshot, SaveTarget::NewFile)
            .unwrap();
        let (bytes, state) = checked("results", bytes);
        let model = state.model();
        for (row, text) in TEXTS.iter().enumerate() {
            let cell = at(model.order()[0], row as u32, 1);
            let shown = Some(&CalculatedValue::Text((*text).into()));
            assert_eq!(model.formula_cache(cell), shown, "{format:?} {row}");
        }
        // A formula and a result with marked spaces are as editable as any other.
        let (_, state) = save("results-over", &bytes, |tx| {
            let sheet = tx.model().order()[0];
            set_value(tx, at(sheet, 0, 1), CellValue::Text(" new ".into()))?;
            let formula = CellValue::Formula("= A3&\" \" ".into());
            set_value(tx, at(sheet, 1, 1), formula)?;
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "spaced".into(),
                formula: "=  4 ".into(),
            })
        });
        let table = workbook::table(state.model(), state.model().order()[0]).unwrap();
        assert_eq!(table.value(0, 1), CellValue::Text(" new ".into()));
    }
    for class in [Transitional, Strict] {
        let source = blank(DocumentApp::Table.ooxml(class));
        let mut session = Session::default();
        let id = session.open_bytes(&source).unwrap();
        let doc = session.document(id).unwrap();
        let base = doc.snapshot().unwrap();
        let sheet = base.model().order()[0];
        let filled = doc.edit(base.version(), |tx| fill(tx, 0, false)).unwrap();
        let range = CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: TEXTS.len() as u32,
            column_count: 1,
        };
        let items = ["line\ninside", "tab\tinside", " before"];
        let items: Vec<String> = items.map(str::to_owned).into();
        let rule = FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: items.clone(),
                blank: false,
            },
        };
        let after = organize::apply_filter(doc, &filled, range, vec![rule]).unwrap();
        let bytes = session.encode(&after, SaveTarget::NewFile).unwrap();
        let (_, state) = checked("filter", bytes);
        let table = workbook::table(state.model(), state.model().order()[0]).unwrap();
        let FilterCondition::Values { items: read, .. } = &table.filters()[0].criteria[0].condition
        else {
            panic!("{class:?}")
        };
        assert_eq!(read, &items);
    }
}

#[test]
fn notes_and_printed_headers_keep_their_spaces() {
    for format in formats(DocumentApp::Table) {
        let banner = |text: &str| Banner {
            sections: [
                vec![BannerRun {
                    style: BannerStyle::default(),
                    item: BannerItem::Text(text.into()),
                }],
                Vec::new(),
                Vec::new(),
            ],
        };
        let banners = SheetBanners {
            odd: PageBanners {
                header: banner(" head  er "),
                footer: banner("foot \n er "),
            },
            scaled: is_xlsx(format),
            ..SheetBanners::default()
        };
        let notes: Vec<_> = TEXTS
            .iter()
            .filter(|text| !text.trim().is_empty())
            .collect();
        let (_, state) = save("notes", &blank(format), |tx| {
            let id = tx.model().order()[0];
            for (row, text) in notes.iter().enumerate() {
                tx.insert_comment(Comment {
                    target: CommentTarget::Cell(at(id, row as u32, 0)),
                    author: "EOC".into(),
                    created_unix_ms: 0,
                    text: (**text).into(),
                })?;
            }
            let settings = SheetPrintSettings {
                banners: banners.clone(),
                ..SheetPrintSettings::default()
            };
            print::set_settings(tx, id, settings)
        });
        let model = state.model();
        let sheet = model.order()[0];
        for (row, text) in notes.iter().enumerate() {
            let id = model.cell_comment(at(sheet, row as u32, 0)).unwrap();
            assert_eq!(&model.comment(id).unwrap().text, **text, "{format:?}");
        }
        let table = workbook::table(model, sheet).unwrap();
        assert_eq!(
            table.print_settings().banners.odd,
            banners.odd,
            "{format:?}"
        );
    }
}

fn paragraphs(state: &Snapshot) -> Vec<String> {
    let model = state.model();
    let order = model.order().iter();
    order
        .filter_map(|&id| EditTarget::Object(id).text(model).ok())
        .map(str::to_owned)
        .collect()
}

#[test]
fn paragraphs_headers_and_comments_of_documents_keep_their_spaces() {
    for format in formats(DocumentApp::Doc) {
        let (first, state) = save("text-new", &blank(format), |tx| {
            let id = tx.model().order()[0];
            tx.replace(id, Object::Paragraph("first".into()))?;
            let run = |text: &str| Some(vec![HeaderRun::Text(text.into())]);
            let mut props = tx.model().paragraph_properties(id)?.clone();
            props.section = Some(Box::new(Section {
                header: HeaderFooter {
                    odd: run(" head  er "),
                    ..HeaderFooter::default()
                },
                ..Section::default()
            }));
            tx.set_paragraph_properties(id, props)?;
            for text in TEXTS {
                tx.insert(Object::Paragraph(text.into()))?;
            }
            Ok(())
        });
        assert_eq!(paragraphs(&state)[1..], TEXTS, "{format:?}");
        let first_id = state.model().order()[0];
        let section = state.model().paragraph_properties(first_id).unwrap();
        let header = section
            .section
            .as_ref()
            .unwrap()
            .header
            .odd
            .clone()
            .unwrap();
        let header: String = header
            .iter()
            .map(|run| match run {
                HeaderRun::Text(text) => text.as_str(),
                HeaderRun::Field(_) => panic!("{format:?}"),
            })
            .collect();
        assert_eq!(header, " head  er ", "{format:?}");
        // Typing at both ends of a text that had no spaces there.
        let (_, state) = save("text-typed", &first, |tx| {
            let id = *tx.model().order().last().unwrap();
            let end = "plain".len();
            tx.replace_utf8(EditTarget::Object(id), &[(0..0, " "), (end..end, "  ")])
        });
        assert_eq!(paragraphs(&state).last().unwrap(), " plain  ");
        let mut session = Session::default();
        let id = session.open_bytes(&first).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        for target in formats(DocumentApp::Doc) {
            if target != format {
                let plan = session.plan_conversion(&snapshot, target).unwrap();
                let (_, state) = checked("text-converted", plan.encode_confirmed().unwrap());
                assert_eq!(paragraphs(&state)[1..], TEXTS, "{format:?} {target:?}");
            }
        }
    }
    for format in [Transitional, Strict].map(FileFormat::Docx) {
        let (_, state) = save("text-comment", &blank(format), |tx| {
            let paragraph = tx.model().order()[0];
            tx.replace(paragraph, Object::Paragraph("first".into()))?;
            tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph,
                    bytes: 0..5,
                },
                author: "EOC".into(),
                created_unix_ms: 1_714_000_000_000,
                text: " re  mark ".into(),
            })
            .map(drop)
        });
        let (_, comment) = state.model().comments().next().unwrap();
        assert_eq!(comment.text, " re  mark ");
    }
}

#[test]
fn boxes_and_notes_of_slides_keep_their_spaces() {
    let show = include_bytes!("../../../tests/fixtures/show.pptx");
    let boxed = |model: &eoc::model::Model| {
        let order = model.order().iter().copied();
        let mut boxes = order.filter(|&id| {
            EditTarget::Object(id)
                .text(model)
                .is_ok_and(|text| !text.is_empty())
        });
        boxes.next().unwrap()
    };
    for (index, text) in TEXTS.iter().enumerate() {
        let (_, state) = save(&format!("box-{index:02}"), show, |tx| {
            let id = boxed(tx.model());
            let end = EditTarget::Object(id).text(tx.model())?.len();
            tx.replace_utf8(EditTarget::Object(id), &[(0..end, text)])?;
            let slide = tx.model().slides()[0];
            tx.set_slide_notes(slide, (*text).into())
        });
        let model = state.model();
        let found = paragraphs(&state).iter().any(|shown| shown == text);
        assert!(found, "{text:?}");
        assert_eq!(model.slide_notes(model.slides()[0]).unwrap(), *text);
    }
}

#[test]
fn new_boxes_keep_their_spaces_in_every_presentation() {
    for format in formats(DocumentApp::Show) {
        let (_, state) = save("boxes", &blank(format), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 9_144_000,
                height_emu: 6_858_000,
            })?;
            let page = tx.model().slides()[0];
            for (index, text) in TEXTS.iter().enumerate() {
                let drawing = Drawing {
                    left_emu: 360_000,
                    top_emu: 360_000 * (index as i64 + 1),
                    width_emu: 7_200_000,
                    height_emu: 300_000,
                    shape: Shape::TextBox((*text).into()),
                };
                tx.insert_on_slide(page, drawing)?;
            }
            tx.set_slide_notes(page, " note  s ".into())
        });
        let model = state.model();
        let shown = paragraphs(&state);
        assert!(
            TEXTS.iter().all(|text| shown.iter().any(|s| s == text)),
            "{format:?} {shown:?}"
        );
        let notes = model.slide_notes(model.slides()[0]).unwrap();
        assert_eq!(notes, " note  s ", "{format:?}");
    }
}
