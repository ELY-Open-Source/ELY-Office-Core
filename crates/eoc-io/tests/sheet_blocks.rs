use std::io::{Cursor, Write};

use eoc_io::{Error, Package, Result};
use eoc_model::quota::{self, Limits, Quota};
use eoc_model::{Cell, CellValue, DiagnosticKind, FormulaKind, Location, Object, Snapshot, Table};
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
const SHEET: &str = "xl/worksheets/sheet1.xml";
// Whitespace between rows has no meaning, but this much of it ends a block of markup.
const PAD: usize = 90 * 1024;

fn book(sheet: &str) -> Result<Vec<u8>> {
    let part = |name, kind: &str| {
        format!(r#"<Override PartName="/xl/{name}.xml" ContentType="{TYPE}.{kind}+xml"/>"#)
    };
    let types = [
        part("workbook", "sheet.main"),
        part("worksheets/sheet1", "worksheet"),
        part("styles", "styles"),
        part("sharedStrings", "sharedStrings"),
    ]
    .concat();
    let link = |id, kind, target| {
        format!(r#"<Relationship Id="rId{id}" Type="{REL}/{kind}" Target="{target}"/>"#)
    };
    let links = [
        link(1, "worksheet", "worksheets/sheet1.xml"),
        link(2, "styles", "styles.xml"),
        link(3, "sharedStrings", "sharedStrings.xml"),
    ]
    .concat();
    let parts = [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{types}</Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{PACKAGE}/relationships">{}</Relationships>"#,
                link(1, "officeDocument", "xl/workbook.xml")
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="A" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(r#"<Relationships xmlns="{PACKAGE}/relationships">{links}</Relationships>"#),
        ),
        (
            "xl/styles.xml",
            format!(
                r#"<styleSheet xmlns="{MAIN}"><numFmts count="3"><numFmt numFmtId="170" formatCode="0.000"/><numFmt numFmtId="171" formatCode="0.000"/><numFmt numFmtId="172" formatCode="0.00"/></numFmts><fonts count="2"><font><name val="EOC"/></font><font><b/><name val="EOC-B"/></font></fonts><cellStyleXfs count="1"><xf fontId="0"/></cellStyleXfs><cellXfs count="7"><xf fontId="0"/><xf numFmtId="170" fontId="0"/><xf numFmtId="171" fontId="0"/><xf numFmtId="2" fontId="1" applyFont="1"/><xf numFmtId="172" fontId="1" applyFont="1"/><xf fontId="0" applyProtection="1"><protection locked="0"/></xf><xf fontId="0" applyAlignment="1"><alignment wrapText="1" textRotation="90"/></xf></cellXfs></styleSheet>"#
            ),
        ),
        (
            "xl/sharedStrings.xml",
            format!(
                r#"<sst xmlns="{MAIN}"><si><t>plain</t></si><si><r><t>two </t></r><r><rPr><rFont val="EOC-B"/></rPr><t>fonts</t></r></si></sst>"#
            ),
        ),
        (SHEET, sheet.to_owned()),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(text.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn worksheet(rows: &[&str], pad: usize, tail: &str) -> String {
    let gap = " ".repeat(pad);
    let rows = rows
        .iter()
        .map(|row| format!("{row}{gap}"))
        .collect::<String>();
    format!(
        r#"<x:worksheet xmlns:x="{MAIN}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:k="urn:eoc:test"><x:sheetPr><x:outlinePr summaryBelow="0"/></x:sheetPr><x:sheetFormatPr defaultRowHeight="18" customHeight="1"/><x:cols><x:col min="2" max="3" width="12" style="1" outlineLevel="1"/><x:col min="6" max="6" width="9" style="4"/></x:cols><x:sheetData>{rows}</x:sheetData>{tail}</x:worksheet>"#
    )
}

const ROWS: [&str; 16] = [
    r#"<x:row><x:c><x:v>1</x:v></x:c><x:c s="2"><x:v>2.5</x:v></x:c><x:c t="s"><x:v>0</x:v></x:c></x:row>"#,
    r#"<x:row ht="30" customHeight="1" s="3" customFormat="1"><x:c s="3"><x:v>1</x:v></x:c><x:c s="1"><x:v>2</x:v></x:c><x:c s="0" t="s"><x:v>1</x:v></x:c></x:row>"#,
    r#"<x:row r="5" outlineLevel="1"><x:c r="A5" s="4"><x:f t="shared" si="0" ref="A5:A11">B5*2</x:f><x:v>0</x:v></x:c><x:c r="F5" s="3"><x:v>4</x:v></x:c></x:row>"#,
    r#"<x:row outlineLevel="1" hidden="1"><x:c r="A6"><x:f t="shared" si="0"/><x:v>0</x:v></x:c><x:c r="D6" s="5"><x:v>9</x:v></x:c></x:row>"#,
    r#"<x:row outlineLevel="1"><x:c><x:f>1+</x:f><x:v>3</x:v></x:c><x:c s="6" t="inlineStr"><x:is><x:t xml:space="preserve"> a &amp; b </x:t></x:is></x:c></x:row>"#,
    r#"<x:row r="8" collapsed="1"><x:c r="A8"><x:f t="shared" si="0"/><x:v>0</x:v></x:c></x:row>"#,
    r#"<x:row r="9"><x:c r="H9"><x:f t="array" ref="H9:H12">A1:A4*2</x:f><x:v>2</x:v></x:c></x:row>"#,
    r#"<mc:AlternateContent><mc:Choice Requires="k"><x:row r="10"><x:c r="H10"><x:v>77</x:v></x:c></x:row></mc:Choice><mc:Fallback><x:row r="10"><x:c r="H10"><x:v>4</x:v></x:c></x:row></mc:Fallback></mc:AlternateContent>"#,
    r#"<x:row r="11"><x:c r="A11"><x:f t="shared" si="0"/><x:v>0</x:v></x:c><x:c r="H11"><x:v>6</x:v></x:c></x:row>"#,
    r#"<x:row r="12"><x:c r="H12"><x:v>8</x:v></x:c></x:row>"#,
    r#"<x:row r="20"><x:c r="A20"><x:v>5</x:v></x:c><x:c r="B20"><x:f>A20*A1</x:f><x:v>5</x:v></x:c><x:c r="J20"><x:f t="array" ref="J20:J22">A20:A22*2</x:f><x:v>10</x:v></x:c></x:row>"#,
    r#"<x:row r="21"><x:c r="A21"><x:v>1</x:v></x:c><x:c r="B21"><x:f t="dataTable" ref="B21:B22" r1="A1"/><x:v>1</x:v></x:c><x:c r="J21"><x:v>2</x:v></x:c></x:row>"#,
    r#"<x:row r="22"><x:c r="A22"><x:v>2</x:v></x:c><x:c r="B22"><x:v>2</x:v></x:c><x:c r="J22"><x:v>4</x:v></x:c></x:row>"#,
    r#"<x:row r="30"><x:c r="A30" t="b"><x:v>1</x:v></x:c><x:c r="B30" t="e"><x:v>#N/A</x:v></x:c></x:row>"#,
    r#"<x:row r="31"><x:c r="A31"><x:v>1</x:v></x:c><x:c r="B31"/></x:row>"#,
    r#"<x:row r="1048576"><x:c r="XFD1048576"><x:f>Unknown!A1</x:f><x:v>1</x:v></x:c></x:row>"#,
];
const TAIL: &str = r#"<x:sheetProtection sheet="1"/><x:protectedRanges><x:protectedRange name="p" sqref="C1:C4"/></x:protectedRanges><x:mergeCells count="1"><x:mergeCell ref="A31:B32"/></x:mergeCells><x:conditionalFormatting sqref="A1:A9"><x:cfRule type="expression" priority="1"><x:formula>A1&gt;1</x:formula></x:cfRule></x:conditionalFormatting>"#;

fn table(snapshot: &Snapshot) -> Result<&Table> {
    let model = snapshot.model();
    match model.object(model.order()[0])? {
        Object::Table(table) => Ok(table),
        _ => Err(Error::InvalidPackage),
    }
}

// Object numbers differ between documents and offsets between sources. The marked text must not.
fn issues(snapshot: &Snapshot, source: &str) -> Vec<(DiagnosticKind, String)> {
    snapshot
        .model()
        .diagnostics()
        .map(|issue| {
            let place = match &issue.location {
                Location::Source { part, bytes, .. } => {
                    assert_eq!(&**part, SHEET);
                    source[bytes.clone()].replace("  ", "")
                }
                Location::Cells(r) => format!(
                    "{} {} {} {}",
                    r.first_row, r.first_column, r.row_count, r.column_count
                ),
                Location::Object(_) => "object".into(),
                other => format!("{other:?}"),
            };
            (issue.kind, place)
        })
        .collect()
}

#[test]
fn rows_in_blocks_load_the_same_workbook_as_one_tree() -> Result<()> {
    let whole_text = worksheet(&ROWS, 0, TAIL);
    let split_text = worksheet(&ROWS, PAD, TAIL);
    let (_, whole) = Package::open(&book(&whole_text)?)?;
    let (package, split) = Package::open(&book(&split_text)?)?;
    let (whole, split) = (whole.snapshot()?, split.snapshot()?);
    let (a, b) = (table(&whole)?, table(&split)?);
    assert!(a.cells().eq(b.cells()));
    for ((row, column), _) in a.cells() {
        assert!(a.same_value(b, row, column), "{row} {column}");
        assert_eq!(a.number_format(row, column), b.number_format(row, column));
    }
    assert_eq!(a.grid(), b.grid());
    assert_eq!(a.formula_regions(), b.formula_regions());
    assert!(a.number_formats().eq(b.number_formats()));
    assert_eq!(b.formula(10, 0), Some("=B11*2"));
    assert_eq!(b.number_format(0, 1), Some("0.000"));
    assert_eq!(
        b.value(1_048_575, 16_383),
        CellValue::Formula("=Unknown!A1".into())
    );
    let region = |row, column| {
        b.formula_region(row, column)
            .map(|r| (&r.kind, r.rows.clone()))
    };
    assert_eq!(region(21, 9), Some((&FormulaKind::Array, 19..22)));
    assert_eq!(region(21, 1), Some((&FormulaKind::DataTable, 20..22)));
    // H10 comes from an alternate branch, so its array keeps the source markup.
    assert_eq!(region(8, 7), None);
    let caches = |s: &Snapshot| {
        s.model()
            .cached_formula_cells()
            .map(|at| ((at.row, at.column), s.model().formula_cache(at).cloned()))
            .collect::<Vec<_>>()
    };
    assert_eq!(caches(&whole), caches(&split));
    let expected = issues(&whole, &whole_text);
    assert_eq!(issues(&split, &split_text), expected);
    let unresolved: Vec<_> = expected
        .iter()
        .filter(|(kind, _)| *kind == DiagnosticKind::UnresolvedDependency)
        .map(|(_, text)| text.as_str())
        .collect();
    assert_eq!(unresolved, ["<x:f>1+</x:f>"]);
    assert!(matches!(package.encode(&split), Err(Error::Model(_))));
    Ok(())
}

#[test]
fn an_unchanged_save_keeps_the_markup_read_in_blocks() -> Result<()> {
    let text = worksheet(&ROWS, PAD, TAIL).replace("<x:f>1+</x:f>", "<x:f>1+1</x:f>");
    let (package, doc) = Package::open(&book(&text)?)?;
    let saved = package.encode(&doc.snapshot()?)?;
    let (again, _) = Package::open(&saved)?;
    assert_eq!(again.part(SHEET)?, text.as_bytes());
    Ok(())
}

#[test]
fn a_cell_code_that_differs_from_its_track_stays_on_the_cell() -> Result<()> {
    for pad in [0, PAD] {
        let (_, doc) = Package::open(&book(&worksheet(&ROWS, pad, TAIL))?)?;
        let snapshot = doc.snapshot()?;
        let sheet = table(&snapshot)?;
        // B1 repeats its column's code under another id. B2 differs from its row's code.
        let own: Vec<_> = sheet.number_formats().collect();
        assert_eq!(own, [((1, 1), "0.000"), ((4, 0), "0.00")], "{pad}");
        let grid = sheet.grid().ok_or(Error::InvalidPackage)?;
        assert_eq!(grid.number_format(0, 1), Some("0.000"));
        assert_eq!(grid.number_format(1, 1), Some("0.00"));
        assert_eq!(grid.number_format(1, 2), None);
        assert_eq!(grid.number_format(4, 5), Some("0.00"));
    }
    Ok(())
}

#[test]
fn a_byte_order_mark_does_not_move_the_block_boundaries() -> Result<()> {
    let plain = worksheet(&ROWS, PAD, TAIL);
    let marked = format!("\u{feff}{plain}");
    let (_, a) = Package::open(&book(&plain)?)?;
    let (_, b) = Package::open(&book(&marked)?)?;
    let (a, b) = (a.snapshot()?, b.snapshot()?);
    assert!(table(&a)?.cells().eq(table(&b)?.cells()));
    assert_eq!(issues(&a, &plain), issues(&b, &marked));
    Ok(())
}

#[test]
fn faults_in_a_later_block_are_refused_like_faults_in_one_tree() -> Result<()> {
    let bad = [
        (r#"<x:row r="3"/>"#, Error::InvalidXml),
        (
            r#"<x:row r="40"><x:c r="A41"><x:v>1</x:v></x:c></x:row>"#,
            Error::InvalidXml,
        ),
        (
            r#"<x:row r="40"><x:c r="A40"><x:v>x</x:v></x:c></x:row>"#,
            Error::InvalidXml,
        ),
        (
            r#"<x:row r="40"><x:c r="A40" t="s"><x:v>9</x:v></x:c></x:row>"#,
            Error::InvalidPackage,
        ),
        (
            r#"<x:row r="40"><x:c r="A40" r="A40"/></x:row>"#,
            Error::InvalidXml,
        ),
        (r#"<x:row r="40"><y:c/></x:row>"#, Error::InvalidXml),
        (r#"<x:row r="40"><x:c></x:row>"#, Error::InvalidXml),
    ];
    for (row, error) in bad {
        let mut rows = ROWS[..15].to_vec();
        rows.push(row);
        for pad in [0, PAD] {
            let result = Package::open(&book(&worksheet(&rows, pad, ""))?);
            assert_eq!(result.err(), Some(error), "{pad} {row}");
        }
    }
    let twice = worksheet(&ROWS, PAD, "<x:sheetData/>");
    assert_eq!(Package::open(&book(&twice)?).err(), Some(Error::InvalidXml));
    Ok(())
}

#[test]
fn cancelling_between_blocks_publishes_nothing() -> Result<()> {
    let data = book(&worksheet(&ROWS, PAD, TAIL))?;
    let total = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = total.clone();
    Package::open_workbook(&data, None, move |p| {
        count.set(p.checkpoints);
        false
    })?;
    for stop in (1..=total.get()).step_by(7) {
        let result = Package::open_workbook(&data, None, move |p| p.checkpoints == stop);
        assert_eq!(result.err(), Some(Error::Cancelled), "{stop}");
    }
    Ok(())
}

#[test]
fn a_sheet_with_more_nodes_than_one_tree_opens_and_saves_an_edit() -> Result<()> {
    // Each line is an element and a text node, so the part holds 2,097,152 of them.
    let mut rows: String = (1..1_048_576)
        .map(|r| format!("<row r=\"{r}\"/>\n"))
        .collect();
    rows.push_str(r#"<row r="1048576"><c r="A1048576"><v>7</v></c></row>"#);
    let data = book(&format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData>{rows}</sheetData></worksheet>"#
    ))?;
    let (package, document) = Package::open(&data)?;
    let base = document.snapshot()?;
    assert_eq!(table(&base)?.value(1_048_575, 0), CellValue::Number(7.0));
    let id = base.model().order()[0];
    let mut edited = table(&base)?.clone();
    let text = "changed".to_owned();
    edited.set(
        600_000,
        2,
        Cell {
            text,
            ..Cell::default()
        },
    )?;
    let after = document.edit(base.version(), |tx| tx.replace(id, Object::Table(edited)))?;
    let (_, saved) = Package::open(&package.encode(&after)?)?;
    let saved = saved.snapshot()?;
    let saved = table(&saved)?;
    assert_eq!(saved.cell(600_000, 2).map(|c| &*c.text), Some("changed"));
    assert_eq!(saved.value(1_048_575, 0), CellValue::Number(7.0));
    Ok(())
}

#[test]
fn decoded_cells_count_at_their_real_size_against_the_memory_quota() -> Result<()> {
    let data = book(&format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>22</v></c><c r="C1"><v>333</v></c></row></sheetData></worksheet>"#
    ))?;
    let open = |bytes: u64| {
        let mut limits = Limits::default();
        limits.set(Quota::MemoryBytes, bytes).unwrap();
        let (result, report) = quota::measure(limits, || 0, || Package::open(&data));
        let named = report.exceeded.map(|error| (error.quota, error.limit));
        let refused = result.is_err().then_some((Quota::MemoryBytes, bytes));
        assert_eq!(named, refused);
        result.err()
    };
    let (mut refused, mut accepted) = (0, 1 << 20);
    while accepted - refused > 1 {
        let middle = (refused + accepted) / 2;
        match open(middle) {
            None => accepted = middle,
            Some(Error::Limit) => refused = middle,
            Some(error) => return Err(error),
        }
    }
    let cells = (3 * Table::CELL_BYTES + "122333".len()) as u64;
    assert!((cells..cells + 1024).contains(&accepted), "{accepted}");
    assert_eq!(open(accepted - 1), Some(Error::Limit));
    assert_eq!(open(accepted), None);
    assert_eq!(open(accepted + 1), None);
    Ok(())
}
