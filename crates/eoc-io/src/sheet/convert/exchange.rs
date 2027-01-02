use super::*;
use crate::{ConversionSubject, FileFormat, Input, OdfVersion, Package, odf};
use eoc_model::{Cell, CellKind, CellValue, EMU_PER_LOGICAL_PX, EMU_PER_PT, GridPanes};
use eoc_table::workbook::{
    add_sheet, define_name, move_sheet, rename_sheet, set_visibility, table,
};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

#[test]
fn odf_scalars_formula_results_and_covers_are_checked_after_reopening() -> Result<()> {
    let rows = r#"<table:table-row xmlns:q="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
        <table:table-cell office:value-type="float" office:value="3.0E0"/>
        <table:table-cell office:value-type="boolean" office:boolean-value="true"/>
        <table:table-cell table:formula="q:=SUM([.A1];2)" office:value-type="float" office:value="5"><text:p>5</text:p></table:table-cell>
        <table:table-cell office:value-type="string" office:string-value="=1+1"/>
        <table:table-cell office:value-type="float" office:value="17" table:number-columns-spanned="2" table:number-rows-spanned="2"/>
        <table:covered-table-cell/>
        </table:table-row>
        <table:table-row><table:table-cell table:number-columns-repeated="4"/>
        <table:covered-table-cell table:number-columns-repeated="2"/></table:table-row>"#;
    for version in VERSIONS {
        let mut input = odf::blank(DocumentApp::Table, version)?;
        let blank = "<table:table-row><table:table-cell/></table:table-row>";
        let content = input.text(odf::CONTENT)?;
        assert!(content.contains(blank));
        input.set(odf::CONTENT, content.replace(blank, rows))?;
        let (source, doc) = Package::open(&input.encode()?)?;
        let snapshot = doc.snapshot()?;
        for class in CLASSES {
            let target = FileFormat::Xlsx(class);
            let plan = source.plan_conversion(&snapshot, target)?;
            assert!(!plan.differences().iter().any(|d|matches!(&d.subject,
                ConversionSubject::Markup{name,..} if matches!(name.as_str(),"formula"|"value-type"|"covered-table-cell"|"number-columns-spanned"|"number-rows-spanned")
            )));
            let (out, book) = Package::open(&plan.encode_confirmed()?)?;
            assert_eq!(out.input(), Input::Document(target));
            let reopened = book.snapshot()?;
            let after = reopened.model();
            let id = after.order()[0];
            let grid = table(after, id)?;
            assert_eq!(grid.value(0, 0), CellValue::Number(3.0));
            assert_eq!(grid.value(0, 1), CellValue::Boolean(true));
            assert_eq!(grid.formula(0, 2), Some("=SUM(A1,2)"));
            assert_eq!(
                after.formula_cache(CellAddress {
                    table: id,
                    row: 0,
                    column: 2
                }),
                Some(&CalculatedValue::Number(5.0))
            );
            assert_eq!(grid.value(0, 3), CellValue::Text("=1+1".into()));
            assert_eq!(grid.value(0, 4), CellValue::Number(17.0));
            let merged = grid.cell(0, 4).unwrap();
            assert_eq!((merged.row_span, merged.column_span), (2, 2));
        }
    }
    Ok(())
}

#[test]
fn conversion_follows_new_and_renamed_tabs_and_per_sheet_names_after_a_move() -> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Ods(version))?;
        let blank = doc.snapshot()?;
        let first = blank.model().order()[0];
        let mut data = table(blank.model(), first)?.clone();
        data.set_value(0, 0, CellValue::Number(17.))?;
        data.set_value(2, 2, CellValue::Boolean(false))?;
        let grid = data.grid_mut();
        grid.rtl = true;
        grid.freeze(2, 1)?;
        grid.columns
            .set_size(1..3, Some(80 * EMU_PER_LOGICAL_PX as u64))?;
        grid.rows.set_size(2..4, Some(18 * EMU_PER_PT as u64))?;
        grid.rows.set_hidden(6..8, true)?;
        let current = doc.edit(blank.version(), |tx| {
            tx.replace(first, Object::Table(data.clone()))?;
            let second = add_sheet(tx, "B")?;
            rename_sheet(tx, first, "A' B")?;
            define_name(tx, None, "ABC", "='A'' B'!$A$1")?;
            define_name(tx, Some(second), "_A", "=17")?;
            move_sheet(tx, second, 0)?;
            set_visibility(tx, second, Visibility::Hidden)
        })?;
        for class in CLASSES {
            let bytes = package
                .plan_conversion(&current, FileFormat::Xlsx(class))?
                .encode_confirmed()?;
            let (_, reopened) = Package::open(&bytes)?;
            let snapshot = reopened.snapshot()?;
            let saved = snapshot.model();
            let ids = saved.order();
            assert_eq!(ids.len(), 2);
            assert_eq!(saved.sheet(ids[0]).unwrap().visibility, Visibility::Hidden);
            assert_eq!(saved.sheet(ids[0]).unwrap().name, "B");
            assert_eq!(saved.sheet(ids[1]).unwrap().name, "A' B");
            let sheet = table(saved, ids[1])?;
            assert_eq!(sheet.grid(), data.grid());
            assert_eq!(
                sheet.grid().unwrap().panes(),
                GridPanes::Frozen {
                    rows: 2,
                    columns: 1
                }
            );
            assert_eq!(sheet.value(2, 2), CellValue::Boolean(false));
            assert_eq!(
                saved.defined_name(None, "ABC").unwrap().formula,
                "='A'' B'!$A$1"
            );
            assert_eq!(
                saved.defined_name(Some(ids[0]), "_A").unwrap().formula,
                "=17"
            );
            assert!(saved.defined_name(Some(ids[1]), "_A").is_none());
        }
    }
    Ok(())
}

#[test]
fn inconsistent_display_text_cannot_turn_a_scalar_into_a_string_or_formula() -> Result<()> {
    let mut source = Model::default();
    let mut grid = Table::new(ROWS, COLUMNS)?;
    grid.set_typed(
        0,
        0,
        Cell {
            text: "1".into(),
            ..Cell::default()
        },
        CellValue::Number(17.),
    )?;
    grid.set_typed(
        0,
        1,
        Cell {
            text: "1".into(),
            ..Cell::default()
        },
        CellValue::Boolean(false),
    )?;
    grid.set_value(0, 2, CellValue::Text("=1".into()))?;
    let id = source.insert(Object::Table(grid.clone()))?;
    let sheets = [Sheet {
        name: "Data".into(),
        visibility: Visibility::Visible,
    }];
    for class in CLASSES {
        let out = build(&source, class, &sheets, false)?;
        let (_, doc) = Package::open(&out.encode()?)?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let saved = table(model, model.order()[0])?;
        assert_eq!(saved.value(0, 0), CellValue::Number(17.));
        assert_eq!(saved.value(0, 1), CellValue::Boolean(false));
        assert_eq!(saved.cell_kind(0, 2), CellKind::Text);
    }
    grid.set_typed(
        0,
        3,
        Cell {
            text: "1".into(),
            ..Cell::default()
        },
        CellValue::Formula("=1".into()),
    )?;
    source.replace(id, Object::Table(grid))?;
    assert_eq!(
        build(&source, Conformance::Strict, &sheets, false).err(),
        Some(Error::Unrepresentable)
    );
    Ok(())
}
