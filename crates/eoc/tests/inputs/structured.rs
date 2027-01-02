use super::*;
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, StructuredTable, TableTotal,
    TotalFunction, Transaction,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{self, Axis, Resize},
    eval::Context,
    structured as tables, workbook,
};
use std::collections::BTreeMap;

const TABLE_PART: &str = "xl/tables/table1.xml";
const SHEET_PART: &str = "xl/worksheets/sheet1.xml";
const SHEET_RELS: &str = "xl/worksheets/_rels/sheet1.xml.rels";
const COLUMN_FORMULA: &str = "=[[#This Row],[Qty]]*[[#This Row],[Price]]";

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn recalculate(doc: &Document, state: &Snapshot) -> Snapshot {
    let report = Calculator::default()
        .calculate(
            doc,
            state.version(),
            Command::Full,
            Context {
                now: 45_123.75,
                seed: 31,
                cell_limit: 512,
            },
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report.snapshot
}

pub(super) fn sample(class: Conformance) -> Result<(Vec<u8>, StructuredTable)> {
    let mut session = Session::default();
    let id = session.create(Xlsx(class))?;
    let doc = session.document(id)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let edited = doc.edit(initial.version(), |tx| {
        let range = CellRange {
            table: sheet,
            first_row: 1,
            first_column: 1,
            row_count: 3,
            column_count: 3,
        };
        for (i, name) in ["Qty", "Price", "Amount"].into_iter().enumerate() {
            edit::set_value(tx, at(sheet, 1, 1 + i as u32), CellValue::Text(name.into()))?;
        }
        for (row, qty, price) in [(2, 2., 5.), (3, 3., 7.)] {
            edit::set_value(tx, at(sheet, row, 1), CellValue::Number(qty))?;
            edit::set_value(tx, at(sheet, row, 2), CellValue::Number(price))?;
        }
        let table = tables::create(tx, range, "Sales")?;
        tables::set_calculated(tx, sheet, table, 3, Some(COLUMN_FORMULA.into()))?;
        tables::set_total(tx, sheet, table, 1, TableTotal::Label("Qty".into()))?;
        tables::set_total(
            tx,
            sheet,
            table,
            2,
            TableTotal::Formula("=AVERAGE([Price])".into()),
        )?;
        tables::set_total(
            tx,
            sheet,
            table,
            3,
            TableTotal::Function(TotalFunction::Sum),
        )?;
        edit::set_value(
            tx,
            at(sheet, 0, 7),
            CellValue::Formula("=SUM(Sales[Amount])".into()),
        )
    })?;
    let snapshot = recalculate(doc, &edited);
    let table = snapshot
        .model()
        .structured_table("Sales")
        .unwrap()
        .1
        .clone();
    assert_eq!(
        snapshot.confirmed_result(at(sheet, 4, 3)),
        Some(&CalculatedValue::Number(31.))
    );
    Ok((session.encode(&snapshot, SaveTarget::NewFile)?, table))
}

pub(super) fn check_package(
    bytes: &[u8],
    class: Conformance,
    expected: &StructuredTable,
) -> Result<()> {
    let (ns, rel) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/spreadsheetml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    };
    let worksheet = part(bytes, SHEET_PART)?;
    let tree = roxmltree::Document::parse(&worksheet).unwrap();
    let list = tree
        .descendants()
        .find(|n| n.has_tag_name((ns, "tableParts")))
        .unwrap();
    assert_eq!(list.attribute("count"), Some("1"));
    let link = list
        .children()
        .find(|n| n.has_tag_name((ns, "tablePart")))
        .unwrap();
    let rid = link.attribute((rel, "id")).unwrap();
    let links = part(bytes, SHEET_RELS)?;
    let links = roxmltree::Document::parse(&links).unwrap();
    let entry = links
        .descendants()
        .find(|n| n.attribute("Id") == Some(rid))
        .unwrap();
    assert_eq!(
        entry.attribute("Type"),
        Some(format!("{rel}/table").as_str())
    );
    assert_eq!(entry.attribute("Target"), Some("/xl/tables/table1.xml"));
    let types = part(bytes, "[Content_Types].xml")?;
    let types = roxmltree::Document::parse(&types).unwrap();
    let override_node = types
        .descendants()
        .find(|n| n.attribute("PartName") == Some("/xl/tables/table1.xml"))
        .unwrap();
    assert_eq!(
        override_node.attribute("ContentType"),
        Some("application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml")
    );
    let source = part(bytes, TABLE_PART)?;
    let table = roxmltree::Document::parse(&source).unwrap();
    let root = table.root_element();
    assert!(root.has_tag_name((ns, "table")));
    assert_eq!(root.attribute("id"), Some(expected.id.to_string().as_str()));
    assert_eq!(root.attribute("ref"), Some("B2:D5"));
    assert_eq!(root.attribute("totalsRowCount"), Some("1"));
    let filter = root
        .children()
        .find(|n| n.has_tag_name((ns, "autoFilter")))
        .unwrap();
    assert_eq!(filter.attribute("ref"), Some("B2:D4"));
    let columns = root
        .descendants()
        .filter(|n| n.has_tag_name((ns, "tableColumn")))
        .collect::<Vec<_>>();
    assert_eq!(columns.len(), 3);
    assert_eq!(columns[0].attribute("totalsRowLabel"), Some("Qty"));
    assert_eq!(columns[1].attribute("totalsRowFunction"), Some("custom"));
    assert_eq!(
        columns[1]
            .children()
            .find(|n| n.has_tag_name((ns, "totalsRowFormula")))
            .unwrap()
            .text(),
        Some("AVERAGE([Price])")
    );
    assert_eq!(columns[2].attribute("totalsRowFunction"), Some("sum"));
    assert_eq!(
        columns[2]
            .children()
            .find(|n| n.has_tag_name((ns, "calculatedColumnFormula")))
            .unwrap()
            .text(),
        Some(&COLUMN_FORMULA[1..])
    );
    Ok(())
}

#[test]
fn native_tables_share_the_cells_and_rebuild_their_totals_after_expansion_and_undo() -> Result<()> {
    for class in [Strict, Transitional] {
        let (bytes, expected) = sample(class)?;
        check_package(&bytes, class, &expected)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let old = doc.snapshot()?;
        let (sheet, loaded) = old.model().structured_table("Sales").unwrap();
        assert_eq!(loaded, &expected);
        assert_eq!(
            old.model().formula_cache(at(sheet, 4, 3)),
            Some(&CalculatedValue::Number(31.))
        );
        assert_eq!(
            old.model().formula_cache(at(sheet, 4, 2)),
            Some(&CalculatedValue::Number(6.))
        );
        assert!(old.confirmed_result(at(sheet, 4, 3)).is_none());
        let updated = doc.edit(old.version(), |tx| {
            tables::set_totals(tx, sheet, expected.id, false)?;
            edit::set_value(tx, at(sheet, 4, 1), CellValue::Number(4.))?;
            edit::set_value(tx, at(sheet, 4, 2), CellValue::Number(9.))?;
            tables::set_totals(tx, sheet, expected.id, true)?;
            tables::rename(tx, sheet, expected.id, "SalesNew")
        })?;
        let ready = recalculate(doc, &updated);
        for cell in [at(sheet, 5, 3), at(sheet, 0, 7)] {
            assert_eq!(
                ready.confirmed_result(cell),
                Some(&CalculatedValue::Number(67.))
            );
        }
        let undo = doc.undo(ready.version())?;
        assert_eq!(undo.model().structured_table("Sales").unwrap().1, &expected);
        let restored = session.encode(&undo, SaveTarget::NewFile)?;
        assert_eq!(part(&restored, TABLE_PART)?, part(&bytes, TABLE_PART)?);
        let redo = doc.redo(undo.version())?;
        let saved = session.encode(&recalculate(doc, &redo), SaveTarget::NewFile)?;
        session.close(id)?;
        let id = session.open_bytes(&saved)?;
        let reopened = session.document(id)?.snapshot()?;
        let (sheet, t) = reopened.model().structured_table("SalesNew").unwrap();
        assert_eq!(t.id, expected.id);
        assert_eq!(t.rows, 1..6);
        assert_eq!(t.columns, expected.columns);
        let grid = workbook::table(reopened.model(), sheet)?;
        assert_eq!(grid.formula(4, 3), Some(COLUMN_FORMULA));
        assert_eq!(grid.formula(5, 3), Some("=SUBTOTAL(109,[Amount])"));
        assert_eq!(grid.formula(0, 7), Some("=SUM(SalesNew[Amount])"));
        assert_eq!(
            reopened.model().formula_cache(at(sheet, 5, 3)),
            Some(&CalculatedValue::Number(67.))
        );
    }
    Ok(())
}

#[test]
fn table_and_column_extensions_are_bound_to_their_original_ids_when_a_column_is_inserted()
-> Result<()> {
    const EXTRA: &str =
        r#"<extLst><ext uri="urn:eoc:17"><t:v xmlns:t="urn:eoc" i="9"/></ext></extLst>"#;
    const STYLE: &str =
        r#"<tableStyleInfo name="TableStyleMedium2" showFirstColumn="1" showRowStripes="1"/>"#;
    for class in [Strict, Transitional] {
        let (bytes, expected) = sample(class)?;
        let custom = part(&bytes, TABLE_PART)?
            .replacen("<table ", r#"<table xmlns:t="urn:eoc" t:k="11" "#, 1)
            .replace(r#"name="Price""#, r#"name="Price" t:k="12""#)
            .replace(
                "</totalsRowFormula>",
                &format!("</totalsRowFormula>{EXTRA}"),
            )
            .replace("</table>", &format!("{STYLE}{EXTRA}</table>"));
        let original = with_parts(&bytes, &[(TABLE_PART, custom.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&original)?;
        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        let (sheet, t) = loaded.model().structured_table("Sales").unwrap();
        assert_eq!(t.id, expected.id);
        assert!(t.appearance.as_ref().unwrap().show_first_column);
        let values = doc.edit(loaded.version(), |tx| {
            edit::set_value(tx, at(sheet, 2, 1), CellValue::Number(3.))
        })?;
        let bytes = session.encode(&values, SaveTarget::NewFile)?;
        assert_eq!(part(&bytes, TABLE_PART)?, custom);
        let changed = doc.edit(values.version(), |tx| {
            edit::resize(tx, sheet, Axis::Columns, 2, 1, Resize::Insert)?;
            tables::rename_column(tx, sheet, t.id, 2, "Price & Qty")?;
            tables::set_calculated(tx, sheet, t.id, 4, Some("=[@Qty]+1".into()))
        })?;
        let ready = recalculate(doc, &changed);
        assert_eq!(
            ready.confirmed_result(at(sheet, 4, 4)),
            Some(&CalculatedValue::Number(36.))
        );
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        let updated = part(&bytes, TABLE_PART)?;
        assert_eq!(updated.matches(EXTRA).count(), 2);
        assert!(updated.contains(STYLE));
        let tree = roxmltree::Document::parse(&updated).unwrap();
        let root = tree.root_element();
        assert_eq!(root.attribute(("urn:eoc", "k")), Some("11"));
        assert_eq!(root.attribute("ref"), Some("B2:E5"));
        let column = root
            .descendants()
            .find(|n| n.has_tag_name("tableColumn") && n.attribute("id") == Some("2"))
            .unwrap();
        assert_eq!(column.attribute(("urn:eoc", "k")), Some("12"));
        assert_eq!(column.attribute("name"), Some("Price & Qty"));
        assert!(column.children().any(|n| n.has_tag_name("extLst")));
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        let (sheet, table) = reopened.model().structured_table("Sales").unwrap();
        assert_eq!(
            table.columns.iter().map(|c| c.id).collect::<Vec<_>>(),
            [1, 4, 2, 3]
        );
        assert_eq!(table.appearance, t.appearance);
        assert_eq!(
            table.columns[2].total,
            TableTotal::Formula("=AVERAGE([Price & Qty])".into())
        );
        let deleted = doc.edit(reopened.version(), |tx| tables::remove(tx, sheet, table.id))?;
        assert!(matches!(
            session.encode(&deleted, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        ));
    }
    Ok(())
}

#[test]
fn converting_to_a_plain_range_detaches_the_relationship_without_losing_data_or_formulas()
-> Result<()> {
    for class in [Strict, Transitional] {
        let (bytes, expected) = sample(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let state = doc.snapshot()?;
        let sheet = state.model().order()[0];
        let next = doc.edit(state.version(), |tx| tables::remove(tx, sheet, expected.id))?;
        let output = session.encode(&recalculate(doc, &next), SaveTarget::NewFile)?;
        assert!(!part(&output, SHEET_PART)?.contains("tableParts"));
        assert!(!part(&output, "[Content_Types].xml")?.contains(TABLE_PART));
        let files = ZipArchive::new(Cursor::new(&output))?;
        assert!(!files.file_names().any(|s| s.unwrap() == TABLE_PART));
        if files.file_names().any(|s| s.unwrap() == SHEET_RELS) {
            assert!(!part(&output, SHEET_RELS)?.contains("/table\""));
        }
        let (_, doc) = Package::open(&output)?;
        let snapshot = doc.snapshot()?;
        let sheet = snapshot.model().order()[0];
        let grid = workbook::table(snapshot.model(), sheet)?;
        assert!(grid.structured_tables().is_empty());
        assert_eq!(grid.value(3, 2), CellValue::Number(7.));
        assert_eq!(grid.formula(2, 3), Some("=$B$3*$C$3"));
        assert_eq!(grid.formula(4, 3), Some("=SUBTOTAL(109,$D$3:$D$4)"));
        assert_eq!(
            snapshot.model().formula_cache(at(sheet, 4, 3)),
            Some(&CalculatedValue::Number(31.))
        );
    }
    Ok(())
}

#[test]
fn invalid_table_part_references_and_inconsistent_definitions_cannot_become_editable() -> Result<()>
{
    for class in [Strict, Transitional] {
        let (bytes, _) = sample(class)?;
        let source = part(&bytes, TABLE_PART)?;
        let worksheet = part(&bytes, SHEET_PART)?;
        for (path, bad) in [
            (TABLE_PART, source.replace(r#"count="3""#, r#"count="2""#)),
            (
                TABLE_PART,
                source.replace(r#"id="2" name="Price""#, r#"id="1" name="Price""#),
            ),
            (
                TABLE_PART,
                source.replace(r#"name="Price""#, r#"name="Qty""#),
            ),
            (
                TABLE_PART,
                source.replace(r#"ref="B2:D4""#, r#"ref="B2:D5""#),
            ),
            (
                TABLE_PART,
                source.replace(
                    "<calculatedColumnFormula ",
                    r#"<calculatedColumnFormula array="2" "#,
                ),
            ),
            (
                SHEET_PART,
                worksheet.replacen(r#"r:id="rId"#, r#"r:id="rId0"#, 1),
            ),
        ] {
            assert_ne!(bad, part(&bytes, path)?);
            let invalid = with_parts(&bytes, &[(path, bad.as_bytes())])?;
            assert!(Package::open(&invalid).is_err());
        }
    }
    Ok(())
}

fn region(first: CellAddress, row_count: u32, column_count: u32) -> CellRange {
    CellRange {
        table: first.table,
        first_row: first.row,
        first_column: first.column,
        row_count,
        column_count,
    }
}

fn verify_exceptions(snapshot: &Snapshot, expected: &StructuredTable) -> Result<()> {
    let (sheet, t) = snapshot.model().structured_table("Sales").unwrap();
    assert_eq!(t.id, expected.id);
    assert_eq!(t.columns, expected.columns);
    assert!(!t.totals);
    assert_eq!(t.rows, 1..6);
    let grid = workbook::table(snapshot.model(), sheet)?;
    assert_eq!(grid.formula(2, 3), Some(COLUMN_FORMULA));
    assert_eq!(grid.value(3, 3), CellValue::Number(42.));
    assert_eq!(grid.formula(4, 3), Some("=B5*C5"));
    assert_eq!(grid.number_format(4, 3), Some("0.00"));
    assert_eq!(grid.value(5, 1), CellValue::Text("7".into()));
    assert_eq!(grid.value(5, 2), CellValue::Text("8".into()));
    assert_eq!(grid.formula(5, 3), Some(COLUMN_FORMULA));
    assert_eq!(grid.value(6, 3), CellValue::Blank);
    assert_eq!(grid.formula(3, 11), Some("=J4+K4"));
    assert_eq!(grid.value(3, 12), CellValue::Text("7,8".into()));
    Ok(())
}

#[test]
fn batch_paste_split_deduplicate_and_replace_preserve_calculated_column_exceptions() -> Result<()> {
    use eoc::table::organize::{
        Find, Paste, PasteOptions, SearchIn, SplitOptions, paste_special, remove_duplicates,
        replace_all, split_columns,
    };
    for class in [Strict, Transitional] {
        let (bytes, expected) = sample(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let opened = doc.snapshot()?;
        let sheet = opened.model().order()[0];
        let source = doc.edit(opened.version(), |tx| {
            tables::set_totals(tx, sheet, expected.id, false)?;
            for (row, q, p) in [(2, 2., 5.), (3, 4., 9.)] {
                edit::set_value(tx, at(sheet, row, 9), CellValue::Number(q))?;
                edit::set_value(tx, at(sheet, row, 10), CellValue::Number(p))?;
            }
            edit::set_value(tx, at(sheet, 3, 11), CellValue::Formula("=J4+K4".into()))?;
            edit::set_number_format(tx, at(sheet, 3, 11), Some("0.00".into()))?;
            edit::set_value(tx, at(sheet, 2, 12), CellValue::Formula("=6*7".into()))?;
            edit::set_value(tx, at(sheet, 3, 12), CellValue::Text("7,8".into()))
        })?;
        let calculated = recalculate(doc, &source);
        let values = PasteOptions {
            paste: Paste::Values,
            transpose: false,
            skip_blanks: true,
        };
        let exception = paste_special(
            doc,
            &calculated,
            region(at(sheet, 2, 12), 1, 1),
            at(sheet, 3, 3),
            values,
            1,
        )?;
        let options = PasteOptions {
            paste: Paste::FormulasAndNumberFormats,
            ..values
        };
        let expanded = paste_special(
            doc,
            &exception,
            region(at(sheet, 2, 9), 2, 3),
            at(sheet, 4, 1),
            options,
            6,
        )?;
        assert_eq!(
            expanded.model().structured_table("Sales").unwrap().1.rows,
            1..6
        );
        let grid = workbook::table(expanded.model(), sheet)?;
        assert_eq!(grid.formula(4, 3), Some(COLUMN_FORMULA));
        assert_eq!(grid.formula(5, 3), Some("=B6+C6"));
        assert_eq!(grid.number_format(5, 3), Some("0.00"));
        let undo = doc.undo(expanded.version())?;
        assert_eq!(
            workbook::table(undo.model(), sheet)?,
            workbook::table(exception.model(), sheet)?
        );
        let redo = doc.redo(undo.version())?;
        let delimiter = SplitOptions {
            delimiter: ',',
            quote: Some('"'),
            overwrite: false,
        };
        let split = split_columns(
            doc,
            &redo,
            region(at(sheet, 3, 12), 1, 1),
            at(sheet, 6, 1),
            delimiter,
            2,
        )?;
        let t = split.model().structured_table("Sales").unwrap().1;
        assert_eq!(t.rows, 1..7);
        assert_eq!(t.columns, expected.columns);
        assert_eq!(
            workbook::table(split.model(), sheet)?.formula(6, 3),
            Some(COLUMN_FORMULA)
        );
        let (distinct, n) = remove_duplicates(doc, &split, t.range(sheet), &[1, 2], true, 18)?;
        assert_eq!(n, 1);
        assert_eq!(
            distinct.model().structured_table("Sales").unwrap().1.rows,
            1..6
        );
        assert_eq!(
            workbook::table(distinct.model(), sheet)?.formula(4, 3),
            Some("=B5+C5")
        );
        let undo = doc.undo(distinct.version())?;
        assert_eq!(
            workbook::table(undo.model(), sheet)?,
            workbook::table(split.model(), sheet)?
        );
        let redo = doc.redo(undo.version())?;
        let query = Find {
            text: "+",
            search_in: SearchIn::Formulas,
            whole_cell: false,
            case_sensitive: true,
        };
        let (replaced, count) =
            replace_all(doc, &redo, region(at(sheet, 2, 3), 4, 1), query, "*", 1)?;
        assert_eq!(count, 1);
        let ready = recalculate(doc, &replaced);
        verify_exceptions(&ready, &expected)?;
        assert_eq!(
            ready.confirmed_result(at(sheet, 0, 7)),
            Some(&CalculatedValue::Number(144.))
        );
        let output = session.encode(&ready, SaveTarget::NewFile)?;
        session.close(id)?;
        let id = session.open_bytes(&output)?;
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        verify_exceptions(&reopened, &expected)?;
        let sheet = reopened.model().order()[0];
        assert_eq!(
            reopened.model().formula_cache(at(sheet, 0, 7)),
            Some(&CalculatedValue::Number(144.))
        );
        assert_eq!(
            recalculate(doc, &reopened).confirmed_result(at(sheet, 0, 7)),
            Some(&CalculatedValue::Number(144.))
        );
    }
    Ok(())
}

#[test]
fn one_split_adds_two_adjacent_columns_and_another_updates_two_distinct_total_definitions()
-> Result<()> {
    use eoc::table::organize::{SplitOptions, split_columns};
    for class in [Strict, Transitional] {
        let (bytes, expected) = sample(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        let sheet = loaded.model().order()[0];
        let input = at(sheet, 7, 8);
        let first = doc.edit(loaded.version(), |tx| {
            edit::set_value(tx, input, CellValue::Text("Key,Net".into()))
        })?;
        let options = SplitOptions {
            delimiter: ',',
            quote: None,
            overwrite: false,
        };
        let added = split_columns(
            doc,
            &first,
            region(input, 1, 1),
            at(sheet, 1, 4),
            options,
            2,
        )?;
        let t = added.model().structured_table("Sales").unwrap().1;
        assert_eq!(t.column_range(), 1..6);
        assert_eq!(&t.columns[..3], &expected.columns);
        assert_eq!(t.columns[3].name, "Key");
        assert_eq!(t.columns[4].name, "Net");
        assert!(
            split_columns(
                doc,
                &added,
                region(input, 1, 1),
                at(sheet, 4, 0),
                options,
                2
            )
            .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), added.version());
        assert_eq!(
            workbook::table(doc.snapshot()?.model(), sheet)?.value(4, 0),
            CellValue::Blank
        );
        let totals = split_columns(
            doc,
            &added,
            region(input, 1, 1),
            at(sheet, 4, 1),
            SplitOptions {
                overwrite: true,
                ..options
            },
            2,
        )?;
        let next = doc.edit(totals.version(), |tx| {
            tables::set_totals(tx, sheet, expected.id, false)?;
            tables::set_totals(tx, sheet, expected.id, true)
        })?;
        let output = session.encode(&recalculate(doc, &next), SaveTarget::NewFile)?;
        let (_, opened) = Package::open(&output)?;
        let reopened = opened.snapshot()?;
        let (sheet, t) = reopened.model().structured_table("Sales").unwrap();
        assert_eq!(t.column_range(), 1..6);
        assert_eq!(t.columns[0].total, TableTotal::Label("Key".into()));
        assert_eq!(t.columns[1].total, TableTotal::Label("Net".into()));
        assert_eq!(t.columns[2], expected.columns[2]);
        let grid = workbook::table(reopened.model(), sheet)?;
        assert_eq!(grid.value(4, 1), CellValue::Text("Key".into()));
        assert_eq!(grid.value(4, 2), CellValue::Text("Net".into()));
        assert_eq!(
            reopened.model().formula_cache(at(sheet, 4, 3)),
            Some(&CalculatedValue::Number(31.))
        );
    }
    Ok(())
}

/// Written by Excel 16.0.20625. It gives a new row an array formula too, with the answers below.
#[test]
fn a_column_and_a_total_of_array_formulas_open_grow_and_save_as_such() -> Result<()> {
    let bytes = include_bytes!("../../../../tests/fixtures/objects/array_column.xlsx");
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    let grades = |state: &Snapshot, rows: u32| {
        let shown = |row, column| match state.confirmed_result(at(sheet, row, column)) {
            Some(CalculatedValue::Text(s)) => s.clone(),
            Some(CalculatedValue::Number(n)) => n.to_string(),
            other => panic!("{row} {column}: {other:?}"),
        };
        let mut all: Vec<_> = (1..=rows).map(|row| shown(row, 1)).collect();
        all.push(shown(rows + 1, 0));
        all.join(" ")
    };
    assert_eq!(grades(&recalculate(doc, &start), 3), "A B C 81");
    let grown = doc.edit(doc.snapshot()?.version(), |tx| {
        edit::resize(tx, sheet, Axis::Rows, 4, 1, Resize::Insert)?;
        edit::set_value(tx, at(sheet, 4, 0), CellValue::Number(85.))
    })?;
    let ready = recalculate(doc, &grown);
    assert_eq!(grades(&ready, 4), "A B C B 85");
    let saved = session.encode(&ready, SaveTarget::NewFile)?;
    let table = part(&saved, TABLE_PART)?;
    assert!(table.contains(r#"<totalsRowFormula array="1">MAX(IF(Grades[Grade]="B""#));
    assert!(table.contains(r#"<calculatedColumnFormula array="1">_xlfn.IFS("#));
    let cells = part(&saved, SHEET_PART)?;
    for cell in ["B2", "B5", "A6"] {
        assert!(
            cells.contains(&format!(r#"ref="{cell}""#)),
            "{cell} {cells}"
        );
    }
    let mut other = Session::default();
    let second = other.open_bytes(&saved)?;
    let reopened = other.document(second)?.snapshot()?;
    let found = workbook::table(reopened.model(), reopened.model().order()[0])?;
    let columns = &found.structured_tables()[0].columns;
    assert!(columns[1].array && columns[0].total_array && !columns[0].array);
    assert_eq!(found.formula_regions().len(), 5);

    // An ordinary formula typed for the whole column is no array any more.
    let doc = session.document(id)?;
    let plain = doc.edit(ready.version(), |tx| {
        let table = workbook::table(tx.model(), sheet)?.structured_tables()[0].id;
        tables::set_calculated(tx, sheet, table, 2, Some("=[[#This Row],[Score]]*2".into()))
    })?;
    let saved = session.encode(&plain, SaveTarget::NewFile)?;
    assert!(!part(&saved, TABLE_PART)?.contains(r#"calculatedColumnFormula array"#));
    Ok(())
}

/// Written by Excel 16.0.20625: a table a query has loaded, one with a column added beside it, and one mapped to XML.
#[test]
fn tables_loaded_from_outside_open_calculate_and_keep_their_source() -> Result<()> {
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/objects");
    // The part that holds the query is not in UTF-8.
    let stored = |bytes: &[u8], path: &str| {
        let mut archive = ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
        let mut value = Vec::new();
        let mut file = archive.by_name(path).unwrap();
        file.read_to_end(&mut value).unwrap();
        value
    };
    let cases = [
        ("table_query", "queryTable", "D1", 1, 13., 109.),
        ("table_query_column", "queryTable", "C2", 1, 8., 200.),
        ("table_xml", "xml", "D1", 1, 11., 107.),
    ];
    for (name, kind, shown, row, before, after) in cases {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let place = if shown == "D1" {
            at(sheet, 0, 3)
        } else {
            at(sheet, 1, 2)
        };
        let result = |state: &Snapshot| state.confirmed_result(place).cloned();
        let ready = recalculate(doc, &start);
        assert_eq!(
            result(&ready),
            Some(CalculatedValue::Number(before)),
            "{name}"
        );
        let edited = doc.edit(ready.version(), |tx| {
            edit::set_value(tx, at(sheet, row, 1), CellValue::Number(100.))
        })?;
        let ready = recalculate(doc, &edited);
        assert_eq!(
            result(&ready),
            Some(CalculatedValue::Number(after)),
            "{name}"
        );
        // A longer table still belongs to its source.
        let longer = doc.edit(ready.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 2, 1, Resize::Insert)
        })?;
        let saved = session.encode(&recalculate(doc, &longer), SaveTarget::NewFile)?;
        let table = part(&saved, TABLE_PART)?;
        assert!(
            table.contains(&format!(r#"tableType="{kind}""#)),
            "{name} {table}"
        );
        let own: &[&str] = if kind == "xml" {
            &["xl/xmlMaps.xml"]
        } else {
            &[
                "xl/queryTables/queryTable1.xml",
                "xl/connections.xml",
                "xl/tables/_rels/table1.xml.rels",
                "customXml/item1.xml",
            ]
        };
        for path in own {
            assert!(
                stored(&saved, path) == stored(&bytes, path),
                "{name} {path}"
            );
        }
        let (_, opened) = Package::open(&saved)?;
        let reopened = opened.snapshot()?;
        let first = reopened.model().order()[0];
        let rows = |state: &Snapshot, sheet| {
            let table = workbook::table(state.model(), sheet)?;
            Ok::<_, Error>(table.structured_tables()[0].rows.clone())
        };
        assert_eq!(rows(&reopened, first)?.end, rows(&start, sheet)?.end + 1);
    }
    Ok(())
}

/// What the parts of a table and its query say about the columns: the fields with a dash for each that does
/// not come from the query, the fields that were deleted, the next number and the unbound columns at both ends.
fn query_columns(bytes: &[u8]) -> Result<String> {
    let (table, query) = (
        part(bytes, TABLE_PART)?,
        part(bytes, "xl/queryTables/queryTable1.xml")?,
    );
    let (table, query) = (xml(&table), xml(&query));
    let named = |doc: &roxmltree::Document<'_>, name: &str| -> Vec<BTreeMap<String, String>> {
        let nodes = doc.descendants().filter(|n| n.tag_name().name() == name);
        let all = nodes.map(|n| {
            n.attributes()
                .map(|a| (a.name().into(), a.value().into()))
                .collect()
        });
        all.collect()
    };
    let (columns, fields) = (
        named(&table, "tableColumn"),
        named(&query, "queryTableField"),
    );
    assert_eq!(columns.len(), fields.len());
    for (column, field) in columns.iter().zip(&fields) {
        assert_eq!(
            (&column["id"], &column["queryTableFieldId"]),
            (&field["tableColumnId"], &field["id"])
        );
    }
    for (doc, list, count) in [
        (&table, "tableColumns", columns.len()),
        (&query, "queryTableFields", fields.len()),
    ] {
        assert_eq!(named(doc, list)[0]["count"], count.to_string());
    }
    let fields = fields.iter().map(|field| match field.get("dataBound") {
        Some(_) => "-",
        None => field["name"].as_str(),
    });
    let fields = fields.collect::<Vec<_>>().join(",");
    let gone = named(&query, "deletedField");
    let gone: Vec<_> = gone.iter().map(|field| field["name"].as_str()).collect();
    let refresh = &named(&query, "queryTableRefresh")[0];
    let end = |key: &str| refresh.get(key).map_or("0", String::as_str);
    let book = part(bytes, "xl/workbook.xml")?;
    let name = named_cells(&book).unwrap();
    Ok(format!(
        "{fields} gone {} next {} left {} right {} name {}",
        gone.join(","),
        refresh["nextId"],
        end("unboundColumnsLeft"),
        end("unboundColumnsRight"),
        name.strip_prefix("Data!").unwrap()
    ))
}

/// The cells of the hidden name of a query.
fn named_cells(book: &str) -> Option<String> {
    let doc = xml(book);
    let mut names = doc.descendants();
    let name = names.find(|n| n.attribute("name") == Some("ExternalData_1"))?;
    assert_eq!(name.attribute("localSheetId"), Some("0"));
    Some(name.text().unwrap().to_owned())
}

fn xml(text: &str) -> roxmltree::Document<'_> {
    roxmltree::Document::parse(text).unwrap()
}

/// The expected answers come from Excel 16.0.20625, which made the same edits in the same files.
#[test]
fn columns_come_and_go_in_tables_of_a_query_or_an_xml_map() -> Result<()> {
    use Resize::{Delete, Insert};
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/objects");
    type Case<'a> = (&'a str, &'a [(u32, Resize)], &'a str);
    let cases: [Case<'_>; 13] = [
        (
            "table_query",
            &[(1, Insert)],
            "Item,-,Units gone  next 4 left 0 right 0 name $A$1:$C$4",
        ),
        (
            "table_query",
            &[(0, Delete)],
            "Units gone Item next 3 left 0 right 0 name $A$1:$A$4",
        ),
        (
            "table_query",
            &[(1, Delete)],
            "Item gone Units next 3 left 0 right 0 name $A$1:$A$4",
        ),
        (
            "table_query",
            &[(1, Insert), (0, Delete)],
            "-,Units gone Item next 4 left 1 right 0 name $B$1:$B$4",
        ),
        (
            "table_query",
            &[(1, Insert), (2, Delete)],
            "Item,- gone Units next 4 left 0 right 1 name $A$1:$A$4",
        ),
        (
            "table_query",
            &[(1, Insert), (1, Insert), (0, Delete)],
            "-,-,Units gone Item next 5 left 2 right 0 name $C$1:$C$4",
        ),
        (
            "table_query_column",
            &[(1, Insert), (0, Delete)],
            "-,Units,- gone Item next 5 left 1 right 1 name $B$1:$B$4",
        ),
        (
            "table_query_column",
            &[(1, Insert)],
            "Item,-,Units,- gone  next 5 left 0 right 1 name $A$1:$C$4",
        ),
        (
            "table_query_column",
            &[(0, Delete)],
            "Units,- gone Item next 4 left 0 right 1 name $A$1:$A$4",
        ),
        (
            "table_query_column",
            &[(1, Delete)],
            "Item,- gone Units next 4 left 0 right 1 name $A$1:$A$4",
        ),
        (
            "table_query_column",
            &[(2, Delete)],
            "Item,Units gone  next 4 left 0 right 0 name $A$1:$B$4",
        ),
        ("table_xml", &[(1, Insert)], "item,-,units"),
        ("table_xml", &[(0, Delete)], "units"),
    ];
    for (name, edits, expected) in cases {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let mut state = doc.snapshot()?;
        let sheet = state.model().order()[0];
        // In one save and in one for each edit the file says the same.
        let mut steps = bytes.clone();
        for &(column, how) in edits {
            state = doc.edit(state.version(), |tx| {
                edit::resize(tx, sheet, Axis::Columns, column, 1, how)
            })?;
            let mut other = Session::default();
            let id = other.open_bytes(&steps)?;
            let doc = other.document(id)?;
            let start = doc.snapshot()?;
            let sheet = start.model().order()[0];
            let next = doc.edit(start.version(), |tx| {
                edit::resize(tx, sheet, Axis::Columns, column, 1, how)
            })?;
            steps = other.encode(&next, SaveTarget::NewFile)?;
        }
        let once = session.encode(&state, SaveTarget::NewFile)?;
        for saved in [once, steps] {
            let found = if name == "table_xml" {
                let table = part(&saved, TABLE_PART)?;
                let doc = xml(&table);
                let columns = doc
                    .descendants()
                    .filter(|n| n.tag_name().name() == "tableColumn");
                let mapped = columns.map(|column| {
                    let map = column
                        .children()
                        .any(|n| n.tag_name().name() == "xmlColumnPr");
                    let unique = column.attribute("uniqueName").unwrap();
                    assert!(map || Some(unique) == column.attribute("id"));
                    if map {
                        column.attribute("name").unwrap()
                    } else {
                        "-"
                    }
                });
                mapped.collect::<Vec<_>>().join(",")
            } else {
                query_columns(&saved)?
            };
            assert_eq!(found, expected, "{name} {column:?}", column = edits[0].0);
            let (_, opened) = Package::open(&saved)?;
            assert_eq!(opened.snapshot()?.model().order().len(), 1);
        }
    }
    Ok(())
}

/// Excel 16.0.20625 does the same: the table stays as a plain one or goes, the connection and the map stay.
#[test]
fn a_table_without_a_column_of_its_source_is_a_plain_one() -> Result<()> {
    use Resize::{Delete, Insert};
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/objects");
    for (name, width) in [
        ("table_query", 2),
        ("table_query_column", 3),
        ("table_xml", 2),
    ] {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let table = workbook::table(start.model(), sheet)?.structured_tables()[0].id;
        let column = |tx: &mut Transaction<'_>, at, count, how| {
            edit::resize(tx, sheet, Axis::Columns, at, count, how)
        };
        for case in ["new columns", "no columns", "no table"] {
            let base = doc.snapshot()?;
            let next = doc.edit(base.version(), |tx| match case {
                "new columns" => {
                    column(tx, 1, 1, Insert)?;
                    column(tx, 0, 1, Delete)?;
                    column(tx, 1, 1, Delete)
                }
                "no columns" => column(tx, 0, width, Delete),
                _ => tables::remove(tx, sheet, table),
            })?;
            let saved = session.encode(&next, SaveTarget::NewFile)?;
            let mut archive = ZipArchive::new(Cursor::new(saved.clone())).unwrap();
            let mut has = |path: &str| archive.by_name(path).is_ok();
            assert!(!has("xl/queryTables/queryTable1.xml"), "{name} {case}");
            assert!(!has("xl/tables/_rels/table1.xml.rels"), "{name} {case}");
            assert!(has("xl/connections.xml") || has("xl/xmlMaps.xml"));
            assert_eq!(has(TABLE_PART), case == "new columns", "{name} {case}");
            if case == "new columns" {
                let table = part(&saved, TABLE_PART)?;
                for key in ["tableType", "uniqueName", "queryTableFieldId"] {
                    assert!(!table.contains(key), "{name} {table}");
                }
            }
            let cells = named_cells(&part(&saved, "xl/workbook.xml")?);
            assert!(
                cells.is_none_or(|cells| cells == "Data!#REF!"),
                "{name} {case}"
            );
            let (_, opened) = Package::open(&saved)?;
            let reopened = opened.snapshot()?;
            let left = workbook::table(reopened.model(), reopened.model().order()[0])?;
            assert_eq!(
                left.structured_tables().len(),
                usize::from(case == "new columns")
            );
            doc.undo(next.version())?;
        }
    }
    Ok(())
}

/// The name stays on the columns of the query when a later change writes it again.
#[test]
fn the_name_of_a_query_follows_its_sheet_after_a_column_has_gone() -> Result<()> {
    let bytes = include_bytes!("../../../../tests/fixtures/objects/table_query.xlsx");
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    let narrow = doc.edit(start.version(), |tx| {
        edit::resize(tx, sheet, Axis::Columns, 1, 1, Resize::Insert)?;
        edit::resize(tx, sheet, Axis::Columns, 0, 1, Resize::Delete)
    })?;
    session.encode(&narrow, SaveTarget::NewFile)?;
    let renamed = doc.edit(narrow.version(), |tx| {
        workbook::rename_sheet(tx, sheet, "A & B")?;
        edit::resize(tx, sheet, Axis::Rows, 2, 1, Resize::Insert)
    })?;
    let saved = session.encode(&renamed, SaveTarget::NewFile)?;
    let cells = named_cells(&part(&saved, "xl/workbook.xml")?);
    assert_eq!(cells.as_deref(), Some("'A & B'!$B$1:$B$5"));
    Ok(())
}

/// Excel marks each table, column and filter with an identifier of its own. They must not stop a change.
#[test]
fn a_table_of_excel_can_be_filtered_and_lose_a_column() -> Result<()> {
    use eoc::model::{FilterColumn, FilterCondition, FilterCriterion, FilterOperator};
    use eoc::table::organize::{apply_filter, clear_filter};
    let bytes = include_bytes!("../../../../tests/fixtures/objects/table_totals.xlsx");
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let start = recalculate(doc, &doc.snapshot()?);
    let sheet = start.model().order()[0];
    let average = |state: &Snapshot, column| {
        let sheet = state.model().order()[0];
        state.confirmed_result(at(sheet, 3, column)).cloned()
    };
    let number = |n| Some(CalculatedValue::Number(n));
    assert_eq!(average(&start, 4), number(7.5));
    let rule = FilterColumn {
        column: 0,
        condition: FilterCondition::Custom {
            first: FilterCriterion {
                operator: FilterOperator::Greater,
                value: "1".into(),
            },
            second: None,
            and: false,
        },
    };
    let filtered = apply_filter(doc, &start, region(at(sheet, 0, 0), 3, 5), vec![rule])?;
    let filtered = recalculate(doc, &filtered);
    assert_eq!(average(&filtered, 4), number(10.));
    let saved = session.encode(&filtered, SaveTarget::NewFile)?;
    assert!(
        part(&saved, TABLE_PART)?.contains(r#"<customFilter operator="greaterThan" val="1"/>"#)
    );

    let mut other = Session::default();
    let id = other.open_bytes(&saved)?;
    let doc = other.document(id)?;
    let reopened = doc.snapshot()?;
    let sheet = reopened.model().order()[0];
    let grid = workbook::table(reopened.model(), sheet)?;
    let table = grid.filters()[0].table_id;
    let excluded = &grid.filters()[0].excluded;
    assert_eq!((excluded.len(), excluded.first()), (1, Some(&(1..2))));
    let cleared = clear_filter(doc, &reopened, sheet, table)?;
    let narrower = doc.edit(cleared.version(), |tx| {
        edit::resize(tx, sheet, Axis::Columns, 1, 1, Resize::Delete)
    })?;
    let ready = recalculate(doc, &narrower);
    assert_eq!(average(&ready, 3), number(7.5));
    let saved = other.encode(&ready, SaveTarget::NewFile)?;
    let (_, opened) = Package::open(&saved)?;
    let last = opened.snapshot()?;
    let grid = workbook::table(last.model(), last.model().order()[0])?;
    let names: Vec<_> = grid.structured_tables()[0]
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["A", "C", "D", "E"]);
    assert!(grid.filters().is_empty());
    Ok(())
}
