use eoc_model::Cell;

use super::*;
use crate::{Conformance, OdfVersion, Parts};

fn check(model: &Model, parts: Parts, result: Result<()>) -> Result<()> {
    let (package, document) = Package::open(&parts.encode()?)?;
    let current = document.snapshot()?;
    assert_eq!(verify(model, current.model(), &package), result);
    Ok(())
}

fn workbook(class: Conformance, data: &str, merges: &str) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Table, class)?;
    parts.set(
        "xl/worksheets/sheet1.xml",
        format!(
            r#"<worksheet xmlns="{}"><sheetData>{data}</sheetData>{merges}</worksheet>"#,
            class.sheet()
        ),
    )?;
    Ok(parts)
}

fn spreadsheet(tables: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Table, OdfVersion::V1_3)?;
    parts.set(
        odf::CONTENT,
        format!(
            r#"<o:document-content xmlns:o="{}" xmlns:t="{TABLE}" o:version="1.3">
            <o:body><o:spreadsheet>{tables}</o:spreadsheet></o:body></o:document-content>"#,
            odf::OFFICE
        ),
    )?;
    Ok(parts)
}

fn merged(row_span: u32, column_span: u32) -> Cell {
    Cell {
        row_span,
        column_span,
        ..Cell::default()
    }
}

#[test]
fn array_verification_rejects_an_altered_member_cache_and_a_lost_or_resized_region() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let array =
            r#"<row><c><f t="array" ref="A1:B1">{1,2}</f><v>1</v></c><c><v>2</v></c></row>"#;
        let (_, doc) = Package::open(&workbook(class, array, "")?.encode()?)?;
        let source = doc.snapshot()?;
        check(source.model(), workbook(class, array, "")?, Ok(()))?;
        for altered in [
            array.replace("<v>2</v>", "<v>3</v>"),
            array.replace("<v>2</v>", ""),
            array.replace("A1:B1", "A1:C1"),
            array.replace(r#" t="array" ref="A1:B1""#, ""),
        ] {
            check(
                source.model(),
                workbook(class, &altered, "")?,
                Err(Error::Unrepresentable),
            )?;
        }
    }
    Ok(())
}

#[test]
fn sparse_values_ignore_empty_cells_and_preserve_whitespace_and_coordinates() -> Result<()> {
    let mut table = Table::new(2, 2)?;
    table.set(0, 0, Cell::default())?;
    table.set(
        1,
        1,
        Cell {
            text: " x ".into(),
            ..Cell::default()
        },
    )?;
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    let row = r#"<row r="2"><c r="B2" t="inlineStr"><is><t xml:space="preserve"> x </t></is></c><c/></row>"#;
    for class in [Conformance::Strict, Conformance::Transitional] {
        check(&model, workbook(class, row, "")?, Ok(()))?;
        for bad in [
            String::new(),
            row.replace(" x ", "x"),
            row.replace("B2", "C2"),
            row.replace("<c/>", "<c><v>0</v></c>"),
        ] {
            check(
                &model,
                workbook(class, &bad, "")?,
                Err(Error::Unrepresentable),
            )?;
        }
    }
    Ok(())
}

#[test]
fn xlsx_merge_references_match_each_anchor_once_even_when_empty() -> Result<()> {
    let mut table = Table::new(12, 30)?;
    table.set(0, 2, merged(3, 1))?;
    table.set(9, 26, merged(2, 3))?;
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    let list = r#"<mergeCells count="2"><mergeCell ref="AA10:AC11"/><mergeCell ref="C1:C3"/></mergeCells>"#;
    let open = |xml: &str| workbook(Conformance::Strict, "", xml);
    check(&model, open(list)?, Ok(()))?;
    let duplicate = open(&list.replace("C1:C3", "AA10:AC11"))?;
    assert!(matches!(
        Package::open(&duplicate.encode()?),
        Err(Error::InvalidXml)
    ));
    let (mut package, document) = Package::open(&open(list)?.encode()?)?;
    package.parts = duplicate;
    assert_eq!(
        verify(&model, document.snapshot()?.model(), &package),
        Err(Error::Unrepresentable)
    );
    for bad in [
        String::new(),
        list.replace("C1:C3", "C1:C2"),
        list.replace("AA10:AC11", "AB10:AD11"),
        list.replace(r#"count="2""#, r#"count="3""#),
        list.replace(r#"<mergeCell ref="C1:C3"/>"#, ""),
    ] {
        check(&model, open(&bad)?, Err(Error::Unrepresentable))?;
    }
    Ok(())
}

#[test]
fn ods_merges_are_per_sheet_and_follow_repeated_gaps() -> Result<()> {
    let mut model = Model::default();
    for column in [2, 4] {
        let mut table = Table::new(6, 8)?;
        table.set(4, column, merged(1, 3))?;
        model.insert(Object::Table(table))?;
    }
    let tab = |name: &str, gap: u32| {
        format!(
            r#"<t:table t:name="{name}">
            <t:table-row t:number-rows-repeated="4"><t:table-cell/></t:table-row>
            <t:table-row><t:table-cell t:number-columns-repeated="{gap}"/>
            <t:table-cell t:number-columns-spanned="3"/>
            <t:covered-table-cell t:number-columns-repeated="2"/></t:table-row></t:table>"#
        )
    };
    let good = tab("A", 2) + &tab("B", 4);
    check(&model, spreadsheet(&good)?, Ok(()))?;
    for bad in [
        tab("A", 4) + &tab("B", 2),
        tab("A", 2),
        good.replace("number-columns-spanned", "number-matrix-columns-spanned"),
        good.replace(
            r#"number-columns-spanned="3""#,
            r#"number-columns-spanned="2""#,
        ),
        good.replace(
            "<t:covered-table-cell ",
            r#"<t:covered-table-cell o:string-value="x" "#,
        ),
        good.replace("<t:covered-table-cell ", "<t:table-cell "),
    ] {
        check(&model, spreadsheet(&bad)?, Err(Error::Unrepresentable))?;
    }
    Ok(())
}

#[test]
fn repeated_ods_anchors_must_match_distinct_merges_even_with_identical_coverage() -> Result<()> {
    let mut model = Model::default();
    let mut table = Table::new(2, 2)?;
    table.set(0, 0, merged(2, 1))?;
    table.set(0, 1, merged(2, 1))?;
    model.insert(Object::Table(table))?;
    let tab = r#"<t:table t:name="A"><t:table-row>
        <t:table-cell t:number-rows-spanned="2" t:number-columns-repeated="2"/>
        </t:table-row><t:table-row><t:covered-table-cell t:number-columns-repeated="2"/>
        </t:table-row></t:table>"#;
    check(&model, spreadsheet(tab)?, Ok(()))?;
    let missing = tab.replacen(r#"t:number-columns-repeated="2"/>"#, "/>", 1);
    check(&model, spreadsheet(&missing)?, Err(Error::Unrepresentable))?;
    let overlap = tab.replace(
        r#"t:number-rows-spanned="2""#,
        r#"t:number-rows-spanned="2" t:number-columns-spanned="2""#,
    );
    check(&model, spreadsheet(&overlap)?, Err(Error::Unrepresentable))
}

#[test]
fn ods_checks_repeated_coverage_of_a_full_grid_without_unfolding_it() -> Result<()> {
    let mut table = Table::new(1_048_576, 16_384)?;
    table.set(0, 0, merged(table.rows(), table.columns()))?;
    let mut model = Model::default();
    model.insert(Object::Table(table))?;
    let tab = r#"<t:table t:name="A"><t:table-row>
        <t:table-cell t:number-rows-spanned="1048576" t:number-columns-spanned="16384"/>
        <t:covered-table-cell t:number-columns-repeated="16383"/></t:table-row>
        <t:table-row t:number-rows-repeated="1048575">
        <t:covered-table-cell t:number-columns-repeated="16384"/></t:table-row></t:table>"#;
    check(&model, spreadsheet(tab)?, Ok(()))?;
    for bad in [
        tab.replace("1048575", "1048574"),
        tab.replace("16383", "16382"),
    ] {
        check(&model, spreadsheet(&bad)?, Err(Error::Unrepresentable))?;
    }
    Ok(())
}

#[test]
fn note_verification_rejects_a_missing_extra_moved_or_altered_native_record() -> Result<()> {
    let note = format!(
        r#"<o:annotation o:display="true" xmlns:d="{}" xmlns:p="{}"><d:creator>EOC</d:creator><d:date>1970-01-01T00:00:01.123Z</d:date><p:p>A</p:p></o:annotation>"#,
        odf::sheet::notes::DC,
        odf::TEXT
    );
    let tab = |name: &str, body: &str| {
        format!(
            r#"<t:table t:name="{name}"><t:table-row><t:table-cell>{body}</t:table-cell></t:table-row></t:table>"#
        )
    };
    let original = tab("A", &note) + &tab("B", "");
    let (_, document) = Package::open(&spreadsheet(&original)?.encode()?)?;
    let state = document.snapshot()?;
    let expected = state.model();
    let address = CellAddress {
        table: expected.order()[0],
        row: 0,
        column: 0,
    };
    let id = expected.cell_comment(address).unwrap();
    assert_eq!(expected.cell_note_visible(id)?, Some(true));
    assert_eq!(expected.comment(id)?.created_unix_ms, 1123);
    check(expected, spreadsheet(&original)?, Ok(()))?;
    for changed in [
        original.replace(&note, ""),
        tab("A", &note) + &tab("B", &note),
        tab("A", "") + &tab("B", &note),
        original.replacen("<t:table-cell>", "<t:table-cell/><t:table-cell>", 1),
        original.replacen("<t:table-row>", "<t:table-row><t:table-cell/></t:table-row><t:table-row>", 1),
        original.replace("EOC", "B"),
        original.replace(".123Z", ".124Z"),
        original.replace("true", "false"),
        original.replace("<p:p>A", "<p:p>B"),
        original.replace(r#"o:display="true""#, r#"xmlns:l="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0" l:resolved="false""#),
    ] {
        check(expected, spreadsheet(&changed)?, Err(Error::Unrepresentable))?;
    }
    Ok(())
}
