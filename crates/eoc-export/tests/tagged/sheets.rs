use super::reader::File;
use super::{fonts, restricted};
use eoc_export::image::PageError;
use eoc_export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc_export::{PageSelection, PdfError, PdfOptions};
use eoc_model::{
    CellAddress, CellRange, CellValue, EMU_PER_PT, ObjectId, PrintArea, PrintPaper, PrintScale,
    SheetPrintSettings, Snapshot,
};
use eoc_table::edit::{configure, merge, set_number_format, set_value};
use eoc_table::eval::Context;
use eoc_table::format::Locale;
use eoc_table::grid::{DEFAULT_COLUMN_WIDTH as W, DEFAULT_ROW_HEIGHT as H};
use eoc_table::print::set_settings;
use eoc_table::workbook::{add_sheet, new_workbook};
use eoc_text::TextStyle;

pub const CONTEXT: Context = Context {
    now: 45_000.,
    seed: 1,
    cell_limit: 256,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn text(value: &str) -> CellValue {
    CellValue::Text(value.into())
}

/// Two pages for the first worksheet with repeated titles, one page for the second.
pub fn book() -> (Snapshot, [ObjectId; 2]) {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let first = base.model().order()[0];
    let mut second = first;
    let state = doc
        .edit(base.version(), |tx| {
            for (row, column, value) in [
                (0, 0, text("Item")),
                (0, 1, text("Q")),
                (0, 3, text("R")),
                (1, 0, text("a")),
                (1, 1, CellValue::Number(1.5)),
                (1, 2, text("Hidden")),
                (1, 3, text("中文")),
                (2, 0, text("b")),
                (3, 0, text("c")),
                (3, 3, CellValue::Number(4.)),
            ] {
                set_value(tx, at(first, row, column), value)?;
            }
            set_number_format(tx, at(first, 1, 1), Some("0.00".into()))?;
            merge(
                tx,
                CellRange {
                    table: first,
                    first_row: 0,
                    first_column: 1,
                    row_count: 1,
                    column_count: 2,
                },
            )?;
            configure(tx, first, |grid| grid.columns.set_hidden(2..3, true))?;
            let settings = SheetPrintSettings {
                paper: PrintPaper {
                    width: 5 * W,
                    height: H * 3 / 2,
                },
                margins: [0; 4],
                areas: vec![PrintArea {
                    rows: 0..4,
                    columns: 0..4,
                }],
                repeat_rows: Some(0..1),
                repeat_columns: Some(0..1),
                scale: PrintScale::Percent(50),
                ..Default::default()
            };
            set_settings(tx, first, settings.clone())?;
            second = add_sheet(tx, "Two")?;
            set_value(tx, at(second, 0, 0), text("End"))?;
            set_settings(
                tx,
                second,
                SheetPrintSettings {
                    areas: vec![PrintArea {
                        rows: 0..1,
                        columns: 0..1,
                    }],
                    repeat_rows: None,
                    repeat_columns: None,
                    ..settings
                },
            )
        })
        .unwrap();
    (state, [first, second])
}

fn outputs(state: &Snapshot, sheets: &[ObjectId]) -> Vec<SheetOutput> {
    sheets
        .iter()
        .map(|&id| SheetOutput::new(state, id, Locale::EnUs, &CONTEXT, 16, &mut || false).unwrap())
        .collect()
}

pub fn options(families: &[&str]) -> SheetOptions {
    SheetOptions {
        screen: 96,
        style: TextStyle {
            families: families.iter().map(|&name| name.to_owned()).collect(),
            ..TextStyle::default()
        },
        allow_omissions: false,
        values: Default::default(),
    }
}

fn matches_preview(file: &File, pages: &SheetPages<'_>) {
    assert_eq!(file.pages.len(), pages.pages().len());
    for (printed, page) in file.pages.iter().zip(pages.pages()) {
        let mut glyphs = printed.glyphs.iter();
        for item in &page.texts {
            assert_eq!(item.angle, 0);
            for ([x, y], line) in &item.lines {
                for cluster in &line.clusters {
                    let glyph = glyphs.next().unwrap();
                    assert_eq!(glyph.text, item.text[cluster.bytes.clone()]);
                    let scale = f64::from(item.percent) / 100.;
                    let left = (*x as f64 + cluster.start as f64 * scale) / EMU_PER_PT as f64;
                    let bottom = (page.height as f64 - *y as f64) / EMU_PER_PT as f64;
                    assert!((glyph.origin[0] - left).abs() < 1e-3);
                    assert!((glyph.origin[1] - bottom).abs() < 1e-3);
                }
            }
        }
        assert!(glyphs.next().is_none());
    }
}

#[test]
fn a_worksheet_is_one_regular_table_with_titles_read_once_across_its_pages() {
    let (state, sheets) = book();
    let outputs = outputs(&state, &sheets);
    let mut fonts = fonts();
    let options = options(&["EOC-Latn", "EOC-Hans"]);
    let all = PageSelection::default();
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
    let result = pages
        .pdf_with(&PdfOptions::default(), &mut || false)
        .unwrap();
    assert!(result.report.missing_alternatives.is_empty());
    let file = File::open(result.bytes);
    let name = &state.model().sheet(sheets[0]).unwrap().name;
    assert_eq!(
        file.structure(),
        [
            r#"Sect[Table[TR[TH(Column)[P["Item"]] TH(Column)[P["Q"]] TH(Column)[P["R"]]] TR[TH(Row)[P["a"]] TD[P["1.50"]] TD[P["中文"]]] TR[TH(Row)[P["b"]] TD[] TD[]] TR[TH(Row)[P["c"]] TD[] TD[P["4"]]]]]"#,
            r#"Sect[Table[TR[TD[P["End"]]]]]"#,
        ]
    );
    let count = pages.pages().len();
    assert_eq!(count, 3);
    assert_eq!(file.pages[0].artifacts, "");
    assert_eq!(file.pages[1].artifacts, "ItemQR");
    assert_eq!(file.bookmarks(), [format!("{name} 1"), "Two 3".into()]);
    matches_preview(&file, &pages);
    let second = PageSelection {
        ranges: std::iter::once(2..=2).collect(),
        ..PageSelection::default()
    };
    drop(pages);
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &second, &mut || false).unwrap();
    let file = File::open(pages.pdf(&mut || false).unwrap());
    let lines = file.structure();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with(r#"Sect[Table[TR[TH(Column)[P["Item"]]"#));
    assert!(!lines[0].contains(r#""a""#) && !lines[0].contains("End"));
    assert_eq!(file.pages[0].artifacts, "");
    assert_eq!(pages.pdf(&mut || true), Err(PdfError::Cancelled));
}

#[test]
fn worksheet_fonts_that_forbid_embedding_are_refused_or_replaced() {
    let (state, sheets) = book();
    let outputs = outputs(&state, &sheets);
    let mut fonts = fonts();
    let locked = fonts.add_embedded_as("Locked", restricted()).unwrap()[0];
    let options = options(&["Locked", "EOC-Latn", "EOC-Hans"]);
    let last = PageSelection {
        ranges: std::iter::once(3..=3).collect(),
        ..PageSelection::default()
    };
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &last, &mut || false).unwrap();
    assert_eq!(
        pages.pdf(&mut || false),
        Err(PdfError::EmbeddingDenied(locked))
    );
    drop(pages);
    let result: Result<_, PageError> =
        SheetPages::with_embeddable_fonts(&outputs, &mut fonts, &options, &last, &mut || false);
    let (pages, report) = result.unwrap();
    assert_eq!(report.replaced.len(), 1);
    assert_eq!(report.replaced[0].font, locked);
    assert_eq!(report.replaced[0].pages, [3]);
    let file = File::open(pages.pdf(&mut || false).unwrap());
    assert_eq!(file.structure(), [r#"Sect[Table[TR[TD[P["End"]]]]]"#]);
    matches_preview(&file, &pages);
}

#[test]
fn headers_and_headings_are_artifacts_and_cell_decoration_stays_vector() {
    use eoc_model::{
        BannerItem, BannerRun, BannerStyle, BorderLine, CellFill, FillPattern, GradientStop,
        LineStyle,
    };
    let (state, sheets) = book();
    let state = state
        .preview_edit(|tx| {
            let mut page = eoc_table::workbook::table(tx.model(), sheets[0])?
                .print_settings()
                .clone();
            page.headings = true;
            page.margins = [400_000; 4];
            page.paper = PrintPaper::A4;
            page.scale = PrintScale::Percent(100);
            page.banners.odd.footer.sections[1].push(BannerRun {
                style: BannerStyle::default(),
                item: BannerItem::Text("EOC".into()),
            });
            set_settings(tx, sheets[0], page)?;
            eoc_table::edit::configure(tx, sheets[0], |grid| {
                grid.update_look(0..1, 0..1, |look| {
                    look.fill = Some(CellFill::Pattern {
                        pattern: FillPattern::DarkUp,
                        ink: [255, 0, 0],
                        paper: [0, 255, 0],
                    });
                    look.borders.bottom = Some(BorderLine {
                        width_emu: 9525,
                        style: LineStyle::Dashed,
                        rgb: [0, 0, 255],
                    });
                })?;
                grid.update_look(1..2, 0..1, |look| {
                    let stop = |offset, rgb| GradientStop { offset, rgb };
                    look.fill = Some(CellFill::Linear {
                        angle: 0,
                        stops: vec![stop(0, [0; 3]), stop(100_000, [255; 3])],
                    });
                })
            })
        })
        .unwrap();
    let outputs = outputs(&state, &sheets[..1]);
    let mut fonts = fonts();
    let options = options(&["EOC-Latn", "EOC-Hans"]);
    let all = PageSelection::default();
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
    let bytes = pages.pdf(&mut || false).unwrap();
    let raw = String::from_utf8_lossy(&super::plain::plain(&bytes)).into_owned();
    // A dash of 6 and 2 logical pixels, a hatch and an axial ramp.
    assert!(raw.contains("[4.5 1.5]") && raw.contains("0 0 1 RG"));
    assert!(raw.contains("/PatternType 1") && raw.contains("/ShadingType 2"));
    assert!(!raw.contains("/Subtype /Image"));
    let file = File::open(bytes);
    assert_eq!(file.pages.len(), pages.pages().len());
    for page in &file.pages {
        assert!(page.artifacts.contains("EOC") && page.artifacts.contains('A'));
        let content = page.marked.values().flatten();
        assert!(content.clone().next().is_some());
        assert!(content.into_iter().all(|(_, text)| text != "EOC"));
    }
}
