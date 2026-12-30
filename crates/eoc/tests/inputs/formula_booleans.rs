use super::*;
use eoc::model::{CalculatedValue as Value, CellAddress, CellValue, Document};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    workbook::table,
};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const IF: &str = "=IF(A1>0,TRUE,FALSE)";
const LOOKUP: &str = "=VLOOKUP(2,A1:B1,1,FALSE)";

fn fixture(class: Conformance) -> Result<Vec<u8>> {
    const ROW: &str = r#"<sheetData><row r="1"><c r="A1"><v>2</v></c><c r="B1" t="b"><f>IF(A1&gt;0,TRUE,FALSE)</f><v>1</v></c><c r="C1"><f>VLOOKUP(2,A1:B1,1,FALSE)</f><v>2</v></c></row></sheetData>"#;
    let mut session = Session::default();
    let id = session.create(Xlsx(class))?;
    let blank = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
    let xml = part(&blank, SHEET)?.replace("<sheetData/>", ROW);
    with_parts(&blank, &[(SHEET, xml.as_bytes())])
}

fn check_xml(xml: &str, class: Conformance, found: bool) {
    let ns = match class {
        Strict => "http://purl.oclc.org/ooxml/spreadsheetml/main",
        Transitional => "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    };
    let doc = roxmltree::Document::parse(xml).unwrap();
    let (kind, value) = if found { ("n", "2") } else { ("e", "#N/A") };
    for (address, formula, ty, cached) in [
        ("B1", IF, "b", if found { "1" } else { "0" }),
        ("C1", LOOKUP, kind, value),
    ] {
        let mut cells = doc
            .descendants()
            .filter(|n| n.has_tag_name((ns, "c")) && n.attribute("r") == Some(address));
        let cell = cells.next().unwrap();
        assert!(cells.next().is_none());
        assert_eq!(cell.attribute("t").unwrap_or("n"), ty, "{address}");
        for (tag, text) in [("f", &formula[1..]), ("v", cached)] {
            let mut nodes = cell.children().filter(|n| n.has_tag_name((ns, tag)));
            assert_eq!(nodes.next().unwrap().text(), Some(text), "{address}");
            assert!(nodes.next().is_none());
        }
    }
    assert!(xml.contains("<f>IF(A1&gt;0,TRUE,FALSE)</f>"));
    assert!(xml.contains("<f>VLOOKUP(2,A1:B1,1,FALSE)</f>"));
}

fn cell(snapshot: &Snapshot, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column,
    }
}

fn expected(found: bool) -> [(u32, &'static str, Value); 2] {
    let lookup = if found {
        Value::Number(2.)
    } else {
        Value::Error("#N/A".into())
    };
    [(1, IF, Value::Boolean(found)), (2, LOOKUP, lookup)]
}

fn rebuild(doc: &Document, snapshot: &Snapshot, found: bool) -> Snapshot {
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 64,
    };
    let report = Calculator::default()
        .calculate(doc, snapshot.version(), Command::Rebuild, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert!(report.snapshot.pending_formulas().next().is_none());
    for (column, _, value) in expected(found) {
        assert_eq!(
            report.snapshot.confirmed_result(cell(snapshot, column)),
            Some(&value)
        );
    }
    report.snapshot
}

#[test]
fn if_and_vlookup_keep_boolean_literals_and_typed_caches_across_xlsx_recalculation() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut bytes = fixture(class)?;
        let mut session = Session::default();
        for (found, next) in [(true, Some(false)), (false, Some(true)), (true, None)] {
            let id = session.open_bytes(&bytes)?;
            assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
            let doc = session.document(id)?;
            let opened = doc.snapshot()?;
            let grid = table(opened.model(), cell(&opened, 0).table)?;
            assert_eq!(
                grid.value(0, 0),
                CellValue::Number(if found { 2. } else { 0. })
            );
            for (column, formula, value) in expected(found) {
                let at = cell(&opened, column);
                assert_eq!(grid.formula(0, column), Some(formula));
                assert_eq!(opened.model().formula_cache(at), Some(&value));
                assert_eq!(opened.confirmed_result(at), None);
            }
            let current = rebuild(doc, &opened, found);
            let saved = session.encode(&current, SaveTarget::NewFile)?;
            assert_eq!(part(&saved, SHEET)?, part(&bytes, SHEET)?);
            check_xml(&part(&saved, SHEET)?, class, found);
            if let Some(next) = next {
                let input = CellValue::Number(if next { 2. } else { 0. });
                let changed = doc.edit(current.version(), |tx| {
                    set_value(tx, cell(&current, 0), input)
                })?;
                for column in [1, 2] {
                    assert_eq!(changed.confirmed_result(cell(&changed, column)), None);
                }
                let updated = rebuild(doc, &changed, next);
                bytes = session.encode(&updated, SaveTarget::NewFile)?;
                check_xml(&part(&bytes, SHEET)?, class, next);
            }
            session.close(id)?;
        }
    }
    Ok(())
}
