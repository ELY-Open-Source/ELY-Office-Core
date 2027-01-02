use super::*;
use crate::conversion::{Sheet, Visibility};
use crate::odf::{self, CONTENT};
use crate::{FileFormat, OdfVersion, Package};
use eoc_model::{CalculatedValue, Capability, CellKind, ModelError, Snapshot};
use eoc_table::edit;

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn table(snapshot: &Snapshot) -> Result<&Table> {
    let model = snapshot.model();
    let Object::Table(table) = model.object(model.order()[0])? else {
        return Err(Error::InvalidPackage);
    };
    Ok(table)
}

fn sample(rows: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Table, OdfVersion::V1_4)?;
    let sheet = format!(
        r#"<t:table xmlns:t="{TABLE}" xmlns:o="{OFFICE}" xmlns:p="{TEXT}" xmlns:u="urn:test"
        xmlns:q="urn:oasis:names:tc:opendocument:xmlns:of:1.2" t:name="Sheet1">
        <t:table-column t:number-columns-repeated="16384"/>{rows}</t:table>"#
    );
    let content = parts.text(CONTENT)?.replace(blank(), &sheet);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

#[test]
fn sparse_native_values_and_new_formulas_survive_every_profile() -> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Ods(version))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let mut grid = table(&before)?.clone();
        for (column, value) in [
            CellValue::Number(7.5),
            CellValue::Boolean(true),
            CellValue::Formula("=SUM(A1,B1)".into()),
            CellValue::Text("=A1*3".into()),
            CellValue::Text(String::new()),
            CellValue::Blank,
        ]
        .into_iter()
        .enumerate()
        {
            grid.set_value(0, column as u32, value)?;
        }
        grid.set_value(ROWS - 1, COLUMNS - 1, CellValue::Number(-2.5))?;
        let after = doc.edit(before.version(), |tx| tx.replace(id, Object::Table(grid)))?;
        let bytes = package.encode(&after)?;
        let (saved, doc) = Package::open(&bytes)?;
        let xml = saved.parts.text(CONTENT)?;
        assert!(xml.contains(r#"table:formula="of:=SUM([.A1];[.B1])""#));
        assert_eq!(xml.matches("table:formula=").count(), 1);
        assert!(xml.len() < 6000);
        let reopened = doc.snapshot()?;
        assert_eq!(table(&reopened)?, table(&after)?);
        assert_eq!(table(&reopened)?.allocated_blocks(), 2);
        let formula = CellAddress {
            table: reopened.model().order()[0],
            row: 0,
            column: 2,
        };
        assert_eq!(reopened.model().formula_cache(formula), None);
        assert_eq!(table(&reopened)?.cell_kind(0, 4), CellKind::Text);
        assert_eq!(table(&reopened)?.cell_kind(0, 5), CellKind::Blank);
    }
    Ok(())
}

#[test]
fn repeated_numbers_and_same_text_type_changes_preserve_siblings() -> Result<()> {
    let parts = sample(
        r#"<t:table-row>
        <t:table-cell t:number-columns-repeated="3" o:value-type="float" o:value="1"><p:p>1</p:p></t:table-cell>
        <t:table-cell u:key="3" o:value-type="boolean" o:boolean-value="1"/>
        <t:table-cell u:key="4" o:value-type="string"><p:p>00123</p:p></t:table-cell>
        <t:table-cell t:protect="true" o:value-type="float" o:value="4"/>
        </t:table-row>"#,
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let at = |column| CellAddress {
        table: id,
        row: 0,
        column,
    };
    assert_eq!(table(&before)?.value(0, 3), CellValue::Boolean(true));
    assert_eq!(table(&before)?.cell(0, 3).unwrap().text, "TRUE");
    let denied = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at(5), CellValue::Blank)
    });
    assert!(matches!(
        denied,
        Err(ModelError::Restricted {
            level: Capability::ReadOnly,
            ..
        })
    ));
    let after = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at(1), CellValue::Text("1".into()))?;
        edit::set_value(tx, at(3), CellValue::Number(1.0))?;
        edit::set_value(tx, at(4), CellValue::Boolean(false))
    })?;
    let (saved, opened) = Package::open(&package.encode(&after)?)?;
    let tree = opened.snapshot()?;
    let grid = table(&tree)?;
    assert_eq!(grid, table(&after)?);
    assert_eq!(grid.value(0, 0), CellValue::Number(1.0));
    assert_eq!(grid.value(0, 1), CellValue::Text("1".into()));
    assert_eq!(grid.value(0, 2), CellValue::Number(1.0));
    for attr in [r#"u:key="3""#, r#"u:key="4""#, r#"t:protect="true""#] {
        assert_eq!(saved.parts.text(CONTENT)?.matches(attr).count(), 1);
    }
    Ok(())
}

#[test]
fn merged_grid_remains_sparse_and_can_be_edited_then_split() -> Result<()> {
    let (package, doc) = Package::create(FileFormat::Ods(OdfVersion::V1_4))?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let range = eoc_model::CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: ROWS,
        column_count: COLUMNS,
    };
    let merged = doc.edit(before.version(), |tx| edit::merge(tx, range))?;
    let (package, doc) = Package::open(&package.encode(&merged)?)?;
    assert!(package.parts.text(CONTENT)?.len() < 3000);
    let before = doc.snapshot()?;
    let grid = table(&before)?;
    assert_eq!(grid, table(&merged)?);
    assert_eq!(grid.cells().count(), 1);
    assert!(!grid.is_anchor(ROWS - 1, COLUMNS - 1));
    let address = CellAddress {
        table: before.model().order()[0],
        row: 0,
        column: 0,
    };
    let edited = doc.edit(before.version(), |tx| {
        edit::set_value(tx, address, CellValue::Number(42.0))
    })?;
    let (package, doc) = Package::open(&package.encode(&edited)?)?;
    let before = doc.snapshot()?;
    assert_eq!(table(&before)?, table(&edited)?);
    let address = CellAddress {
        table: before.model().order()[0],
        row: 0,
        column: 0,
    };
    let split = doc.edit(before.version(), |tx| edit::split(tx, address))?;
    let (package, doc) = Package::open(&package.encode(&split)?)?;
    assert!(!package.parts.text(CONTENT)?.contains("covered-table-cell"));
    let after = doc.snapshot()?;
    assert_eq!(table(&after)?, table(&split)?);
    assert_eq!(table(&after)?.value(0, 0), CellValue::Number(42.0));
    Ok(())
}

fn checked_sum(snapshot: &Snapshot, result: f64, merged: bool) -> Result<CellAddress> {
    let anchor = CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column: 0,
    };
    let cells = table(snapshot)?;
    let span = if merged { 2 } else { 1 };
    let cell = cells.cell(0, 0).ok_or(Error::InvalidPackage)?;
    assert_eq!((cell.row_span, cell.column_span), (span, span));
    assert_eq!(cells.is_anchor(1, 1), !merged);
    assert_eq!(cells.formula(0, 0), Some("=SUM(C1,2)"));
    assert_eq!(cells.value(0, 2), CellValue::Number(result - 2.0));
    assert_eq!(cell.text, result.to_string());
    assert_eq!(
        snapshot.model().formula_cache(anchor),
        Some(&CalculatedValue::Number(result))
    );
    Ok(anchor)
}

#[test]
fn cached_formula_survives_merge_input_edit_recalculation_and_split() -> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Ods(version))?;
        let before = doc.snapshot()?;
        let anchor = CellAddress {
            table: before.model().order()[0],
            row: 0,
            column: 0,
        };
        let initial = doc.edit(before.version(), |tx| {
            edit::set_value(
                tx,
                CellAddress {
                    column: 2,
                    ..anchor
                },
                CellValue::Number(5.0),
            )?;
            edit::set_value(tx, anchor, CellValue::Formula("=SUM(C1,2)".into()))
        })?;
        let calculated = doc.publish_calculation(
            doc.begin_calculation(initial.version())?,
            [(anchor, CalculatedValue::Number(7.0))],
        )?;
        let (package, doc) = Package::open(&package.encode(&calculated)?)?;
        let before = doc.snapshot()?;
        let anchor = checked_sum(&before, 7.0, false)?;
        let span = eoc_model::CellRange {
            table: anchor.table,
            first_row: 0,
            first_column: 0,
            row_count: 2,
            column_count: 2,
        };
        let merged = doc.edit(before.version(), |tx| edit::merge(tx, span))?;
        checked_sum(&merged, 7.0, true)?;
        let (package, doc) = Package::open(&package.encode(&merged)?)?;
        let before = doc.snapshot()?;
        let anchor = checked_sum(&before, 7.0, true)?;
        let changed = doc.edit(before.version(), |tx| {
            edit::set_value(
                tx,
                CellAddress {
                    column: 2,
                    ..anchor
                },
                CellValue::Number(6.0),
            )
        })?;
        let calculated = doc.publish_calculation(
            doc.begin_calculation(changed.version())?,
            [(anchor, CalculatedValue::Number(8.0))],
        )?;
        let (package, doc) = Package::open(&package.encode(&calculated)?)?;
        let before = doc.snapshot()?;
        let anchor = checked_sum(&before, 8.0, true)?;
        let split = doc.edit(before.version(), |tx| edit::split(tx, anchor))?;
        checked_sum(&split, 8.0, false)?;
        let (saved, doc) = Package::open(&package.encode(&split)?)?;
        assert!(!saved.parts.text(CONTENT)?.contains("covered-table-cell"));
        checked_sum(&doc.snapshot()?, 8.0, false)?;
    }
    Ok(())
}

#[test]
fn changing_a_merged_formula_removes_the_old_result_and_retains_extension_data() -> Result<()> {
    let parts = sample(
        r#"<t:table-row>
        <t:table-cell t:formula="q:=1+1" t:number-columns-spanned="2" u:key="7"
        o:value-type="float" o:value="2"><p:p>2</p:p></t:table-cell>
        <t:covered-table-cell/></t:table-row>"#,
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let anchor = CellAddress {
        table: before.model().order()[0],
        row: 0,
        column: 0,
    };
    assert_eq!(
        before.model().formula_cache(anchor),
        Some(&CalculatedValue::Number(2.0))
    );
    let changed = doc.edit(before.version(), |tx| {
        edit::set_value(tx, anchor, CellValue::Formula("=1+2".into()))
    })?;
    let (saved, reopened) = Package::open(&package.encode(&changed)?)?;
    let after = reopened.snapshot()?;
    let address = CellAddress {
        table: after.model().order()[0],
        ..anchor
    };
    assert_eq!(after.model().formula_cache(address), None);
    assert_eq!(table(&after)?.formula(0, 0), Some("=1+2"));
    assert!(!table(&after)?.is_anchor(0, 1));
    let content = saved.parts.text(CONTENT)?;
    assert_eq!(content.matches(r#"u:key="7""#).count(), 1);
    assert!(!content.contains(r#"o:value="2""#));
    Ok(())
}

#[test]
fn ambiguous_matrix_and_incomplete_coverage_keep_formula_cells_protected() -> Result<()> {
    for (extra, covered) in [
        ("", ""),
        (
            r#"t:number-matrix-columns-spanned="2""#,
            "<t:covered-table-cell/>",
        ),
        (
            r#"o:value-type="percentage" o:value="0.5""#,
            "<t:covered-table-cell/>",
        ),
        (
            "",
            r#"<t:covered-table-cell><p:p>1</p:p></t:covered-table-cell>"#,
        ),
    ] {
        let parts = sample(&format!(
            r#"<t:table-row>
            <t:table-cell t:formula="q:=1/2" t:number-columns-spanned="2" {extra}/>
            {covered}</t:table-row>"#
        ))?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let anchor = CellAddress {
            table: before.model().order()[0],
            row: 0,
            column: 0,
        };
        assert_eq!(before.model().formula_cache(anchor), None);
        let denied = doc.edit(before.version(), |tx| {
            edit::set_value(tx, anchor, CellValue::Blank)
        });
        assert!(matches!(denied, Err(ModelError::Restricted { .. })));
        assert_eq!(doc.snapshot()?.version(), before.version());
    }
    Ok(())
}

/// Other programs write the word of their language, and some write none.
#[test]
fn logical_cells_hold_the_words_excel_shows_whatever_the_file_displays() -> Result<()> {
    let parts = sample(
        r#"<t:table-row>
        <t:table-cell o:value-type="boolean" o:boolean-value="true"><p:p>WAHR</p:p></t:table-cell>
        <t:table-cell o:value-type="boolean" o:boolean-value="false"/>
        <t:table-cell o:value-type="boolean" o:boolean-value="0"/>
        <t:table-cell o:value-type="string"><p:p>true</p:p></t:table-cell>
        </t:table-row>"#,
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let text = |snapshot: &eoc_model::Snapshot, column| {
        Ok::<_, Error>(table(snapshot)?.cell(0, column).unwrap().text.clone())
    };
    for (column, expected) in ["TRUE", "FALSE", "FALSE", "true"].into_iter().enumerate() {
        assert_eq!(text(&before, column as u32)?, expected);
    }
    let at = CellAddress {
        table: before.model().order()[0],
        row: 0,
        column: 1,
    };
    let after = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at, CellValue::Boolean(true))
    })?;
    let (saved, doc) = Package::open(&package.encode(&after)?)?;
    let content = saved.parts.text("content.xml")?;
    assert!(
        content.contains(r#"o:boolean-value="true"><p:p>WAHR"#),
        "{content}"
    );
    let reopened = doc.snapshot()?;
    assert_eq!(table(&reopened)?, table(&after)?);
    assert_eq!(table(&reopened)?.value(0, 1), CellValue::Boolean(true));
    assert_eq!(text(&reopened, 1)?, "TRUE");
    Ok(())
}

#[test]
fn conversion_keeps_scalars_and_formula_caches_distinct() -> Result<()> {
    let parts = sample(
        r#"<t:table-row>
        <t:table-cell o:value-type="float" o:value="3.0E0"/>
        <t:table-cell o:value-type="boolean" o:boolean-value="false"/>
        <t:table-cell t:formula="q:=SUM([.A1];2)" o:value-type="float" o:value="5"/>
        <t:table-cell o:value-type="string" o:string-value="=1+2"/>
        </t:table-row>"#,
    )?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let tabs = [Sheet {
        name: "Sheet1".into(),
        visibility: Visibility::Visible,
    }];
    for version in VERSIONS {
        let converted = convert::build(before.model(), version, &tabs)?;
        let (_, doc) = Package::open(&converted.encode()?)?;
        let after = doc.snapshot()?;
        assert_eq!(table(&after)?, table(&before)?);
        assert_eq!(table(&after)?.formula(0, 2), Some("=SUM(A1,2)"));
        assert_eq!(table(&after)?.value(0, 3), CellValue::Text("=1+2".into()));
        let address = CellAddress {
            table: after.model().order()[0],
            row: 0,
            column: 2,
        };
        assert_eq!(
            after.model().formula_cache(address),
            Some(&CalculatedValue::Number(5.0))
        );
    }
    let merge = merge_table(&parts, 0)?;
    assert_eq!(
        merge.cell(0, 1).unwrap().text,
        crate::merge::boolean("false")?
    );
    assert_eq!(merge.value(0, 2), CellValue::Text("5".into()));
    Ok(())
}

#[test]
fn scalar_errors_require_odf_14_and_do_not_turn_strings_into_errors() -> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Ods(version))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let mut grid = table(&before)?.clone();
        grid.set_value(0, 0, CellValue::Error("#N/A".into()))?;
        grid.set_value(0, 1, CellValue::Text("#N/A".into()))?;
        let after = doc.edit(before.version(), |tx| tx.replace(id, Object::Table(grid)))?;
        if version.as_str() == "1.4" {
            let (_, doc) = Package::open(&package.encode(&after)?)?;
            assert_eq!(table(&doc.snapshot()?)?, table(&after)?);
        } else {
            assert_eq!(package.encode(&after), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}
