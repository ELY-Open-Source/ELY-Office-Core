use super::*;
use eoc::model::{
    CalculatedValue::Number, CellAddress, CellRange, CellValue, Document, FormulaKind,
};
use eoc::table::{
    calculation::{Calculator, Command, DataTable},
    edit::set_value,
    eval::Context,
    workbook::{add_sheet, table},
};

const SHEET: &str = "xl/worksheets/sheet1.xml";

pub(super) fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

pub(super) fn calculate(doc: &Document, base: &Snapshot) -> Snapshot {
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 256,
    };
    let report = Calculator::default()
        .calculate(doc, base.version(), Command::Rebuild, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert!(report.snapshot.pending_formulas().next().is_none());
    report.snapshot
}

pub(super) fn numbers(snapshot: &Snapshot, expected: &[(u32, u32, f64)], confirmed: bool) {
    let model = snapshot.model();
    let id = model.order()[0];
    for &(r, c, value) in expected {
        let at = cell(id, r, c);
        if confirmed {
            assert_eq!(
                snapshot.confirmed_result(at),
                Some(&Number(value)),
                "{at:?}"
            );
        } else {
            assert_eq!(model.formula_cache(at), Some(&Number(value)), "{at:?}");
            assert_eq!(snapshot.confirmed_result(at), None, "{at:?}");
        }
    }
}

pub(super) fn scenarios(id: ObjectId) -> [DataTable; 3] {
    let range = |first_row, first_column, row_count, column_count| CellRange {
        table: id,
        first_row,
        first_column,
        row_count,
        column_count,
    };
    let row_input = Some(cell(id, 0, 0));
    let column_input = Some(cell(id, 1, 0));
    [
        DataTable {
            results: range(2, 2, 1, 2),
            row_input,
            column_input: None,
        },
        DataTable {
            results: range(5, 2, 2, 1),
            row_input: None,
            column_input,
        },
        DataTable {
            results: range(2, 6, 2, 2),
            row_input,
            column_input,
        },
    ]
}

pub(super) fn check_tables(bytes: &[u8]) -> Result<()> {
    let source = part(bytes, SHEET)?;
    let xml = roxmltree::Document::parse(&source).unwrap();
    let formulas = xml
        .descendants()
        .filter(|n| n.tag_name().name() == "f")
        .collect::<Vec<_>>();
    assert_eq!(
        formulas
            .iter()
            .filter(|f| f.attribute("t") == Some("dataTable"))
            .count(),
        3
    );
    for (at, area, first, second, horizontal) in [
        ("C3", "C3:D3", "$A$1", None, true),
        ("C6", "C6:C7", "$A$2", None, false),
        ("G3", "G3:H4", "$A$1", Some("$A$2"), false),
    ] {
        let f = formulas
            .iter()
            .find(|f| f.parent().unwrap().attribute("r") == Some(at))
            .unwrap();
        assert_eq!(f.attribute("t"), Some("dataTable"));
        assert_eq!(f.attribute("ref"), Some(area));
        assert_eq!(f.attribute("r1"), Some(first));
        assert_eq!(f.attribute("r2"), second);
        assert_eq!(
            f.attribute("dtr")
                .is_some_and(|s| matches!(s, "1" | "true")),
            horizontal
        );
        assert_eq!(
            f.attribute("dt2D")
                .is_some_and(|s| matches!(s, "1" | "true")),
            second.is_some()
        );
        assert!(f.text().is_none());
    }
    for address in ["D3", "C7", "H3", "G4", "H4"] {
        let node = xml
            .descendants()
            .find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address))
            .unwrap();
        assert!(
            node.children()
                .any(|n| n.tag_name().name() == "v" && n.text().is_some())
        );
        assert!(!node.children().any(|n| n.tag_name().name() == "f"));
    }
    Ok(())
}

#[test]
fn row_column_and_two_input_tables_save_their_regions_recalculate_and_delete_as_units() -> Result<()>
{
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Xlsx(class))?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let sheet = blank.model().order()[0];
        let inserted = doc.edit(blank.version(), |tx| {
            for (r, c, n) in [
                (0, 0, 2.),
                (1, 0, 3.),
                (1, 2, 4.),
                (1, 3, 5.),
                (5, 1, 6.),
                (6, 1, 7.),
                (1, 6, 4.),
                (1, 7, 5.),
                (2, 5, 6.),
                (3, 5, 7.),
            ] {
                set_value(tx, cell(sheet, r, c), CellValue::Number(n))?;
            }
            for (r, c, source) in [
                (2, 1, "=A1*2"),
                (4, 2, "=A2+1"),
                (1, 5, "=A1*10+A2"),
                (0, 9, "=SUM(C3:D3)+SUM(C6:C7)+SUM(G3:H4)"),
            ] {
                set_value(tx, cell(sheet, r, c), CellValue::Formula(source.into()))?;
            }
            for spec in scenarios(sheet) {
                spec.insert(tx)?;
            }
            Ok(())
        })?;
        let original = [
            (2, 2, 8.),
            (2, 3, 10.),
            (5, 2, 7.),
            (6, 2, 8.),
            (2, 6, 46.),
            (2, 7, 56.),
            (3, 6, 47.),
            (3, 7, 57.),
            (0, 9, 239.),
        ];
        let pending = session.encode(&inserted, SaveTarget::NewFile)?;
        let mut copy = Session::default();
        let copy_id = copy.open_bytes(&pending)?;
        let cold = copy.document(copy_id)?;
        let empty = cold.snapshot()?;
        let owner = empty.model().order()[0];
        for spec in scenarios(owner) {
            assert_eq!(DataTable::from_sheet(empty.model(), spec.results), Ok(spec));
        }
        for &(r, c, _) in &original {
            let at = cell(owner, r, c);
            assert_eq!(empty.model().formula_cache(at), None);
            assert_eq!(empty.confirmed_result(at), None);
        }
        numbers(&calculate(cold, &empty), &original, true);
        let calculated = calculate(doc, &inserted);
        numbers(&calculated, &original, true);
        let bytes = session.encode(&calculated, SaveTarget::NewFile)?;
        check_tables(&bytes)?;
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        let sheet = loaded.model().order()[0];
        let grid = table(loaded.model(), sheet)?;
        assert_eq!(grid.formula_regions().len(), 3);
        for spec in scenarios(sheet) {
            assert_eq!(
                DataTable::from_sheet(loaded.model(), spec.results),
                Ok(spec)
            );
        }
        numbers(&loaded, &original, false);
        assert_eq!(grid.value(3, 7), CellValue::Blank);
        assert_eq!(grid.formula_kind(3, 7), Some(&FormulaKind::DataTable));
        assert!(
            doc.edit(loaded.version(), |tx| {
                set_value(tx, cell(sheet, 3, 7), CellValue::Number(1.))
            })
            .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), loaded.version());
        let edit = doc.edit(loaded.version(), |tx| {
            set_value(tx, cell(sheet, 1, 7), CellValue::Number(9.))
        })?;
        let changed = calculate(doc, &edit);
        let updated = [(2, 7, 96.), (3, 7, 97.), (0, 9, 319.)];
        numbers(&changed, &updated, true);
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        check_tables(&bytes)?;
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let reloaded = doc.snapshot()?;
        let sheet = reloaded.model().order()[0];
        numbers(&reloaded, &updated, false);
        let ready = calculate(doc, &reloaded);
        numbers(&ready, &updated, true);
        let deleted = doc.edit(ready.version(), |tx| {
            for spec in scenarios(sheet) {
                spec.remove(tx)?;
            }
            Ok(())
        })?;
        let cleared = calculate(doc, &deleted);
        numbers(
            &cleared,
            &[(0, 9, 0.), (2, 1, 4.), (4, 2, 4.), (1, 5, 23.)],
            true,
        );
        let bytes = session.encode(&cleared, SaveTarget::NewFile)?;
        let xml = part(&bytes, SHEET)?;
        assert!(!xml.contains("dataTable") && !xml.contains("TABLE("));
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        let sheet = reopened.model().order()[0];
        let grid = table(reopened.model(), sheet)?;
        assert!(grid.formula_regions().is_empty());
        assert_eq!(grid.value(1, 7), CellValue::Number(9.));
        for &(r, c, _) in &original[..8] {
            assert_eq!(grid.value(r, c), CellValue::Blank);
            assert_eq!(reopened.model().formula_cache(cell(sheet, r, c)), None);
        }
        numbers(&calculate(doc, &reopened), &[(0, 9, 0.)], true);
    }
    Ok(())
}

const MASTER: &str = "=A1+$A1+A$1+$A$1+'Sheet2'!A1+'Sheet2'!$A1+'Sheet2'!A$1+'Sheet2'!$A$1";
const DOWN: &str = "=A2+$A2+A$1+$A$1+'Sheet2'!A2+'Sheet2'!$A2+'Sheet2'!A$1+'Sheet2'!$A$1";
const DIAGONAL: &str = "=B2+$A2+B$1+$A$1+'Sheet2'!B2+'Sheet2'!$A2+'Sheet2'!B$1+'Sheet2'!$A$1";
const REPLACEMENT: &str = "='Sheet2'!$B$2+100";

pub(super) fn shared_book(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Xlsx(class))?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let edited = doc.edit(base.version(), |tx| {
        let second = add_sheet(tx, "Sheet2")?;
        for (r, c, value) in [(0, 0, 1.), (0, 1, 2.), (1, 0, 3.), (1, 1, 4.)] {
            set_value(tx, cell(second, r, c), CellValue::Number(value))?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&edited, SaveTarget::NewFile)?;
    let rows = format!(
        r#"<sheetData>
        <row r="1"><c r="A1"><v>10</v></c><c r="B1"><v>11</v></c><c r="F1"><f>SUM(C3:D4)</f><v>284</v></c></row>
        <row r="2"><c r="A2"><v>20</v></c><c r="B2"><v>21</v></c></row>
        <row r="3"><c r="C3"><f t="shared" si="7" ref="C3:D4">{}</f><v>44</v></c><c r="D3"><f>A1*10</f><v>100</v></c></row>
        <row r="4"><c r="C4"><f t="shared" si="7"/><v>68</v></c><c r="D4"><f t="shared" si="7">0</f><v>72</v></c></row>
        </sheetData>"#,
        &MASTER[1..],
    );
    let xml = part(&bytes, SHEET)?;
    assert!(xml.contains("<sheetData/>"));
    let xml = xml.replace("<sheetData/>", &rows);
    with_parts(&bytes, &[(SHEET, xml.as_bytes())])
}

pub(super) fn shared_cells(snapshot: &Snapshot, independent: &str) -> Result<()> {
    let id = snapshot.model().order()[0];
    let grid = table(snapshot.model(), id)?;
    let [region] = grid.formula_regions() else {
        panic!()
    };
    assert_eq!(region.rows, 2..4);
    assert_eq!(region.columns, 2..4);
    assert_eq!(
        region.kind,
        FormulaKind::Shared {
            index: 7,
            master: (2, 2),
            members: [(2, 2), (3, 2), (3, 3)].into_iter().collect(),
        }
    );
    assert_eq!(grid.formula(2, 2), Some(MASTER));
    assert_eq!(grid.formula(3, 2), Some(DOWN));
    assert_eq!(grid.formula(3, 3), Some(DIAGONAL));
    assert_eq!(grid.formula(2, 3), Some(independent));
    assert_eq!(grid.formula_kind(2, 3), Some(&FormulaKind::Ordinary));
    Ok(())
}

#[test]
fn an_independent_formula_inside_the_shared_ref_does_not_join_or_break_the_group() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = shared_book(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        shared_cells(&loaded, "=A1*10")?;
        let original = [
            (2, 2, 44.),
            (2, 3, 100.),
            (3, 2, 68.),
            (3, 3, 72.),
            (0, 5, 284.),
        ];
        numbers(&loaded, &original, false);
        let calculated = calculate(doc, &loaded);
        numbers(&calculated, &original, true);
        let at = cell(loaded.model().order()[0], 2, 3);
        let edit = doc.edit(calculated.version(), |tx| {
            set_value(tx, at, CellValue::Formula("=A1*11".into()))
        })?;
        shared_cells(&edit, "=A1*11")?;
        let updated = [
            (2, 2, 44.),
            (2, 3, 110.),
            (3, 2, 68.),
            (3, 3, 72.),
            (0, 5, 294.),
        ];
        let ready = calculate(doc, &edit);
        numbers(&ready, &updated, true);
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        let source = part(&bytes, SHEET)?;
        let xml = roxmltree::Document::parse(&source).unwrap();
        let shared = xml
            .descendants()
            .filter(|n| n.tag_name().name() == "f" && n.attribute("t") == Some("shared"))
            .map(|n| {
                assert_eq!(n.attribute("si"), Some("7"));
                (
                    n.parent().unwrap().attribute("r").unwrap(),
                    n.attribute("ref"),
                    n.text(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            shared,
            [
                ("C3", Some("C3:D4"), Some(&MASTER[1..])),
                ("C4", None, None),
                ("D4", None, Some("0")),
            ]
        );
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        shared_cells(&reopened, "=A1*11")?;
        numbers(&reopened, &updated, false);
        numbers(&calculate(doc, &reopened), &updated, true);
    }
    Ok(())
}

#[test]
fn editing_the_master_or_a_follower_expands_mixed_references_in_both_sheets() -> Result<()> {
    for class in [Strict, Transitional] {
        let original = shared_book(class)?;
        for (row, total) in [(2, 344.), (3, 320.)] {
            let mut session = Session::default();
            let id = session.open_bytes(&original)?;
            let doc = session.document(id)?;
            let loaded = doc.snapshot()?;
            let at = cell(loaded.model().order()[0], row, 2);
            let changed = doc.edit(loaded.version(), |tx| {
                set_value(tx, at, CellValue::Formula(REPLACEMENT.into()))
            })?;
            assert!(
                table(changed.model(), at.table)?
                    .formula_regions()
                    .is_empty()
            );
            shared_cells(&loaded, "=A1*10")?;
            let restored = doc.undo(changed.version())?;
            shared_cells(&restored, "=A1*10")?;
            let edited = doc.redo(restored.version())?;
            let confirmed = calculate(doc, &edited);
            let expected = [(row, 2, 104.), (3, 3, 72.), (2, 3, 100.), (0, 5, total)];
            numbers(&confirmed, &expected, true);
            let bytes = session.encode(&confirmed, SaveTarget::NewFile)?;
            let source = part(&bytes, SHEET)?;
            let xml = roxmltree::Document::parse(&source).unwrap();
            for f in xml.descendants().filter(|n| n.tag_name().name() == "f") {
                assert!(f.attribute("si").is_none());
                assert!(f.attribute("ref").is_none());
                assert_ne!(f.attribute("t"), Some("shared"));
            }
            session.close(id)?;
            let id = session.open_bytes(&bytes)?;
            assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
            let doc = session.document(id)?;
            let reopened = doc.snapshot()?;
            numbers(&reopened, &expected, false);
            let grid = table(reopened.model(), reopened.model().order()[0])?;
            assert!(grid.formula_regions().is_empty());
            for (r, c, formula) in [
                (2, 2, if row == 2 { REPLACEMENT } else { MASTER }),
                (3, 2, if row == 3 { REPLACEMENT } else { DOWN }),
                (3, 3, DIAGONAL),
                (2, 3, "=A1*10"),
            ] {
                assert_eq!(grid.formula(r, c), Some(formula));
                assert_eq!(grid.formula_kind(r, c), Some(&FormulaKind::Ordinary));
            }
            let second = reopened.model().sheet_by_name("Sheet2").unwrap();
            let input = doc.edit(reopened.version(), |tx| {
                set_value(tx, cell(second, 1, 1), CellValue::Number(40.))
            })?;
            let recalculated = calculate(doc, &input);
            numbers(
                &recalculated,
                &[(row, 2, 140.), (3, 3, 108.), (0, 5, total + 72.)],
                true,
            );
        }
    }
    Ok(())
}
