use super::*;
use eoc::model::{
    CalculatedValue::{self, Number, Text},
    CellAddress, CellValue, DefinedName, Document,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    workbook::{define_name, table},
};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const BOOK: &str = "xl/workbook.xml";

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document, base: &Snapshot) -> Snapshot {
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 128,
    };
    let report = Calculator::default()
        .calculate(doc, base.version(), Command::Rebuild, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert!(report.snapshot.pending_formulas().next().is_none());
    report.snapshot
}

fn stored_cell(xml: &str, address: &str, source: &str, value: &str) {
    let doc = roxmltree::Document::parse(xml).unwrap();
    let node = doc
        .descendants()
        .find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(address))
        .unwrap();
    let inside = |key: &str| {
        node.children()
            .find(|n| n.tag_name().name() == key)
            .unwrap()
            .text()
            .unwrap()
    };
    assert_eq!(inside("f"), source, "{address}");
    assert_eq!(inside("v"), value, "{address}");
}

fn stored_name(xml: &str, name: &str, scope: Option<&str>, formula: &str) {
    let doc = roxmltree::Document::parse(xml).unwrap();
    let mut matching = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "definedName" && n.attribute("name") == Some(name));
    let node = matching.next().unwrap();
    assert!(matching.next().is_none());
    assert_eq!(node.attribute("localSheetId"), scope);
    assert_eq!(node.text(), Some(formula));
}

fn check_results(snapshot: &Snapshot, values: &[(u32, u32, CalculatedValue)], confirmed: bool) {
    let model = snapshot.model();
    let sheet = model.order()[0];
    for (row, column, value) in values {
        let at = cell(sheet, *row, *column);
        if confirmed {
            assert_eq!(snapshot.confirmed_result(at), Some(value), "{at:?}");
        } else {
            assert_eq!(model.formula_cache(at), Some(value), "{at:?}");
            assert_eq!(snapshot.confirmed_result(at), None, "{at:?}");
        }
    }
}

#[test]
fn future_functions_and_lexical_names_have_excel_spelling_in_both_workbook_classes() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Xlsx(class))?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let expressions = [
            (0, 1, "=LET(nums,SORT(UNIQUE(A1:A3)),SUM(TAKE(nums,2)))"),
            (1, 1, "=XLOOKUP(2,A1:A3,A1:A3)*5"),
            (2, 1, "=XMATCH(1,A1:A3)"),
            (0, 2, "=LET(f,LAMBDA(x,x*2),f(A1))+DoubleValue(A2)"),
            (1, 2, "=LAMBDA(x,LET(y,x+1,y*2))(A3)"),
            (2, 2, "=SUM(TopValues)"),
            (0, 3, r#"=CONCAT("SORT(",A1,")")"#),
        ];
        let edit = doc.edit(before.version(), |tx| {
            for (row, n) in [3.0, 1.0, 2.0].into_iter().enumerate() {
                set_value(tx, cell(sheet, row as u32, 0), CellValue::Number(n))?;
            }
            define_name(tx, None, "DoubleValue", "=LAMBDA(x,x*2)")?;
            define_name(
                tx,
                Some(sheet),
                "TopValues",
                "=FILTER(Sheet1!$A$1:$A$3,Sheet1!$A$1:$A$3>1)",
            )?;
            for (row, column, input) in expressions {
                set_value(
                    tx,
                    cell(sheet, row, column),
                    CellValue::Formula(input.into()),
                )?;
            }
            Ok(())
        })?;
        let results = [
            (0, 1, Number(3.0)),
            (1, 1, Number(10.0)),
            (2, 1, Number(2.0)),
            (0, 2, Number(8.0)),
            (1, 2, Number(6.0)),
            (2, 2, Number(5.0)),
            (0, 3, Text("SORT(3)".into())),
        ];
        let ready = calculate(doc, &edit);
        check_results(&ready, &results, true);
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        let grid = part(&bytes, SHEET)?;
        let book = part(&bytes, BOOK)?;
        stored_name(
            &book,
            "DoubleValue",
            None,
            "_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)",
        );
        stored_name(
            &book,
            "TopValues",
            Some("0"),
            "_xlfn._xlws.FILTER(Sheet1!$A$1:$A$3,Sheet1!$A$1:$A$3>1)",
        );
        for (address, expression, value) in [
            (
                "B1",
                "_xlfn.LET(_xlpm.nums,_xlfn._xlws.SORT(_xlfn.UNIQUE(A1:A3)),SUM(_xlfn.TAKE(_xlpm.nums,2)))",
                "3",
            ),
            ("B2", "_xlfn.XLOOKUP(2,A1:A3,A1:A3)*5", "10"),
            ("B3", "_xlfn.XMATCH(1,A1:A3)", "2"),
            (
                "C1",
                "_xlfn.LET(_xlpm.f,_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2),_xlpm.f(A1))+DoubleValue(A2)",
                "8",
            ),
            (
                "C2",
                "_xlfn.LAMBDA(_xlpm.x,_xlfn.LET(_xlpm.y,_xlpm.x+1,_xlpm.y*2))(A3)",
                "6",
            ),
            ("C3", "SUM(TopValues)", "5"),
            ("D1", r#"_xlfn.CONCAT("SORT(",A1,")")"#, "SORT(3)"),
        ] {
            stored_cell(&grid, address, expression, value);
        }
        for (row, column, input) in expressions {
            assert_eq!(
                table(ready.model(), sheet)?.formula(row, column),
                Some(input)
            );
        }
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        check_results(&reopened, &results, false);
        let recalculated = calculate(doc, &reopened);
        check_results(&recalculated, &results, true);
        let saved = session.encode(&recalculated, SaveTarget::NewFile)?;
        assert_eq!(part(&saved, SHEET)?, grid);
        assert_eq!(part(&saved, BOOK)?, book);
    }
    Ok(())
}

const KEEP_NAME: &str =
    r#"<definedName hidden="1" name="LegacyName">LET(y,2, y&#x2B;1)</definedName>"#;
const KEEP_FORMULA: &str = r#"<f ca="1">LET(x, 1 &#x2B; 2,x)</f>"#;

fn existing(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Xlsx(class))?;
    let empty = session.document(id)?.snapshot()?;
    let bytes = session.encode(&empty, SaveTarget::NewFile)?;
    let workbook = part(&bytes, BOOK)?.replace("</sheets>", &format!(
        r#"</sheets><definedNames>{KEEP_NAME}<definedName name="DoubleValue" comment="EOC">1</definedName></definedNames>"#
    ));
    let worksheet = part(&bytes, SHEET)?.replace("<sheetData/>", &format!(
        r#"<sheetData><row r="1"><c r="A1">{KEEP_FORMULA}<v>3</v></c><c r="B1"><f t="normal">SUM(1,2)</f><v>3</v></c><c r="C1"><v>2</v></c></row></sheetData>"#
    ));
    with_parts(
        &bytes,
        &[(BOOK, workbook.as_bytes()), (SHEET, worksheet.as_bytes())],
    )
}

#[test]
fn replacing_ordinary_cells_and_a_name_leaves_the_unedited_formula_bytes_alone() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&existing(class)?)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let changed = doc.edit(before.version(), |tx| {
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "DoubleValue".into(),
                formula: "=LAMBDA(x,x*2)".into(),
            })?;
            set_value(
                tx,
                cell(sheet, 0, 1),
                CellValue::Formula("=LET(x,A1+1,DoubleValue(x))".into()),
            )?;
            set_value(
                tx,
                cell(sheet, 0, 2),
                CellValue::Formula("=XMATCH(8,A1:B1)".into()),
            )?;
            set_value(
                tx,
                cell(sheet, 0, 3),
                CellValue::Formula("=LegacyName+DoubleValue(A1)".into()),
            )
        })?;
        let expected = [
            (0, 0, Number(3.0)),
            (0, 1, Number(8.0)),
            (0, 2, Number(2.0)),
            (0, 3, Number(9.0)),
        ];
        let ready = calculate(doc, &changed);
        check_results(&ready, &expected, true);
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        let sheet_xml = part(&bytes, SHEET)?;
        let book_xml = part(&bytes, BOOK)?;
        assert!(sheet_xml.contains(KEEP_FORMULA));
        assert!(book_xml.contains(KEEP_NAME));
        assert!(book_xml.contains(r#"comment="EOC""#));
        // Excel 16.0.20625 stores the call of a LAMBDA by its name as an array: Range.SavedAsArray.
        let stored = sheet_xml
            .split("<f")
            .find(|f| f.contains("DoubleValue(_xlpm.x)"));
        assert!(
            stored.unwrap().contains(r#"t="array" ref="B1""#),
            "{stored:?}"
        );
        stored_cell(
            &sheet_xml,
            "B1",
            "_xlfn.LET(_xlpm.x,A1+1,DoubleValue(_xlpm.x))",
            "8",
        );
        stored_cell(&sheet_xml, "C1", "_xlfn.XMATCH(8,A1:B1)", "2");
        stored_cell(&sheet_xml, "D1", "LegacyName+DoubleValue(A1)", "9");
        stored_name(
            &book_xml,
            "DoubleValue",
            None,
            "_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)",
        );
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        check_results(&reopened, &expected, false);
        let owner = reopened.model().order()[0];
        assert_eq!(
            table(reopened.model(), owner)?.formula(0, 0),
            Some("=LET(x, 1 + 2,x)")
        );
        assert!(reopened.model().defined_name_hidden(None, "LegacyName"));
        let base = calculate(doc, &reopened);
        check_results(&base, &expected, true);
        let edited = doc.edit(base.version(), |tx| {
            set_value(
                tx,
                cell(owner, 0, 0),
                CellValue::Formula("=LET(x,9,x)".into()),
            )
        })?;
        let active = calculate(doc, &edited);
        check_results(
            &active,
            &[
                (0, 0, Number(9.0)),
                (0, 1, Number(20.0)),
                (0, 2, CalculatedValue::Error("#N/A".into())),
                (0, 3, Number(21.0)),
            ],
            true,
        );
        let rewritten = session.encode(&active, SaveTarget::NewFile)?;
        let xml = part(&rewritten, SHEET)?;
        stored_cell(&xml, "A1", "_xlfn.LET(_xlpm.x,9,_xlpm.x)", "9");
        stored_cell(
            &xml,
            "B1",
            "_xlfn.LET(_xlpm.x,A1+1,DoubleValue(_xlpm.x))",
            "20",
        );
        stored_cell(&xml, "C1", "_xlfn.XMATCH(8,A1:B1)", "#N/A");
        assert!(part(&rewritten, BOOK)?.contains(KEEP_NAME));
    }
    Ok(())
}

#[test]
fn prefix_expansion_limits_fail_without_changing_source_formula_or_history() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Xlsx(class))?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let expression = format!(r#"=SORT("{}")"#, "A".repeat(8180));
        let edited = doc.edit(initial.version(), |tx| {
            set_value(
                tx,
                cell(sheet, 0, 0),
                CellValue::Formula(expression.clone()),
            )
        })?;
        assert!(matches!(
            session.encode(&edited, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        ));
        let after = doc.snapshot()?;
        assert_eq!(after.version(), edited.version());
        assert_eq!(
            table(after.model(), sheet)?.formula(0, 0),
            Some(expression.as_str())
        );
        let restored = doc.undo(after.version())?;
        assert_eq!(
            table(restored.model(), sheet)?.value(0, 0),
            CellValue::Blank
        );
    }
    Ok(())
}

#[test]
fn reopened_ods_formulas_and_named_expressions_are_stored_as_excel_functions() -> Result<()> {
    let mut session = Session::default();
    let source = Ods(OdfVersion::V1_4Extended);
    let id = session.create(source)?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let sheet = original.model().order()[0];
    let edit = doc.edit(original.version(), |tx| {
        for (row, n) in [3.0, 2.0, 1.0].into_iter().enumerate() {
            set_value(tx, cell(sheet, row as u32, 0), CellValue::Number(n))?;
        }
        define_name(tx, None, "LookupIndex", "=XMATCH(2,{3;2;1})")?;
        set_value(
            tx,
            cell(sheet, 0, 1),
            CellValue::Formula("=SUM(SORT(UNIQUE(A1:A3)))+LookupIndex".into()),
        )?;
        set_value(
            tx,
            cell(sheet, 0, 2),
            CellValue::Formula("=XLOOKUP(1,A1:A3,A1:A3)".into()),
        )
    })?;
    let expected = [(0, 1, Number(8.0)), (0, 2, Number(1.0))];
    let ready = calculate(doc, &edit);
    check_results(&ready, &expected, true);
    let ods = session.encode(&ready, SaveTarget::NewFile)?;
    session.close(id)?;
    let file = session.open_bytes(&ods)?;
    assert_eq!(session.input(file)?, Input::Document(source));
    let saved = session.document(file)?.snapshot()?;
    check_results(&saved, &expected, false);
    for class in [Strict, Transitional] {
        let converted = session
            .plan_conversion(&saved, Xlsx(class))?
            .encode_confirmed()?;
        let xml = part(&converted, SHEET)?;
        stored_cell(
            &xml,
            "B1",
            "SUM(_xlfn._xlws.SORT(_xlfn.UNIQUE(A1:A3)))+LookupIndex",
            "8",
        );
        stored_cell(&xml, "C1", "_xlfn.XLOOKUP(1,A1:A3,A1:A3)", "1");
        stored_name(
            &part(&converted, BOOK)?,
            "LookupIndex",
            None,
            "_xlfn.XMATCH(2,{3;2;1})",
        );
        let (book, document) = Package::open(&converted)?;
        assert_eq!(book.input(), Input::Document(Xlsx(class)));
        let state = document.snapshot()?;
        check_results(&state, &expected, false);
        check_results(&calculate(&document, &state), &expected, true);
    }
    Ok(())
}
