//! A conditional format without a result costs its own look, never the sheet.
use std::io::{Cursor, Read, Write};

use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{CellAddress, CellRange, CellValue, ConditionKind, ObjectId, Snapshot};
use eoc::render::DeviceRect;
use eoc::table::edit;
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::GridView;
use eoc::table::rules::{self, Evaluator, RuleError};
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, DocumentApp, Result};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const CONTEXT: Context = Context {
    now: 45_000.,
    seed: 1,
    cell_limit: 64,
};
const RED: [u8; 3] = [200, 0, 0];
const GREEN: [u8; 3] = [0, 200, 0];

/// Rules by priority: a bar and icons with unknown limits or names, an unknown kind and a name that
/// does not exist, then two that work.
const RULES: &str = r#"<conditionalFormatting sqref="A1:A4"><cfRule type="dataBar" priority="1"><dataBar><cfvo type="novel"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule><cfRule type="novel" priority="2"/><cfRule type="expression" dxfId="0" priority="3"><formula>NOSUCHFUNCTION(A1)</formula></cfRule><cfRule type="iconSet" priority="4"><iconSet iconSet="3Novel"><cfvo type="percent" val="0"/><cfvo type="percent" val="33"/><cfvo type="percent" val="67"/></iconSet></cfRule><cfRule type="cellIs" dxfId="0" priority="5" operator="greaterThan"><formula>2</formula></cfRule><cfRule type="expression" dxfId="1" priority="6"><formula>A1&gt;0</formula></cfRule></conditionalFormatting><conditionalFormatting sqref="C9:C10"><cfRule type="top10" dxfId="0" priority="7" rank="1"/></conditionalFormatting>"#;

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn book(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(class))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let table = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        for row in 0..4 {
            let at = CellAddress {
                table,
                row,
                column: 0,
            };
            edit::set_value(tx, at, CellValue::Number(f64::from(row) + 1.))?;
            edit::set_number_format(tx, at, Some("0".into()))?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let sheet = part(&bytes, SHEET).replace("</sheetData>", &format!("</sheetData>{RULES}"));
    let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let path = (0..archive.len())
        .map(|index| {
            archive
                .by_index(index)
                .unwrap()
                .name()
                .unwrap()
                .into_owned()
        })
        .find(|name| name.starts_with("xl/style"))
        .unwrap();
    let styles = part(&bytes, &path);
    let fill = |rgb: &str| {
        format!(r#"<dxf><fill><patternFill><bgColor rgb="FF{rgb}"/></patternFill></fill></dxf>"#)
    };
    let dxfs = format!(
        r#"<dxfs count="2">{}{}</dxfs>"#,
        fill("C80000"),
        fill("00C800")
    );
    assert!(!styles.contains("<dxfs"));
    let styles = styles.replace("</styleSheet>", &format!("{dxfs}</styleSheet>"));
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if name != SHEET && name != path {
            zip.raw_copy_file(file).unwrap();
        }
    }
    for (path, text) in [(SHEET, &sheet), (path.as_str(), &styles)] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    Ok(zip.finish().unwrap().into_inner())
}

fn open(bytes: &[u8]) -> Result<(Snapshot, ObjectId)> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    let state = session.document(file)?.snapshot()?;
    let id = state.model().order()[0];
    Ok((state, id))
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    fonts
}

fn style() -> TextStyle {
    TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    }
}

const SHOWN: [ConditionKind; 4] = [
    ConditionKind::DataBar,
    ConditionKind::Unknown,
    ConditionKind::IconSet,
    ConditionKind::Expression,
];

fn kinds(skipped: &[rules::SkippedRule], id: ObjectId) -> Vec<ConditionKind> {
    let range = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 4,
        column_count: 1,
    };
    let mut kinds: Vec<_> = skipped
        .iter()
        .filter(|rule| rule.range == range)
        .map(|rule| rule.kind)
        .collect();
    kinds.sort();
    kinds
}

#[test]
fn the_grid_shows_the_sheet_and_the_rules_with_a_result() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = book(class)?;
        let (state, id) = open(&bytes)?;
        let mut view = GridView::new(128, 80, 1., 1.).unwrap();
        view.calculation = CONTEXT;
        let layout = view.layout(&state, id).unwrap();
        let mut expected = SHOWN.to_vec();
        expected.sort();
        assert_eq!(kinds(layout.skipped_rules(), id), expected, "{class:?}");
        // The rule outside the window was never asked.
        assert_eq!(layout.skipped_rules().len(), 4);
        let area = DeviceRect {
            x: 0,
            y: 0,
            width: 128,
            height: 80,
        };
        let tile = layout.paint(&mut fonts(), &style(), area, 1 << 20).unwrap();
        for (row, rgb) in [GREEN, GREEN, RED, RED].into_iter().enumerate() {
            let pixel = &tile.pixels()[((row * 20 + 4) * 128 + 4) * 4..][..3];
            assert_eq!(pixel, rgb, "{class:?} row {row}");
        }
        // The strict query still names the error.
        let first = CellAddress {
            table: id,
            row: 0,
            column: 0,
        };
        assert_eq!(
            rules::style(&state, first, &CONTEXT),
            Err(RuleError::Unsupported)
        );
    }
    Ok(())
}

#[test]
fn pages_and_pdf_are_written_and_name_the_rules_they_lack() -> Result<()> {
    let (state, id) = open(&book(Conformance::Transitional)?)?;
    let output = [SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let mut expected = SHOWN.to_vec();
    expected.sort();
    assert_eq!(kinds(output[0].skipped_rules(), id), expected);
    let fills: Vec<_> = output[0].preview()[0]
        .cells
        .iter()
        .map(|cell| cell.conditional.fill_rgb())
        .collect();
    assert_eq!(fills, [Some(GREEN), Some(GREEN), Some(RED), Some(RED)]);
    let mut fonts = fonts();
    let options = SheetOptions {
        style: style(),
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert_eq!(kinds(pages.skipped_rules(), id), expected);
    assert!(pages.omissions().is_empty());
    assert!(pages.pdf(&mut || false).unwrap().starts_with(b"%PDF"));
    Ok(())
}

#[test]
fn a_rule_over_the_cell_limit_is_tried_once_and_the_next_one_applies() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&book(Conformance::Transitional)?)?;
    let doc = session.document(file)?;
    let id = doc.snapshot()?.model().order()[0];
    let rule = |priority, text: &str, rgb: [u8; 3]| {
        let options = eoc::model::ConditionalRule {
            priority,
            stop_if_true: false,
            condition: eoc::model::Condition::Expression,
            style: eoc::model::ConditionalStyle {
                fill: Some(rgb.into()),
                ..Default::default()
            },
        };
        let range = CellRange {
            table: id,
            first_row: 0,
            first_column: 4,
            row_count: 3,
            column_count: 1,
        };
        eoc::model::SheetRule::conditional(range, options, vec![text.into()])
    };
    let limited = Context {
        cell_limit: 2,
        ..CONTEXT
    };
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        rules::insert(tx, rule(20, "=SUM($A$1:$A$4)>0", RED))?;
        rules::insert(tx, rule(21, "=TRUE", GREEN)).map(drop)
    })?;
    let mut evaluator = Evaluator::new(&state, &limited);
    for row in 0..3 {
        let at = CellAddress {
            table: id,
            row,
            column: 4,
        };
        assert_eq!(evaluator.style(at).unwrap().fill_rgb(), Some(GREEN));
    }
    let skipped: Vec<_> = evaluator.skipped().collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].error, RuleError::Limit);
    Ok(())
}

#[test]
fn a_rule_that_waits_for_a_formula_is_left_out_on_screen_and_in_print() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&book(Conformance::Transitional)?)?;
    let doc = session.document(file)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let at = CellAddress {
        table: id,
        row: 1,
        column: 0,
    };
    let state = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at, CellValue::Formula("=1+1".into()))
    })?;
    let mut view = GridView::new(128, 80, 1., 1.).unwrap();
    view.calculation = CONTEXT;
    let layout = view.layout(&state, id).unwrap();
    let skipped = layout.skipped_rules();
    assert!(
        skipped
            .iter()
            .any(|rule| rule.kind == ConditionKind::CellIs)
    );
    let output = SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap();
    let printed = output.skipped_rules();
    assert!(
        printed
            .iter()
            .any(|rule| rule.kind == ConditionKind::CellIs)
    );
    // Anything but a view of the sheet needs the result.
    let refused = Evaluator::new(&state, &CONTEXT).style(at);
    assert!(matches!(refused, Err(RuleError::Eval(_))));
    Ok(())
}

#[test]
fn a_number_format_without_a_rendering_costs_its_cell_and_not_the_sheet() -> Result<()> {
    use eoc::export::image::PageError;
    use eoc::export::sheet::SheetError;
    use eoc::model::{Location, Object};
    use eoc::table::workbook;
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let at = |row| CellAddress {
        table: id,
        row,
        column: 0,
    };
    let state = doc.edit(blank.version(), |tx| {
        for row in 0..2 {
            edit::set_value(tx, at(row), CellValue::Number(1234.))?;
        }
        // An edit refuses this code, but a file can hold it.
        let mut next = workbook::table(tx.model(), id)?.clone();
        next.set_number_format(0, 0, Some("[$-ffff]0".into()))
            .unwrap();
        tx.replace(id, Object::Table(next))
    })?;
    let lost = Location::Cells(CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    });
    let view = GridView::new(128, 80, 1., 1.).unwrap();
    let layout = view.layout(&state, id).unwrap();
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 128,
        height: 80,
    };
    let mut fonts = fonts();
    let tile = layout.paint(&mut fonts, &style(), area, 1 << 20).unwrap();
    assert_eq!(tile.undrawn(), std::slice::from_ref(&lost));
    let first = layout
        .placed_text(0, &mut fonts, &style())
        .unwrap()
        .unwrap();
    assert_eq!(first.text.value.text, "1234");
    let output = [SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let mut options = SheetOptions {
        style: style(),
        allow_omissions: false,
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let refused = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false);
    assert!(matches!(
        refused.err(),
        Some(PageError::Sheet(SheetError::Unsupported(place))) if place == lost
    ));
    options.allow_omissions = true;
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert_eq!(pages.omissions(), [lost]);
    assert_eq!(pages.pages()[0].texts.len(), 2);
    Ok(())
}
