//! Copies of data bars and icon sets are rules of their own and can be saved.
use std::io::{Cursor, Read, Write};

use eoc::model::{
    CellAddress, CellRange, CellValue, ObjectId, RuleDrawing, RuleSettings, Snapshot,
};
use eoc::table::organize::{Arriving, CopiedCells, PasteLimits, paste_cells};
use eoc::table::remap::move_range;
use eoc::table::{edit, workbook};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, DocumentApp, Result};
use zip::{ZipArchive, ZipWriter};

const SHEET: &str = "xl/worksheets/sheet1.xml";

/// The rules of A2:E6 as Excel 16.0.20625 writes them: a plain bar, one with every property, and
/// icons in the three forms of the file.
const RULES: &str = r#"<conditionalFormatting sqref="A2:A6"><cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar></cfRule></conditionalFormatting><conditionalFormatting sqref="B2:B6"><cfRule type="dataBar" priority="2"><dataBar showValue="0"><cfvo type="num" val="2"/><cfvo type="formula" val="$A$6"/><color rgb="FF638EC6"/></dataBar><extLst><ext uri="{B025F937-C7B1-47D3-B67F-A62EFF666E3E}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:id>{CA7652B8-CB8F-4CF7-B20A-F09984083F5C}</x14:id></ext></extLst></cfRule></conditionalFormatting><conditionalFormatting sqref="C2:C6"><cfRule type="iconSet" priority="3"><iconSet><cfvo type="percent" val="0"/><cfvo type="percent" val="33"/><cfvo type="percent" val="67"/></iconSet></cfRule></conditionalFormatting>"#;
const MORE: &str = r#"<extLst><ext uri="{78C0D931-6437-407d-A8EE-F0AAD7539E65}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:conditionalFormattings><x14:conditionalFormatting xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:cfRule type="dataBar" id="{CA7652B8-CB8F-4CF7-B20A-F09984083F5C}"><x14:dataBar minLength="0" maxLength="100" border="1" gradient="0" direction="rightToLeft" negativeBarBorderColorSameAsPositive="0" axisPosition="middle"><x14:cfvo type="num"><xm:f>2</xm:f></x14:cfvo><x14:cfvo type="formula"><xm:f>$A$6</xm:f></x14:cfvo><x14:borderColor rgb="FF112233"/><x14:negativeFillColor rgb="FFC00000"/><x14:negativeBorderColor rgb="FF445566"/><x14:axisColor rgb="FF0000C0"/></x14:dataBar></x14:cfRule><xm:sqref>B2:B6</xm:sqref></x14:conditionalFormatting><x14:conditionalFormatting xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:cfRule type="iconSet" priority="4" id="{3E318D07-9F02-42E0-A1E2-44401F938210}"><x14:iconSet iconSet="3Stars" reverse="1"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>67</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>D2:D6</xm:sqref></x14:conditionalFormatting><x14:conditionalFormatting xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><x14:cfRule type="iconSet" priority="5" id="{242BCB2A-CA4B-480A-9772-061DB69624A1}"><x14:iconSet showValue="0" custom="1"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent" gte="0"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>67</xm:f></x14:cfvo><x14:cfIcon iconSet="NoIcons" iconId="0"/><x14:cfIcon iconSet="3TrafficLights1" iconId="1"/><x14:cfIcon iconSet="3TrafficLights1" iconId="2"/></x14:iconSet></x14:cfRule><xm:sqref>E2:E6</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst>"#;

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
        for row in 1..6 {
            for column in 0..5 {
                let number = f64::from(row * (column + 1)) - 4.;
                let at = CellAddress { table, row, column };
                edit::set_value(tx, at, CellValue::Number(number))?;
            }
        }
        workbook::add_sheet(tx, "Other").map(drop)
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let sheet = part(&bytes, SHEET);
    assert!(!sheet.contains("<extLst"));
    let sheet = sheet
        .replace("</sheetData>", &format!("</sheetData>{RULES}"))
        .replace("</worksheet>", &format!("{MORE}</worksheet>"));
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        if file.name().unwrap() != SHEET {
            zip.raw_copy_file(file).unwrap();
        }
    }
    zip.start_file(SHEET, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(sheet.as_bytes()).unwrap();
    Ok(zip.finish().unwrap().into_inner())
}

type Drawn = (u32, String, RuleDrawing, Vec<String>);

/// The rules of a sheet by priority. A part that completes a bar must have the cells of one.
fn drawn(state: &Snapshot, sheet: usize) -> Result<Vec<Drawn>> {
    let notes = workbook::table(state.model(), state.model().order()[sheet])?.annotations();
    let (mut rules, mut parts) = (Vec::new(), Vec::new());
    for rule in &notes.rules {
        let RuleSettings::Drawn(own) = &rule.settings else {
            panic!("{rule:?}");
        };
        let name = char::from(b'A' + rule.range.first_column as u8);
        let (first, count) = (rule.range.first_row + 1, rule.range.row_count);
        let place = format!("{name}{first}x{count}");
        if own.drawing == RuleDrawing::Extension {
            parts.push(place);
        } else {
            let text = rule.formulas.clone();
            rules.push((own.priority, place, own.drawing.clone(), text));
        }
    }
    rules.sort_by_key(|rule| rule.0);
    for part in parts {
        let owner = rules.iter().find(|rule| rule.1 == part);
        assert!(matches!(owner.unwrap().2, RuleDrawing::Bar(_)));
    }
    Ok(rules)
}

fn cells(table: ObjectId, first_column: u32, column_count: u32) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column,
        row_count: 5,
        column_count,
    }
}

/// The five rules in other columns and from another priority.
fn shifted(rules: &[Drawn], columns: u8, priority: u32) -> Vec<Drawn> {
    let shifted = rules.iter().map(|(place, range, drawing, text)| {
        let name = char::from(range.as_bytes()[0] + columns);
        let range = format!("{name}{}", &range[1..]);
        (place + priority, range, drawing.clone(), text.clone())
    });
    shifted.collect()
}

#[test]
fn copies_of_bars_and_icons_are_rules_of_their_own_in_every_file() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let bytes = book(class)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let [first, other] = [0, 1].map(|at| start.model().order()[at]);
        let original = drawn(&start, 0)?;
        assert_eq!(original.len(), 5);
        let copied = CopiedCells {
            source: &start,
            range: cells(first, 0, 5),
            address: None,
            above: Arriving::default(),
        };
        let limits = PasteLimits {
            cells: 100,
            excel: true,
        };
        let paste = |doc: &eoc::model::Document, table, excel| {
            let limits = PasteLimits { excel, ..limits };
            let version = doc.snapshot().unwrap().version();
            paste_cells(doc, version, copied, cells(table, 7, 5), limits)
        };
        paste(doc, first, true)?;
        let state = paste(doc, other, true)?.snapshot;
        // Excel puts the copies before the rules that were there.
        let mut both = shifted(&original, 7, 0);
        both.extend(shifted(&original, 0, 5));
        assert_eq!(drawn(&state, 0)?, both);
        assert_eq!(drawn(&state, 1)?, shifted(&original, 7, 0));
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        // Excel reads the extension only under this identifier, letter by letter.
        let uri = r#"uri="{78C0D931-6437-407d-A8EE-F0AAD7539E65}""#;
        for path in [SHEET, "xl/worksheets/sheet2.xml"] {
            assert_eq!(part(&saved, path).matches(uri).count(), 1, "{path}");
        }
        let (_, reopened) = eoc_io::Package::open(&saved)?;
        let read = reopened.snapshot()?;
        assert_eq!(drawn(&read, 0)?, both);
        assert_eq!(drawn(&read, 1)?, shifted(&original, 7, 0));

        // Another workbook takes them too, unless its format has no place for them.
        for (excel, left_out) in [(true, 0), (false, 5)] {
            let mut session = Session::default();
            let file = session.create(DocumentApp::Table.ooxml(class))?;
            let doc = session.document(file)?;
            let table = doc.snapshot()?.model().order()[0];
            let pasted = paste(doc, table, excel)?;
            assert_eq!(pasted.left_out, left_out);
            let saved = session.encode(&pasted.snapshot, SaveTarget::NewFile)?;
            let (_, reopened) = eoc_io::Package::open(&saved)?;
            let expected = if excel {
                shifted(&original, 7, 0)
            } else {
                Vec::new()
            };
            assert_eq!(drawn(&reopened.snapshot()?, 0)?, expected);
        }

        // Cells that are cut take their rules along to another sheet.
        let back = doc.undo(state.version())?;
        let back = doc.undo(back.version())?;
        assert_eq!(drawn(&back, 0)?, original);
        let target = CellAddress {
            table: other,
            row: 1,
            column: 0,
        };
        let moved = doc.edit(back.version(), |tx| {
            move_range(tx, cells(first, 0, 5), target)
        })?;
        assert!(drawn(&moved, 0)?.is_empty());
        let saved = session.encode(&moved, SaveTarget::NewFile)?;
        let (_, reopened) = eoc_io::Package::open(&saved)?;
        let places = |rules: Vec<Drawn>| {
            let places = rules.into_iter().map(|rule| (rule.1, rule.2));
            places.collect::<Vec<_>>()
        };
        let expected = places(original);
        assert_eq!(places(drawn(&moved, 1)?), expected);
        assert_eq!(places(drawn(&reopened.snapshot()?, 1)?), expected);
    }
    Ok(())
}
