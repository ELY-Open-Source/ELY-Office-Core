use super::*;
use eoc::model::{CalculatedValue as Value, CellAddress, CellValue, Document};
use eoc::table::{
    calculation::{Calculator, Command, Failure, Report},
    edit::set_value,
    eval::Context,
    workbook::table,
};

const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";

type Case = (&'static str, &'static str, [Value; 2]);

/// Excel 16.0.20625 stores these as a matrix of one cell when it saves the cases as ODS, and the others as plain
/// formulas. Without the matrix it shows IFS and SWITCH as =@IFS(…) and =@SWITCH(…).
const MATRICES: [&str; 4] = [
    "=SUM(FILTER(A1:A4,A1:A4>2))",
    "=IFS(A1>3,8,A1>0,7)",
    "=SWITCH(A1,3,6,4,8,0)",
    "=LET(x,FILTER(A1:A4,A1:A4>1),SUM(TAKE(SORT(UNIQUE(x),1,-1),2)))",
];

fn cases() -> Vec<Case> {
    use Value::{Boolean, Number, Text};
    vec![
        (
            "=SUM(FILTER(A1:A4,A1:A4>2))",
            "SUM(COM.MICROSOFT.FILTER([.A1:.A4];[.A1:.A4]>2))",
            [Number(6.), Number(7.)],
        ),
        (
            "=ROWS(UNIQUE(A1:A4))",
            "ROWS(COM.MICROSOFT.UNIQUE([.A1:.A4]))",
            [Number(3.), Number(4.)],
        ),
        (
            "=SUM(SEQUENCE(A1))",
            "SUM(COM.MICROSOFT.SEQUENCE([.A1]))",
            [Number(6.), Number(10.)],
        ),
        (
            "=INDEX(SORT(A1:A4,1,-1),1,1)",
            "INDEX(COM.MICROSOFT.SORT([.A1:.A4];1;-1);1;1)",
            [Number(3.), Number(4.)],
        ),
        (
            "=INDEX(SORTBY(A1:A4,B1:B4),3,1)",
            "INDEX(COM.MICROSOFT.SORTBY([.A1:.A4];[.B1:.B4]);3;1)",
            [Number(3.), Number(4.)],
        ),
        (
            "=LET(x,A1,x+1)",
            "COM.MICROSOFT.LET(_xlpm.x;[.A1];_xlpm.x+1)",
            [Number(4.), Number(5.)],
        ),
        (
            "=XLOOKUP(3,A1:A4,B1:B4)",
            "COM.MICROSOFT.XLOOKUP(3;[.A1:.A4];[.B1:.B4])",
            [Number(30.), Number(60.)],
        ),
        (
            "=XMATCH(3,A1:A4)",
            "COM.MICROSOFT.XMATCH(3;[.A1:.A4])",
            [Number(1.), Number(4.)],
        ),
        (
            "=SUM(TAKE(A1:A4,2))",
            "SUM(COM.MICROSOFT.TAKE([.A1:.A4];2))",
            [Number(4.), Number(5.)],
        ),
        (
            "=IFS(A1>3,8,A1>0,7)",
            "COM.MICROSOFT.IFS([.A1]>3;8;[.A1]>0;7)",
            [Number(7.), Number(8.)],
        ),
        (
            "=SWITCH(A1,3,6,4,8,0)",
            "COM.MICROSOFT.SWITCH([.A1];3;6;4;8;0)",
            [Number(6.), Number(8.)],
        ),
        (
            r#"=MAXIFS(A1:A4,B1:B4,"<50")"#,
            r#"COM.MICROSOFT.MAXIFS([.A1:.A4];[.B1:.B4];"<50")"#,
            [Number(3.), Number(4.)],
        ),
        (
            "=MINIFS(A1:A4,B1:B4,30)",
            "COM.MICROSOFT.MINIFS([.A1:.A4];[.B1:.B4];30)",
            [Number(3.), Number(4.)],
        ),
        (
            r#"=CONCAT("FILTER(A1),",A1)"#,
            r#"COM.MICROSOFT.CONCAT("FILTER(A1),";[.A1])"#,
            [Text("FILTER(A1),3".into()), Text("FILTER(A1),4".into())],
        ),
        (
            "=AGGREGATE(9,0,A1:A4)",
            "COM.MICROSOFT.AGGREGATE(9;0;[.A1:.A4])",
            [Number(9.), Number(10.)],
        ),
        (
            "=IFNA(NA(),A1>3)",
            "IFNA(NA();[.A1]>3)",
            [Boolean(false), Boolean(true)],
        ),
        (
            "=SUM(MUNIT(A1))",
            "SUM(MUNIT([.A1]))",
            [Number(3.), Number(4.)],
        ),
        (
            "=ROUND(STDEV.S(A1,2*A1,3*A1),2)",
            "ROUND(STDEV([.A1];2*[.A1];3*[.A1]);2)",
            [Number(3.), Number(4.)],
        ),
        (
            "=LET(x,FILTER(A1:A4,A1:A4>1),SUM(TAKE(SORT(UNIQUE(x),1,-1),2)))",
            "COM.MICROSOFT.LET(_xlpm.x;COM.MICROSOFT.FILTER([.A1:.A4];[.A1:.A4]>1);SUM(COM.MICROSOFT.TAKE(COM.MICROSOFT.SORT(COM.MICROSOFT.UNIQUE(_xlpm.x);1;-1);2)))",
            [Number(5.), Number(7.)],
        ),
    ]
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document, input: &Snapshot) -> Report {
    let context = Context {
        now: 45_123.75,
        seed: 31,
        cell_limit: 64,
    };
    let report = Calculator::default()
        .calculate(doc, input.version(), Command::Full, context)
        .unwrap();
    assert!(report.cycles.is_empty());
    report
}

fn check_xml(bytes: &[u8], cases: &[Case], pass: usize) -> Result<()> {
    let xml = part(bytes, "content.xml")?;
    let tree = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    let mut formulas = tree
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-cell")) && n.has_attribute((TABLE, "formula")));
    for (source, expected, results) in cases {
        let cell = formulas.next().ok_or(Error::InvalidXml)?;
        let formula = cell
            .attribute((TABLE, "formula"))
            .ok_or(Error::InvalidXml)?;
        let (prefix, body) = formula.split_once(":=").ok_or(Error::InvalidXml)?;
        assert_eq!(cell.lookup_namespace_uri(Some(prefix)), Some(OF));
        assert_eq!(body, *expected, "{source}");
        for attr in [
            "number-matrix-columns-spanned",
            "number-matrix-rows-spanned",
        ] {
            let span = MATRICES.contains(source).then_some("1");
            assert_eq!(cell.attribute((TABLE, attr)), span, "{source}");
        }
        let (kind, key, value) = match &results[pass] {
            Value::Number(n) => ("float", "value", n.to_string()),
            Value::Boolean(b) => ("boolean", "boolean-value", b.to_string()),
            Value::Text(s) => ("string", "string-value", s.clone()),
            _ => unreachable!(),
        };
        assert_eq!(
            cell.attribute((OFFICE, "value-type")),
            Some(kind),
            "{source}"
        );
        assert_eq!(
            cell.attribute((OFFICE, key)),
            Some(value.as_str()),
            "{source}"
        );
    }
    assert!(formulas.next().is_none());
    Ok(())
}

fn checked(doc: &Document, input: &Snapshot, cases: &[Case], pass: usize) -> Snapshot {
    let report = calculate(doc, input);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let state = report.snapshot;
    let sheet = state.model().order()[0];
    assert!(state.pending_formulas().next().is_none());
    for (row, (source, _, results)) in cases.iter().enumerate() {
        let addr = at(sheet, row as u32, 2);
        assert!(report.evaluated.contains(&addr), "{source}");
        assert_eq!(
            state.confirmed_result(addr),
            Some(&results[pass]),
            "{source}"
        );
        assert_eq!(state.spill(addr), None, "{source}");
    }
    state
}

fn caches(state: &Snapshot, cases: &[Case], pass: usize) -> Result<()> {
    let id = state.model().order()[0];
    let cells = table(state.model(), id)?;
    for (row, (source, _, results)) in cases.iter().enumerate() {
        let addr = at(id, row as u32, 2);
        let saved = cells
            .formula(addr.row, addr.column)
            .ok_or(Error::InvalidXml)?;
        assert_eq!(saved, source.replace("STDEV.S(", "STDEV("));
        assert_eq!(
            state.model().formula_cache(addr),
            Some(&results[pass]),
            "{saved}"
        );
        assert_eq!(state.confirmed_result(addr), None, "{saved}");
        assert_eq!(state.result(addr), None, "{saved}");
    }
    Ok(())
}

#[test]
fn ordinary_ods_cells_store_extensions_and_standard_names_then_recalculate_from_changed_inputs()
-> Result<()> {
    let cases = cases();
    for format in formats().filter(|f| matches!(f, Ods(_))) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let sheet = blank.model().order()[0];
        let input = doc.edit(blank.version(), |tx| {
            for (row, (a, b)) in [(3., 30.), (1., 10.), (2., 20.), (3., 60.)]
                .into_iter()
                .enumerate()
            {
                set_value(tx, at(sheet, row as u32, 0), CellValue::Number(a))?;
                set_value(tx, at(sheet, row as u32, 1), CellValue::Number(b))?;
            }
            for (row, (source, _, _)) in cases.iter().enumerate() {
                set_value(
                    tx,
                    at(sheet, row as u32, 2),
                    CellValue::Formula((*source).into()),
                )?;
            }
            Ok(())
        })?;
        let ready = checked(doc, &input, &cases, 0);
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        check_xml(&bytes, &cases, 0)?;
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        caches(&reopened, &cases, 0)?;
        let old = checked(doc, &reopened, &cases, 0);
        let sheet = old.model().order()[0];
        let changed = doc.edit(old.version(), |tx| {
            set_value(tx, at(sheet, 0, 0), CellValue::Number(4.))
        })?;
        let current = checked(doc, &changed, &cases, 1);
        let saved = session.encode(&current, SaveTarget::NewFile)?;
        check_xml(&saved, &cases, 1)?;
        caches(&reopened, &cases, 0)?;
        session.close(id)?;
        let id = session.open_bytes(&saved)?;
        let doc = session.document(id)?;
        let verified = doc.snapshot()?;
        caches(&verified, &cases, 1)?;
        checked(doc, &verified, &cases, 1);
    }
    Ok(())
}

#[test]
fn unknown_openformula_extension_survives_without_promoting_old_cache_to_a_calculated_value()
-> Result<()> {
    const UNKNOWN: &str = "COM.MICROSOFT.X_UNKNOWN";
    for format in formats().filter(|f| matches!(f, Ods(_))) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let sheet = base.model().order()[0];
        let entered = doc.edit(base.version(), |tx| {
            set_value(tx, at(sheet, 0, 0), CellValue::Number(3.))?;
            set_value(tx, at(sheet, 0, 1), CellValue::Formula("=SUM(A1)".into()))?;
            set_value(tx, at(sheet, 0, 2), CellValue::Formula("=A1*2".into()))
        })?;
        let ready = calculate(doc, &entered);
        assert!(ready.failures.is_empty());
        let native = session.encode(&ready.snapshot, SaveTarget::NewFile)?;
        session.close(id)?;
        let xml = part(&native, "content.xml")?;
        assert_eq!(xml.matches("SUM([.A1])").count(), 1);
        let original = xml.replace("SUM([.A1])", &format!("{UNKNOWN}([.A1])"));
        let bytes = with_parts(&native, &[("content.xml", original.as_bytes())])?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let target = at(sheet, 0, 1);
        // So Excel 16.0.20625 shows an unknown function of a file.
        let expected = format!("=@{UNKNOWN}(A1)");
        assert_eq!(
            table(start.model(), sheet)?.formula(0, 1),
            Some(expected.as_str())
        );
        assert_eq!(
            start.model().formula_cache(target),
            Some(&Value::Number(3.))
        );
        assert_eq!(start.confirmed_result(target), None);
        let preserved = session.encode(&start, SaveTarget::NewFile)?;
        assert_eq!(part(&preserved, "content.xml")?, original);
        let changed = doc.edit(start.version(), |tx| {
            set_value(tx, at(sheet, 0, 0), CellValue::Number(5.))
        })?;
        let report = calculate(doc, &changed);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(
            report.failures.get(&target),
            Some(&Failure::Unsupported(UNKNOWN.into()))
        );
        assert!(report.snapshot.pending_formulas().any(|a| a == target));
        assert_eq!(report.snapshot.confirmed_result(target), None);
        assert_eq!(
            report.snapshot.confirmed_result(at(sheet, 0, 2)),
            Some(&Value::Number(10.))
        );
        let output = session.encode(&report.snapshot, SaveTarget::NewFile)?;
        assert!(part(&output, "content.xml")?.contains(&format!("{UNKNOWN}([.A1])")));
        session.close(id)?;
        let id = session.open_bytes(&output)?;
        let doc = session.document(id)?;
        let view = doc.snapshot()?;
        let sheet = view.model().order()[0];
        let unknown = at(sheet, 0, 1);
        assert_eq!(
            table(view.model(), sheet)?.formula(0, 1),
            Some(expected.as_str())
        );
        assert_eq!(view.model().formula_cache(unknown), None);
        assert_eq!(
            view.model().formula_cache(at(sheet, 0, 2)),
            Some(&Value::Number(10.))
        );
        let report = calculate(doc, &view);
        assert_eq!(
            report.failures.get(&unknown),
            Some(&Failure::Unsupported(UNKNOWN.into()))
        );
        assert_eq!(report.snapshot.confirmed_result(unknown), None);
    }
    Ok(())
}
