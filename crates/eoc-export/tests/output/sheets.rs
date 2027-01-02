use super::*;
use eoc_export::PageSelection;
use eoc_export::image::{ImageOptions, PageError, PageSet};
use eoc_export::sheet::{PlacedText, SheetError, SheetOptions, SheetOutput, SheetPages};
use eoc_model::{
    CellAddress, CellRange, CellValue, Condition, ConditionalRule, ConditionalStyle, Location,
    PrintArea, PrintPaper, PrintScale, RuleKind, RuleSettings, SheetPrintSettings, SheetRule,
    Sparkline,
};
use eoc_table::edit::{set_annotations, set_number_format, set_value};
use eoc_table::eval::Context;
use eoc_table::format::Locale;
use eoc_table::grid::{DEFAULT_COLUMN_WIDTH as W, DEFAULT_ROW_HEIGHT as H};
use eoc_table::print::set_settings;
use eoc_table::workbook::{add_sheet, new_workbook};

pub const CONTEXT: Context = Context {
    now: 45_000.,
    seed: 1,
    cell_limit: 256,
};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

pub fn settings(rows: u32, columns: u32, percent: u16) -> SheetPrintSettings {
    SheetPrintSettings {
        paper: PrintPaper {
            width: 5 * W,
            height: 4 * H,
        },
        margins: [0; 4],
        areas: vec![PrintArea {
            rows: 0..rows,
            columns: 0..columns,
        }],
        scale: PrintScale::Percent(percent),
        ..Default::default()
    }
}

fn outputs(state: &Snapshot, sheets: &[ObjectId]) -> Vec<SheetOutput> {
    sheets
        .iter()
        .map(|&id| SheetOutput::new(state, id, Locale::EnUs, &CONTEXT, 16, &mut || false).unwrap())
        .collect()
}

fn sheet_options() -> SheetOptions {
    SheetOptions {
        screen: 96,
        style: style(),
        allow_omissions: false,
        values: Default::default(),
    }
}

fn placed<'a>(pages: &'a SheetPages<'_>, row: u32, column: u32) -> &'a PlacedText {
    pages
        .pages()
        .iter()
        .flat_map(|p| &p.texts)
        .find(|t| (t.address.row, t.address.column) == (row, column))
        .unwrap()
}

#[test]
fn text_runs_over_empty_cells_and_numbers_never_lose_digits_silently() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    let state = doc
        .edit(base.version(), |tx| {
            for (row, column, value) in [
                (0, 0, CellValue::Text("WWWWWWWWWW".into())),
                (0, 2, CellValue::Text("x".into())),
                (1, 0, CellValue::Text("WWWWWW".into())),
                (2, 0, CellValue::Number(1_234_567_890_123.)),
                (2, 1, CellValue::Number(1. / 3.)),
                (2, 2, CellValue::Number(7.)),
                (3, 0, CellValue::Boolean(true)),
            ] {
                set_value(tx, cell(id, row, column), value)?;
            }
            set_number_format(tx, cell(id, 2, 0), Some("0".into()))?;
            set_settings(tx, id, settings(4, 5, 100))
        })
        .unwrap();
    let outputs = outputs(&state, &[id]);
    let mut fonts = fonts();
    let options = sheet_options();
    let all = PageSelection::default();
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
    let cut = placed(&pages, 0, 0);
    assert_eq!(cut.clip.unwrap().width, 2 * W);
    let free = placed(&pages, 1, 0);
    assert_eq!(free.clip, None);
    assert!(free.lines[0].1.advance > W as i64);
    let hashes = &placed(&pages, 2, 0).text;
    assert!(hashes.len() > 3 && hashes.chars().all(|c| c == '#'));
    let third = &placed(&pages, 2, 1).text;
    assert!(third.starts_with("0.333") && third.len() < 11, "{third}");
    assert_eq!(
        pages.truncated(),
        [(1, cell(id, 0, 0)), (1, cell(id, 2, 0))]
    );
    // Numbers end a quarter of a digit before the edge, logical values are centered and all sit at the
    // bottom.
    let seven = &placed(&pages, 2, 2).lines[0];
    let inset = seven.1.advance / 4;
    assert_eq!(seven.0[0] + seven.1.advance, 3 * W as i64 - inset);
    let flag = &placed(&pages, 3, 0).lines[0];
    assert!((2 * flag.0[0] + flag.1.advance - W as i64).abs() <= 1);
    assert_eq!(flag.0[1] - flag.1.ascent + flag.1.thickness, 4 * H as i64);
    let mut set = PageSet::sheets(pages).unwrap();
    let image = set
        .image(
            0,
            &ImageOptions {
                dpi: 96,
                ..Default::default()
            },
            &mut || false,
        )
        .unwrap();
    assert_eq!((image.width, image.height), (320, 80));
    let inked = |x: std::ops::Range<u32>, y: std::ops::Range<u32>| {
        y.flat_map(|y| x.clone().map(move |x| (x, y)))
            .any(|(x, y)| pixel(&image, x, y) != [255; 3])
    };
    assert!(inked(64..128, 0..20) && inked(64..90, 20..40));
    assert!(!inked(110..320, 20..40));
    assert!(!inked(128..160, 40..60) && inked(180..192, 40..60));
    let file = set.pdf(&mut || false).unwrap();
    assert!(file.starts_with(b"%PDF-1.7") && file.ends_with(b"%%EOF\n"));
}

#[test]
fn fills_and_text_follow_the_print_scale_and_pages_are_numbered_through_the_workbook() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let first = base.model().order()[0];
    let state = doc
        .edit(base.version(), |tx| {
            let second = add_sheet(tx, "B")?;
            for id in [first, second] {
                for row in 0..6 {
                    set_value(tx, cell(id, row, 0), CellValue::Number(f64::from(row)))?;
                }
                set_settings(tx, id, settings(6, 1, 100))?;
            }
            let range = CellRange {
                table: second,
                first_row: 5,
                first_column: 0,
                row_count: 1,
                column_count: 1,
            };
            eoc_table::rules::insert(
                tx,
                SheetRule {
                    origin: None,
                    kind: RuleKind::ConditionalFormat,
                    range,
                    formulas: vec!["=TRUE".into()],
                    settings: RuleSettings::Conditional(ConditionalRule {
                        condition: Condition::Expression,
                        style: ConditionalStyle {
                            fill: Some(BLUE.into()),
                            ..Default::default()
                        },
                        priority: 1,
                        stop_if_true: false,
                    }),
                },
            )?;
            let mut half = settings(6, 1, 50);
            half.row_breaks = vec![4];
            set_settings(tx, second, half)
        })
        .unwrap();
    let sheets = state.model().order().to_vec();
    let outputs = outputs(&state, &sheets);
    let mut fonts = fonts();
    let options = sheet_options();
    let selection = PageSelection {
        ranges: vec![2..=2, 4..=4],
        ..Default::default()
    };
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &selection, &mut || false).unwrap();
    let info: Vec<_> = pages
        .pages()
        .iter()
        .map(|p| (p.physical, p.sheet))
        .collect();
    assert_eq!(info, [(2, sheets[0]), (4, sheets[1])]);
    assert_eq!(pages.pages()[1].texts[1].percent, 50);
    let mut set = PageSet::sheets(pages).unwrap();
    let image = set
        .image(
            1,
            &ImageOptions {
                dpi: 192,
                ..Default::default()
            },
            &mut || false,
        )
        .unwrap();
    // The second row of a half-size page covers 64 by 20 pixels at twice the base density.
    assert_eq!(pixel(&image, 0, 19), [255; 3]);
    assert_eq!(pixel(&image, 0, 20), BLUE);
    assert_eq!(pixel(&image, 63, 39), BLUE);
    assert_eq!(pixel(&image, 64, 39), [255; 3]);
    assert_eq!(pixel(&image, 0, 40), [255; 3]);
}

#[test]
fn a_sparkline_over_too_many_cells_is_refused_by_cell_unless_the_loss_is_accepted() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    let state = doc
        .edit(base.version(), |tx| {
            for row in 0..6 {
                set_value(tx, cell(id, row, 0), CellValue::Number(f64::from(row)))?;
            }
            let mut notes = eoc_model::SheetAnnotations::default();
            notes.sparklines.push(Sparkline {
                origin: None,
                anchor: cell(id, 5, 1),
                source: CellRange {
                    table: id,
                    first_row: 0,
                    first_column: 0,
                    row_count: 70_000,
                    column_count: 1,
                },
                absolute: [false; 4],
                look: None,
            });
            set_annotations(tx, id, notes)?;
            set_settings(tx, id, settings(6, 2, 100))
        })
        .unwrap();
    let outputs = outputs(&state, &[id]);
    let mut fonts = fonts();
    let mut options = sheet_options();
    let first = PageSelection {
        ranges: std::iter::once(1..=1).collect(),
        ..Default::default()
    };
    let all = PageSelection::default();
    assert!(
        SheetPages::new(&outputs, &mut fonts, &options, &first, &mut || false)
            .unwrap()
            .omissions()
            .is_empty()
    );
    let result = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false);
    assert!(matches!(
        result.err(),
        Some(PageError::Sheet(SheetError::Unsupported(Location::Cells(r))))
            if (r.table, r.first_row, r.first_column) == (id, 5, 1)
    ));
    options.allow_omissions = true;
    let pages = SheetPages::new(&outputs, &mut fonts, &options, &all, &mut || false).unwrap();
    assert_eq!(pages.omissions().len(), 1);
    assert_eq!(pages.pages().len(), 2);
}
