use std::io::{Cursor, Read, Write};

use eoc::{MergeData, MergeError, RecordSelection, Session};
use eoc_io::Conformance::{self, Strict, Transitional};
use eoc_io::FileFormat::{Docx, Ods, Xlsx};
use eoc_io::{Error, FileFormat, OdfVersion, Package, Result};
use eoc_model::{Capability, CellAddress, CellValue, EditTarget, ModelError, Snapshot};
use eoc_table::{edit, workbook};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const SHEET: &str = "xl/worksheets/sheet1.xml";

fn blank(format: FileFormat) -> Result<Vec<u8>> {
    let (package, document) = Package::create(format)?;
    package.encode(&document.snapshot()?)
}

fn replace(bytes: &[u8], path: &str, old: &str, new: &str) -> Result<Vec<u8>> {
    let mut files = ZipArchive::new(Cursor::new(bytes))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let mut replaced = false;
    for i in 0..files.len() {
        let mut file = files.by_index(i)?;
        if file.name()? == path {
            let mut xml = String::new();
            file.read_to_string(&mut xml)?;
            assert!(xml.contains(old));
            out.start_file(
                path,
                SimpleFileOptions::default().compression_method(file.compression()),
            )?;
            out.write_all(xml.replacen(old, new, 1).as_bytes())?;
            replaced = true;
        } else {
            out.raw_copy_file(file)?;
        }
    }
    if !replaced {
        assert!(old.is_empty());
        out.start_file(path, SimpleFileOptions::default())?;
        out.write_all(new.as_bytes())?;
    }
    Ok(out.finish()?.into_inner())
}

fn source(format: FileFormat) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(format)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let at = |row, column| CellAddress {
        table: sheet,
        row,
        column,
    };
    let data = doc.edit(initial.version(), |tx| {
        for (row, column, value) in [
            (0, 1, CellValue::Text("E".into())),
            (1, 1, CellValue::Text("D".into())),
            (1, 2, CellValue::Text("D".into())),
            (1, 4, CellValue::Text("A".into())),
            (1, 5, CellValue::Text("E".into())),
            (2, 1, CellValue::Number(12000.0)),
            (2, 2, CellValue::Formula("=1+2".into())),
            (2, 4, CellValue::Text("B".into())),
            (2, 5, CellValue::Boolean(true)),
            (3, 1, CellValue::Number(33000.0)),
            (4, 1, CellValue::Number(8000.0)),
            (4, 4, CellValue::Text("A".into())),
            (4, 5, CellValue::Boolean(false)),
        ] {
            edit::set_value(tx, at(row, column), value)?;
        }
        edit::configure(tx, sheet, |grid| {
            grid.rows.set_hidden(0..1, true)?;
            grid.rows.set_hidden(3..4, true)?;
            grid.columns.set_hidden(0..1, true)?;
            grid.columns.set_hidden(2..4, true)?;
            grid.set_locked(2..3, 5..6, false)
        })
    })?;
    let locked = doc.edit(data.version(), |tx| {
        workbook::protect_sheet(tx, sheet, true)
    })?;
    let bytes = package.encode(&locked)?;
    let (_, reopened) = Package::open(&bytes)?;
    let saved = reopened.snapshot()?;
    let table = saved.model().order()[0];
    let amount = CellAddress {
        table,
        row: 2,
        column: 1,
    };
    assert_eq!(saved.model().cell_capability(amount)?, Capability::ReadOnly);
    assert_eq!(
        saved.model().cell_capability(CellAddress {
            column: 5,
            ..amount
        })?,
        Capability::Editable
    );
    assert!(matches!(
        reopened.edit(saved.version(), |tx| edit::set_value(
            tx,
            amount,
            CellValue::Number(0.)
        )),
        Err(ModelError::Restricted { .. })
    ));
    assert_eq!(
        workbook::table(saved.model(), table)?.formula(2, 2),
        Some("=1+2")
    );
    assert_eq!(reopened.snapshot()?.version(), saved.version());
    Ok(bytes)
}

fn paragraph(snapshot: &Snapshot) -> Result<&str> {
    let model = snapshot.model();
    Ok(EditTarget::Object(model.order()[0]).text(model)?)
}

#[test]
fn visible_columns_map_to_the_same_values_in_the_preview_and_native_output() -> Result<()> {
    let template = replace(
        &blank(Docx(Strict))?,
        "word/document.xml",
        "<w:p/>",
        r#"<w:p><w:fldSimple w:instr="MERGEFIELD A"><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr="MERGEFIELD D"><w:r><w:t>2</w:t></w:r></w:fldSimple></w:p>"#,
    )?;
    let mut session = Session::default();
    let id = session.open_bytes(&template)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    for format in [Xlsx(Strict), Xlsx(Transitional)]
        .into_iter()
        .chain(VERSIONS.map(Ods))
    {
        let bytes = source(format)?;
        let data = MergeData::worksheet(&bytes, "Sheet1")?;
        assert_eq!(data.headers(), &["D", "A", "E"]);
        assert_eq!(data.record_count(), 2);
        assert_eq!(data.value(1, 2)?, "TRUE");
        assert_eq!(data.value(2, 2)?, "FALSE");
        assert_eq!(data.value(3, 0), Err(Error::InvalidRange));
        assert_eq!(data.value(1, 4), Err(Error::InvalidRange));
        assert!(matches!(
            session.mail_merge(&base, data, &[("A", 4), ("D", 1)]),
            Err(MergeError::InvalidMapping)
        ));
        let data = MergeData::worksheet(&bytes, "Sheet1")?;
        let job = session
            .mail_merge(&base, data, &[("D", 0), ("A", 1)])
            .unwrap();
        assert_eq!(job.record_count(), 2);
        assert_eq!(paragraph(&job.preview(1).unwrap())?, "B/12000");
        assert_eq!(paragraph(&job.preview(2).unwrap())?, "A/8000");
        let files = job
            .documents(RecordSelection::Current(2), &mut || false)
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].record, 2);
        let (_, copy) = Package::open(&files[0].bytes)?;
        assert_eq!(paragraph(&copy.snapshot()?)?, "A/8000");
        assert_eq!(doc.snapshot()?.version(), base.version());
        assert_eq!(paragraph(&base)?, "1/2");
    }
    Ok(())
}

fn excel(class: Conformance) -> Result<Vec<u8>> {
    replace(
        &blank(Xlsx(class))?,
        SHEET,
        "<sheetData/>",
        r#"
        <sheetPr filterMode="1"/><sheetFormatPr defaultRowHeight="15" zeroHeight="1"/>
        <cols><col min="2" max="3" hidden="1" width="10" customWidth="1"/></cols>
        <sheetData>
        <row r="1" hidden="1"><c t="e"><v>#REF!</v></c></row>
        <row r="2" hidden="0"><c t="str"><v>A</v></c><c r="D2" t="str"><v>D</v></c></row>
        <row r="3" hidden="0"><c t="str"><v>B</v></c><c><f>1+2</f></c><c r="D3"><f>3*4000</f><v>12000</v></c></row>
        <row r="4" hidden="1"><c t="e"><v>#REF!</v></c></row>
        <row r="6" hidden="0"><c t="str"><v>A</v></c><c r="D6"><v>8000</v></c></row>
        </sheetData><sheetProtection sheet="1"/>
        <autoFilter ref="A2:D6"><filterColumn colId="3"><filters><filter val="12000"/><filter val="8000"/></filters></filterColumn></autoFilter>
        <mergeCells count="1"><mergeCell ref="B4:C4"/></mergeCells>"#,
    )
}

fn cached(data: &MergeData) -> Result<()> {
    assert_eq!(data.headers(), &["A", "D"]);
    assert_eq!(data.record_count(), 2);
    assert_eq!(data.value(1, 0)?, "B");
    assert_eq!(data.value(1, 1)?, "12000");
    assert_eq!(data.value(2, 0)?, "A");
    assert_eq!(data.value(2, 1)?, "8000");
    Ok(())
}

#[test]
fn excel_rejects_pending_results_only_where_a_visible_formula_needs_them() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = excel(class)?;
        cached(&MergeData::worksheet(&bytes, "Sheet1")?)?;
        for property in [r#"calcCompleted="0""#, r#"fullCalcOnLoad="1""#] {
            let pending = replace(
                &bytes,
                "xl/workbook.xml",
                "</workbook>",
                &format!("<calcPr {property}/></workbook>"),
            )?;
            assert_eq!(
                MergeData::worksheet(&pending, "Sheet1").unwrap_err(),
                Error::Unrepresentable
            );
            let literals = replace(&pending, SHEET, "<f>3*4000</f>", "")?;
            cached(&MergeData::worksheet(&literals, "Sheet1")?)?;
        }
        for (old, new, error) in [
            (
                "<f>3*4000</f>",
                r#"<f ca="1">3*4000</f>"#,
                Error::Unrepresentable,
            ),
            ("<v>12000</v>", "", Error::Unrepresentable),
            ("B4:C4", "C3:D3", Error::Unrepresentable),
            (r#"hidden="1""#, r#"hidden="2""#, Error::InvalidXml),
            ("<v>D</v>", "<v> a </v>", Error::InvalidRange),
            (
                r#"min="2" max="3""#,
                r#"min="1" max="4""#,
                Error::InvalidRange,
            ),
        ] {
            let invalid = replace(&bytes, SHEET, old, new)?;
            assert_eq!(MergeData::worksheet(&invalid, "Sheet1").unwrap_err(), error);
        }
    }
    Ok(())
}

fn open_document(version: OdfVersion) -> Result<Vec<u8>> {
    replace(
        &blank(Ods(version))?,
        "content.xml",
        r#"<table:table-column table:number-columns-repeated="16384"/><table:table-row><table:table-cell/></table:table-row>"#,
        r##"<table:table-column/>
        <table:table-column-group table:display="false"><table:table-column table:number-columns-repeated="2"/></table:table-column-group>
        <table:table-column/><table:table-column table:visibility="collapse"/>
        <table:table-row table:visibility="collapse"><table:table-cell office:value-type="error" office:error="#REF!"/></table:table-row>
        <table:table-row>
        <table:table-cell office:value-type="string" office:string-value="A" table:number-columns-repeated="3"/>
        <table:table-cell office:value-type="string" office:string-value="D"/>
        <table:table-cell office:value-type="string" office:string-value="D"/>
        </table:table-row>
        <table:table-row>
        <table:table-cell office:value-type="string" office:string-value="B"/>
        <table:table-cell table:number-columns-repeated="2" office:value-type="error" office:error="#REF!"/>
        <table:table-cell xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2" table:formula="of:=3*4000" office:value-type="float" office:value="12000"/>
        </table:table-row>
        <table:table-row table:visibility="filter" table:number-rows-repeated="1000"><table:table-cell office:value-type="float" office:value="33000"/></table:table-row>
        <table:table-row-group table:display="0"><table:table-row><table:table-cell table:formula="of:=1+2"/></table:table-row></table:table-row-group>
        <table:table-row>
        <table:table-cell office:value-type="string" office:string-value="A"/>
        <table:table-cell table:number-columns-repeated="2"/>
        <table:table-cell office:value-type="float" office:value="8000"/>
        </table:table-row>"##,
    )
}

#[test]
fn grouped_filtered_and_repeated_ods_tracks_only_contribute_visible_cells() -> Result<()> {
    for version in VERSIONS {
        let bytes = open_document(version)?;
        cached(&MergeData::worksheet(&bytes, "Sheet1")?)?;
        for (old, new, error) in [
            (
                r#"table:visibility="filter""#,
                r#"table:visibility="2""#,
                Error::InvalidXml,
            ),
            (
                r#"table:display="false""#,
                r#"table:display="2""#,
                Error::InvalidXml,
            ),
            (
                r#"table:formula="of:=3*4000""#,
                r#"table:formula="""#,
                Error::Unrepresentable,
            ),
            (
                r#"office:value-type="float" office:value="12000""#,
                "",
                Error::Unrepresentable,
            ),
            (
                r#"table:visibility="collapse""#,
                r#"table:visibility="visible""#,
                Error::InvalidRange,
            ),
            (
                r#"table:number-rows-repeated="1000""#,
                r#"table:number-rows-repeated="0""#,
                Error::InvalidXml,
            ),
            (
                r#"table:number-rows-repeated="1000""#,
                r#"table:number-rows-repeated="1048576""#,
                Error::Limit,
            ),
        ] {
            let invalid = replace(&bytes, "content.xml", old, new)?;
            assert_eq!(MergeData::worksheet(&invalid, "Sheet1").unwrap_err(), error);
        }
    }
    Ok(())
}

#[test]
fn protected_ods_hides_only_masked_values_at_their_original_field_positions() -> Result<()> {
    let sheet = blank(Ods(OdfVersion::V1_4))?;
    let sheet = replace(
        &sheet,
        "META-INF/manifest.xml",
        "</manifest:manifest>",
        r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#,
    )?;
    let sheet = replace(
        &sheet,
        "styles.xml",
        "",
        r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
        xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" office:version="1.4"><office:styles>
        <style:style style:name="H" style:family="table-cell"><style:table-cell-properties style:cell-protect="hidden-and-protected"/></style:style>
        </office:styles></office:document-styles>"#,
    )?;
    let sheet = replace(
        &sheet,
        "content.xml",
        "<office:body>",
        r#"<office:automatic-styles xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0">
        <style:style style:name="C" style:family="table-cell" style:parent-style-name="H"/>
        <style:style style:name="P" style:family="table-cell"><style:table-cell-properties style:cell-protect="protected"/></style:style>
        <style:style style:name="F" style:family="table-cell"><style:table-cell-properties style:cell-protect="protected formula-hidden"/></style:style>
        </office:automatic-styles><office:body>"#,
    )?;
    let sheet = replace(
        &sheet,
        "content.xml",
        r#"<table:table table:name="Sheet1"><table:table-column table:number-columns-repeated="16384"/><table:table-row><table:table-cell/></table:table-row>"#,
        r#"<table:table table:name="Sheet1" table:protected="true" xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
        <table:table-column/><table:table-column table:default-cell-style-name="C"/>
        <table:table-column/><table:table-column table:default-cell-style-name="H"/>
        <table:table-row table:default-cell-style-name="P">
        <table:table-cell office:value-type="string" office:string-value="A"/>
        <table:table-cell office:value-type="string" office:string-value="B"/>
        <table:table-cell office:value-type="string" office:string-value="D"/>
        <table:table-cell office:value-type="string" office:string-value="E"/>
        </table:table-row>
        <table:table-row><table:table-cell table:number-columns-repeated="4" office:value-type="float" office:value="17"/></table:table-row>
        <table:table-row>
        <table:table-cell table:style-name="C" office:value-type="float" office:value="33000"/>
        <table:table-cell table:style-name="P" office:value-type="float" office:value="8000"/>
        <table:table-cell table:style-name="F" table:formula="of:=3*4000" office:value-type="float" office:value="12000"/>
        <table:table-cell table:formula="of:=1+2" office:value-type="float" office:value="3"/>
        </table:table-row>
        <table:table-row table:default-cell-style-name="C">
        <table:table-cell office:value-type="float" office:value="33000"/>
        <table:table-cell table:style-name="P" office:value-type="float" office:value="2"/>
        </table:table-row>"#,
    )?;
    let protected = MergeData::worksheet(&sheet, "Sheet1")?;
    assert_eq!(protected.headers(), &["A", "B", "D", "E"]);
    assert_eq!(protected.record_count(), 3);
    for (r, row) in [
        ["17", "", "17", ""],
        ["", "8000", "12000", ""],
        ["", "2", "", ""],
    ]
    .iter()
    .enumerate()
    {
        for (c, expected) in row.iter().enumerate() {
            assert_eq!(protected.value(r as u32 + 1, c)?, *expected);
        }
    }
    let visible = replace(
        &sheet,
        "content.xml",
        r#"table:protected="true""#,
        r#"table:protected="false""#,
    )?;
    let data = MergeData::worksheet(&visible, "Sheet1")?;
    assert_eq!(data.value(1, 1)?, "17");
    assert_eq!(data.value(2, 0)?, "33000");
    assert_eq!(data.value(2, 3)?, "3");
    assert_eq!(data.value(3, 0)?, "33000");
    Ok(())
}
