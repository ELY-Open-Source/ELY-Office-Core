use std::io::{Cursor, Read, Write};

use eoc::model::{
    CellAddress, CellValue, ObjectId, Snapshot, Table, TableError, WORKSHEET_COLUMNS as COLS,
    WORKSHEET_ROWS as ROWS,
};
use eoc::table::{
    edit::{self, Axis, Resize},
    workbook,
};
use eoc::{SaveTarget, Session};
use eoc_io::{
    Conformance, Error, FileFormat, OdfVersion, Package, Result, StreamPhase, StreamProgress,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const FILE: &str = "content.xml";
const EMPTY: &str = r#"<table:table-column table:number-columns-repeated="16384"/><table:table-row><table:table-cell/></table:table-row>"#;
const STYLES: &str = r#"<office:automatic-styles xmlns:n="urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0"
    xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
    <n:number-style s:name="N1"><n:number n:decimal-places="2" n:min-integer-digits="1"/></n:number-style>
    <n:percentage-style s:name="N2"><n:number n:decimal-places="0"/><n:text>%</n:text></n:percentage-style>
    <n:number-style s:name="N3"><n:number n:min-integer-digits="1"/></n:number-style>
    <s:style s:name="C1" s:family="table-cell" s:data-style-name="N1"><s:table-cell-properties f:wrap-option="wrap"/></s:style>
    <s:style s:name="C2" s:family="table-cell" s:data-style-name="N2"/>
    <s:style s:name="C3" s:family="table-cell" s:data-style-name="N3"/>
</office:automatic-styles>"#;
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn sheet(snapshot: &Snapshot) -> Result<&Table> {
    Ok(workbook::table(
        snapshot.model(),
        snapshot.model().order()[0],
    )?)
}

fn xml(bytes: &[u8]) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut text = String::new();
    archive.by_name(FILE)?.read_to_string(&mut text)?;
    Ok(text)
}

fn sample(version: OdfVersion, content: &str) -> Result<Vec<u8>> {
    let (base, doc) = Package::create(FileFormat::Ods(version))?;
    let source = base.encode(&doc.snapshot()?)?;
    let text = xml(&source)?;
    assert!(text.contains(EMPTY));
    let text = text
        .replace("<office:body>", &format!("{STYLES}<office:body>"))
        .replace(EMPTY, content);
    let mut archive = ZipArchive::new(Cursor::new(source))?;
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let part = archive.by_index(i)?;
        if part.name()? == FILE {
            output.start_file(
                FILE,
                SimpleFileOptions::default().compression_method(part.compression()),
            )?;
            output.write_all(text.as_bytes())?;
        } else {
            output.raw_copy_file(part)?;
        }
    }
    Ok(output.finish()?.into_inner())
}

fn reopen(bytes: &[u8]) -> Result<Snapshot> {
    let (_, doc) = Package::open(bytes)?;
    Ok(doc.snapshot()?)
}

#[test]
fn effective_format_comparison_skips_differences_in_storage_and_reports_only_changed_coordinates()
-> Result<()> {
    let mut source = Table::new(ROWS, COLS)?;
    source
        .grid_mut()
        .set_number_format(0..ROWS, 0..COLS, Some("0%"))?;
    source.set_number_format(10, 20, Some("0.00".into()))?;
    let mut other = Table::new(ROWS, COLS)?;
    other
        .grid_mut()
        .set_number_format(0..ROWS, 0..COLS, Some("0%"))?;
    other
        .grid_mut()
        .set_number_format(10..11, 20..21, Some("0.00"))?;
    assert!(source.same_number_formats(&other, 16_384)?);
    assert!(other.same_number_formats(&source, 16_384)?);
    assert!(source.grid().unwrap().same_layout(other.grid().unwrap()));
    other.set_number_format(ROWS - 1, COLS - 1, None)?;
    other.set_number_format(9, 19, Some("0.000".into()))?;
    assert!(!source.same_number_formats(&other, 16_384)?);
    let mut changes = Vec::new();
    source.number_format_changes(&other, 16_384, |rows, cols, code| {
        changes.push((rows, cols, code.map(str::to_owned)));
        Ok(())
    })?;
    assert_eq!(
        changes,
        [
            (9..10, 19..20, Some("0.000".into())),
            (ROWS - 1..ROWS, COLS - 1..COLS, None)
        ]
    );
    assert_eq!(
        source.number_format_changes(&other, 1, |_, _, _| Ok(())),
        Err(TableError::ResourceLimit)
    );
    assert_eq!(
        source.same_number_formats(&other, 1),
        Err(TableError::ResourceLimit)
    );
    assert_eq!(other.allocated_blocks(), 1);
    other.grid_mut().set_wrap(0..ROWS, 0..1, true)?;
    assert!(!source.grid().unwrap().same_layout(other.grid().unwrap()));
    Ok(())
}

#[test]
fn crossed_rectangles_and_explicit_values_match_a_cell_by_cell_comparison() -> Result<()> {
    let mut old = Table::new(17, 19)?;
    let mut new = Table::new(17, 19)?;
    for (table, shift) in [(&mut old, 0), (&mut new, 1)] {
        table
            .grid_mut()
            .set_number_format(0..9, 2..19, Some("0.00"))?;
        table
            .grid_mut()
            .set_number_format(2 + shift..16, 3..16 - shift, Some("0%"))?;
        table
            .grid_mut()
            .set_number_format(3..8 + shift, 4..12, None)?;
        table
            .grid_mut()
            .set_number_format(8..14, shift..3 + shift, Some("0.000"))?;
        table.set_number_format(4, 5 + shift, Some("0.00".into()))?;
        table.set_number_format(1 + shift, 12, None)?;
        table.set_number_format(7, 2, Some("0%".into()))?;
    }
    for (before, after) in [(&old, &new), (&new, &old)] {
        let mut seen = std::collections::BTreeSet::new();
        before.number_format_changes(after, 64_000, |rows, columns, code| {
            for r in rows {
                for c in columns.clone() {
                    assert!(seen.insert((r, c)));
                    assert_eq!(code, after.number_format(r, c));
                }
            }
            Ok(())
        })?;
        for r in 0..17 {
            for c in 0..19 {
                assert_eq!(
                    seen.contains(&(r, c)),
                    before.number_format(r, c) != after.number_format(r, c)
                );
            }
        }
    }
    Ok(())
}

#[test]
fn styled_empty_repeats_are_sparse_through_far_edits_single_cell_clears_and_history() -> Result<()>
{
    let content = r#"<table:table-column table:number-columns-repeated="16384"/>
        <table:table-row table:number-rows-repeated="1048576">
            <table:table-cell table:style-name="C1" table:number-columns-repeated="16384"/>
        </table:table-row>"#;
    for version in VERSIONS {
        let data = sample(version, content)?;
        let mut session = Session::default();
        let id = session.open_bytes(&data)?;
        let document = session.document(id)?;
        let initial = document.snapshot()?;
        let table = sheet(&initial)?;
        assert_eq!(table.allocated_blocks(), 0);
        assert_eq!(table.cells().count(), 0);
        assert_eq!(table.number_formats().count(), 0);
        assert_eq!(table.number_format(ROWS - 1, COLS - 1), Some("0.00"));
        assert!(
            table
                .grid()
                .unwrap()
                .number_format_ranges()
                .eq([(0..ROWS, 0..COLS, "0.00")])
        );
        assert_eq!(session.encode(&initial, SaveTarget::NewFile)?, data);

        let object = initial.model().order()[0];
        let far = cell(object, ROWS - 1, COLS - 1);
        let blank = cell(object, ROWS / 2, COLS / 2);
        let next = cell(object, blank.row, blank.column + 1);
        let changed = document.edit(initial.version(), |tx| {
            edit::set_value(tx, far, CellValue::Number(45.25))?;
            edit::set_number_format(tx, blank, None)?;
            edit::set_number_format(tx, next, Some("0.000".into()))
        })?;
        assert_eq!(sheet(&changed)?.cell(blank.row, blank.column), None);
        assert_eq!(
            sheet(&initial)?.number_format(blank.row, blank.column),
            Some("0.00")
        );
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        let written = xml(&saved)?;
        assert!(written.len() < 16_384);
        assert!(written.matches("<table:table-row").count() <= 5);
        assert!(written.matches("<table:table-cell").count() <= 12);
        assert!(written.contains(r#"<n:number-style s:name="N1"><n:number n:decimal-places="2" n:min-integer-digits="1"/></n:number-style>"#));
        let opened = reopen(&saved)?;
        let result = sheet(&opened)?;
        assert!(result.allocated_blocks() <= 2);
        assert!(result.grid().unwrap().number_format_ranges().count() <= 8);
        assert_eq!(result.value(far.row, far.column), CellValue::Number(45.25));
        assert_eq!(result.number_format(far.row, far.column), Some("0.00"));
        assert_eq!(result.number_format(blank.row, blank.column), None);
        assert_eq!(result.number_format(next.row, next.column), Some("0.000"));
        assert_eq!(
            result.number_format(blank.row, blank.column - 1),
            Some("0.00")
        );
        assert_eq!(
            result.number_format(blank.row + 1, blank.column),
            Some("0.00")
        );
        assert!(result.grid().unwrap().is_wrapped(blank.row, blank.column));
        assert!(result.grid().unwrap().is_wrapped(next.row, next.column));
        let undone = document.undo(changed.version())?;
        assert_eq!(session.encode(&undone, SaveTarget::NewFile)?, data);
        let redone = document.redo(undone.version())?;
        assert_eq!(sheet(&redone)?, sheet(&changed)?);
    }
    Ok(())
}

#[test]
fn implicit_row_and_column_defaults_survive_later_values_and_explicit_general() -> Result<()> {
    let content = r#"<table:table-column table:number-columns-repeated="2" table:default-cell-style-name="C1"/>
        <table:table-column table:number-columns-repeated="16382" table:default-cell-style-name="C2"/>
        <table:table-row table:default-cell-style-name="C2">
            <table:table-cell table:style-name="C3"/><table:table-cell/>
        </table:table-row>"#;
    for version in VERSIONS {
        let data = sample(version, content)?;
        let mut session = Session::default();
        let id = session.open_bytes(&data)?;
        let document = session.document(id)?;
        let initial = document.snapshot()?;
        let table = sheet(&initial)?;
        assert_eq!(table.cells().count(), 0);
        assert_eq!(table.number_format(0, 0), None);
        assert_eq!(table.number_format(0, 1), Some("0%"));
        assert_eq!(table.number_format(ROWS - 1, 1), Some("0.00"));
        assert_eq!(table.number_format(ROWS - 1, 2), Some("0%"));
        let object = initial.model().order()[0];
        let edited = document.edit(initial.version(), |tx| {
            edit::set_value(tx, cell(object, ROWS - 1, 1), CellValue::Number(12.5))?;
            edit::set_number_format(tx, cell(object, ROWS - 2, 1), None)?;
            edit::set_number_format(tx, cell(object, 0, 1), None)
        })?;
        let bytes = session.encode(&edited, SaveTarget::NewFile)?;
        assert!(xml(&bytes)?.len() < 16_384);
        let opened = reopen(&bytes)?;
        let table = sheet(&opened)?;
        assert_eq!(table.number_format(0, 0), None);
        assert_eq!(table.number_format(0, 1), None);
        assert_eq!(table.number_format(0, 2), Some("0%"));
        assert_eq!(table.number_format(ROWS - 2, 0), Some("0.00"));
        assert_eq!(table.number_format(ROWS - 2, 1), None);
        assert_eq!(table.number_format(ROWS - 2, 2), Some("0%"));
        assert_eq!(table.number_format(ROWS - 1, 1), Some("0.00"));
        assert_eq!(table.value(ROWS - 1, 1), CellValue::Number(12.5));
        assert!(table.grid().unwrap().is_wrapped(ROWS - 2, 1));
        assert!(!table.grid().unwrap().is_wrapped(0, 1));
    }
    Ok(())
}

#[test]
fn numeric_rectangles_and_overrides_project_through_row_and_column_edits() -> Result<()> {
    for version in VERSIONS {
        let mut session = Session::default();
        let id = session.create(FileFormat::Ods(version))?;
        let document = session.document(id)?;
        let initial = document.snapshot()?;
        let object = initial.model().order()[0];
        let styled = document.edit(initial.version(), |tx| {
            edit::configure(tx, object, |grid| {
                grid.set_number_format(100..900_000, 10..12_000, Some("0.00"))?;
                grid.set_number_format(300..400, 20..30, Some("0%"))
            })?;
            edit::set_number_format(tx, cell(object, 301, 21), Some("0.000".into()))?;
            edit::set_number_format(tx, cell(object, 303, 23), None)
        })?;
        assert_eq!(sheet(&styled)?.cells().count(), 1);
        assert_eq!(sheet(&styled)?.number_format(301, 21), Some("0.000"));
        assert_eq!(
            sheet(&styled)?.grid().unwrap().number_format(301, 21),
            Some("0%")
        );
        let edited = document.edit(styled.version(), |tx| {
            edit::resize(tx, object, Axis::Rows, 301, 5, Resize::Insert)?;
            edit::resize(tx, object, Axis::Columns, 22, 3, Resize::Insert)?;
            edit::resize(tx, object, Axis::Rows, 150, 2, Resize::Delete)?;
            edit::resize(tx, object, Axis::Columns, 15, 2, Resize::Delete)
        })?;
        for state in [
            &edited,
            &reopen(&session.encode(&edited, SaveTarget::NewFile)?)?,
        ] {
            let table = sheet(state)?;
            assert_eq!(table.number_format(99, 10), None);
            assert_eq!(table.number_format(100, 10), Some("0.00"));
            assert_eq!(table.number_format(900_002, 12_000), Some("0.00"));
            assert_eq!(table.number_format(900_003, 12_000), None);
            assert_eq!(table.number_format(304, 19), Some("0.000"));
            assert_eq!(table.number_format(302, 22), Some("0%"));
            assert_eq!(table.number_format(306, 24), None);
            assert_eq!(table.number_format(306, 25), Some("0%"));
            assert!(table.grid().unwrap().number_format_ranges().count() < 32);
            assert!(table.allocated_blocks() <= 2);
        }
        let undone = document.undo(edited.version())?;
        assert_eq!(sheet(&undone)?, sheet(&styled)?);
    }
    Ok(())
}

#[test]
fn repeated_void_and_empty_paragraphs_do_not_absorb_explicit_empty_strings() -> Result<()> {
    let content = r#"<table:table-column table:number-columns-repeated="16384" table:default-cell-style-name="C1"/>
        <table:table-row table:number-rows-repeated="1048575">
            <table:table-cell office:value-type="void" table:number-columns-repeated="8192"/>
            <table:table-cell table:number-columns-repeated="8192"><text:p/></table:table-cell>
        </table:table-row>
        <table:table-row>
            <table:table-cell table:number-columns-repeated="16382"/>
            <table:table-cell table:number-columns-repeated="2" office:value-type="string" office:string-value=""/>
        </table:table-row>"#;
    for version in VERSIONS {
        let bytes = sample(version, content)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let document = session.document(id)?;
        let initial = document.snapshot()?;
        let table = sheet(&initial)?;
        assert_eq!(table.allocated_blocks(), 1);
        assert_eq!(table.cells().count(), 2);
        assert_eq!(table.grid().unwrap().number_format_ranges().count(), 1);
        assert_eq!(table.value(ROWS - 2, COLS - 1), CellValue::Blank);
        assert_eq!(
            table.value(ROWS - 1, COLS - 1),
            CellValue::Text(String::new())
        );
        let object = initial.model().order()[0];
        let edited = document.edit(initial.version(), |tx| {
            edit::set_value(
                tx,
                cell(object, ROWS - 1, COLS - 2),
                CellValue::Number(24.0),
            )
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let text = xml(&saved)?;
        assert!(text.contains(r#"table:number-rows-repeated="1048575""#));
        assert!(text.contains(r#"office:string-value="""#));
        let after = reopen(&saved)?;
        let result = sheet(&after)?;
        assert_eq!(result.cells().count(), 2);
        assert_eq!(result.value(ROWS - 1, COLS - 2), CellValue::Number(24.0));
        assert_eq!(
            result.value(ROWS - 1, COLS - 1),
            CellValue::Text(String::new())
        );
        assert!(table.same_number_formats(result, 16_384)?);
    }
    Ok(())
}

#[test]
fn cancelling_repeated_row_processing_does_not_publish_partial_format_edits() -> Result<()> {
    fn stop() -> impl FnMut(StreamProgress) -> bool {
        let mut steps = 0;
        move |progress| {
            if progress.phase == StreamPhase::Model {
                steps += 1;
            }
            steps == 16
        }
    }
    let repeated = r#"<table:table-row table:number-rows-repeated="256"><table:table-cell table:style-name="C1" table:number-columns-repeated="16384"/></table:table-row>"#.repeat(4096);
    let data = sample(
        OdfVersion::V1_4,
        &format!(r#"<table:table-column table:number-columns-repeated="16384"/>{repeated}"#),
    )?;
    assert!(matches!(
        Package::open_workbook(&data, None, stop()),
        Err(Error::Cancelled)
    ));
    let (package, doc) = Package::open_workbook(&data, None, |_| false)?;
    let initial = doc.snapshot()?;
    assert_eq!(sheet(&initial)?.allocated_blocks(), 0);
    assert_eq!(
        sheet(&initial)?
            .grid()
            .unwrap()
            .number_format_ranges()
            .count(),
        1
    );
    let target = cell(initial.model().order()[0], ROWS - 1, COLS - 1);
    let changed = doc.edit(initial.version(), |tx| {
        edit::set_number_format(tx, target, None)
    })?;
    assert_eq!(
        package.encode_workbook(&changed, stop()),
        Err(Error::Cancelled)
    );
    assert_eq!(package.encode(&initial)?, data);
    assert_eq!(doc.snapshot()?.version(), changed.version());
    let saved = package.encode_workbook(&changed, |_| false)?;
    let reopened = reopen(&saved)?;
    let result = sheet(&reopened)?;
    assert_eq!(result.allocated_blocks(), 0);
    assert_eq!(result.number_format(ROWS - 1, COLS - 1), None);
    assert_eq!(result.number_format(ROWS - 1, COLS - 2), Some("0.00"));
    assert_eq!(result.number_format(ROWS - 2, COLS - 1), Some("0.00"));
    assert!(result.same_number_formats(sheet(&changed)?, 16_384)?);
    Ok(())
}

#[test]
fn sheets_named_with_spaces_alone_keep_their_names_in_both_formats() -> Result<()> {
    const NAMES: [&str; 5] = [" ", "  ", "\u{a0}", "\u{2009}", "\u{3000}"];
    for format in [
        FileFormat::Xlsx(Conformance::Transitional),
        FileFormat::Ods(OdfVersion::V1_4),
    ] {
        let (package, doc) = Package::create(format)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let state = doc.edit(start.version(), |tx| {
            for (row, name) in (0..).zip(NAMES) {
                let other = workbook::add_sheet(tx, name)?;
                edit::set_value(tx, cell(other, 0, 0), CellValue::Number(f64::from(row)))?;
                let source = format!("='{name}'!A1+1");
                edit::set_value(tx, cell(first, row, 0), CellValue::Formula(source))?;
            }
            Ok(())
        })?;
        let (_, doc) = Package::open(&package.encode(&state)?)?;
        let read = doc.snapshot()?;
        let model = read.model();
        for (row, name) in (0..).zip(NAMES) {
            let other = model.sheet_by_name(name);
            assert!(other.is_some(), "{format:?} {name:?}");
            let formula = workbook::table(model, model.order()[0])?.formula(row, 0);
            let parsed = eoc::table::formula::parse(formula.unwrap()).unwrap();
            assert_eq!(parsed.references()[0].sheet.as_deref(), Some(name));
        }
    }
    Ok(())
}
