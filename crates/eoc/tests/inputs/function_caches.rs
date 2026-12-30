use super::*;
use eoc::model::{CalculatedValue as Value, CellAddress, CellValue, Document};
use eoc::table::{
    calculation::{Calculator, Command, Failure},
    edit::set_value,
    eval::Context,
    workbook::table,
};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const CONTENT: &str = "content.xml";

fn cell(snapshot: &Snapshot, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column,
    }
}

fn stored(snapshot: &Snapshot, column: u32, formula: &str, cache: Option<Value>) -> Result<()> {
    let at = cell(snapshot, column);
    assert_eq!(
        table(snapshot.model(), at.table)?.formula(0, column),
        Some(formula)
    );
    assert_eq!(
        snapshot.model().formula_cache(at),
        cache.as_ref(),
        "{formula}"
    );
    assert_eq!(snapshot.result(at), None, "{formula}");
    assert_eq!(snapshot.confirmed_result(at), None, "{formula}");
    Ok(())
}

fn rebuild(
    doc: &Document,
    snapshot: &Snapshot,
    unsupported: &[(u32, &str)],
    sum: u32,
    expected: f64,
) -> Snapshot {
    let context = Context {
        now: 45_123.75,
        seed: 31,
        cell_limit: 64,
    };
    let report = Calculator::default()
        .calculate(doc, snapshot.version(), Command::Rebuild, context)
        .unwrap();
    assert!(report.cycles.is_empty());
    assert_eq!(
        report.failures.len(),
        unsupported.len() + 1,
        "{:?}",
        report.failures
    );
    for &(column, name) in unsupported {
        assert_eq!(
            report.failures.get(&cell(snapshot, column)),
            Some(&Failure::Unsupported(name.into())),
            "{column}"
        );
    }
    // C1 depends on B1. A saved value in B1 cannot satisfy a live evaluation of C1.
    assert_eq!(
        report.failures.get(&cell(snapshot, 2)),
        Some(&Failure::Dependency(cell(snapshot, 1)))
    );
    let checked = report.snapshot;
    assert!(
        checked
            .pending_formulas()
            .eq(report.failures.keys().copied())
    );
    for &at in report.failures.keys() {
        assert_eq!(checked.confirmed_result(at), None, "{at:?}");
        assert_eq!(checked.result(at), None, "{at:?}");
    }
    assert_eq!(
        checked.confirmed_result(cell(snapshot, sum)),
        Some(&Value::Number(expected))
    );
    checked
}

fn blank(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)
}

fn change_input(doc: &Document, snapshot: &Snapshot) -> Result<Snapshot> {
    let changed = doc.edit(snapshot.version(), |tx| {
        set_value(tx, cell(snapshot, 0), CellValue::Number(3.))
    })?;
    assert_eq!(
        table(changed.model(), cell(&changed, 0).table)?.value(0, 0),
        CellValue::Number(3.)
    );
    assert_eq!(
        changed.version().calculation,
        snapshot.version().calculation
    );
    Ok(changed)
}

fn save_without_calculating(bytes: &[u8], format: FileFormat) -> Result<(Vec<u8>, Snapshot)> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    assert!(start.calculated_cells().next().is_none());
    let edited = change_input(doc, &start)?;
    let output = session.encode(&edited, SaveTarget::NewFile)?;
    assert_eq!(doc.snapshot()?.version(), edited.version());
    let (package, reopened) = Package::open(&output)?;
    assert_eq!(package.input(), Input::Document(format));
    let saved = reopened.snapshot()?;
    assert_eq!(
        table(saved.model(), cell(&saved, 0).table)?.value(0, 0),
        CellValue::Number(3.)
    );
    Ok((output, saved))
}

fn edit_after_rebuild(doc: &Document, snapshot: &Snapshot, sum: u32) -> Result<Snapshot> {
    let changed = change_input(doc, snapshot)?;
    let live = cell(snapshot, sum);
    assert!(snapshot.confirmed_result(live).is_some());
    assert_eq!(changed.confirmed_result(live), None);
    assert!(changed.pending_formulas().any(|at| at == live));
    assert!(
        changed
            .pending_formulas()
            .filter(|&at| at != live)
            .eq(snapshot.pending_formulas())
    );
    Ok(changed)
}

#[test]
fn xlsx_cube_translate_and_webservice_caches_are_never_confirmed() -> Result<()> {
    const ROW: &str = r#"<sheetData><row r="1">
        <c r="A1"><v>2</v></c>
        <c r="B1"><f>CUBEVALUE("Sales","[Measures].[Total]")</f><v>41</v></c>
        <c r="C1"><f>B1+1</f><v>42</v></c>
        <c r="D1"><f>A1*CUBEVALUE("Sales","[Measures].[Total]")</f><v>82</v></c>
        <c r="E1" t="str"><f>_xlfn.TRANSLATE("hello","en","de")</f><v>hallo</v></c>
        <c r="F1"><f>SUM(A1,1)</f><v>99</v></c>
        <c r="G1" t="str"><f>_xlfn.WEBSERVICE(A1)</f><v>ABC</v></c>
        <c r="H1" t="str"><f>WEBSERVICE(A1)</f><v/></c>
        <c r="I1" t="str"><f>TRANSLATE(A1,"en","de")</f><v>2</v></c>
        </row></sheetData>"#;
    let unsupported = [
        (1, "CUBEVALUE"),
        (3, "CUBEVALUE"),
        (4, "TRANSLATE"),
        (6, "WEBSERVICE"),
        (7, "WEBSERVICE"),
        (8, "TRANSLATE"),
    ];
    let saved_values = |state: &Snapshot| -> Result<()> {
        stored(
            state,
            1,
            r#"=CUBEVALUE("Sales","[Measures].[Total]")"#,
            Some(Value::Number(41.)),
        )?;
        stored(state, 2, "=B1+1", Some(Value::Number(42.)))?;
        stored(
            state,
            3,
            r#"=A1*CUBEVALUE("Sales","[Measures].[Total]")"#,
            Some(Value::Number(82.)),
        )?;
        stored(
            state,
            4,
            r#"=_xlfn.TRANSLATE("hello","en","de")"#,
            Some(Value::Text("hallo".into())),
        )?;
        stored(
            state,
            6,
            "=_xlfn.WEBSERVICE(A1)",
            Some(Value::Text("ABC".into())),
        )?;
        stored(
            state,
            7,
            "=WEBSERVICE(A1)",
            Some(Value::Text(String::new())),
        )?;
        stored(
            state,
            8,
            r#"=TRANSLATE(A1,"en","de")"#,
            Some(Value::Text("2".into())),
        )
    };
    for class in [Strict, Transitional] {
        let native = blank(Xlsx(class))?;
        let xml = part(&native, SHEET)?.replace("<sheetData/>", ROW);
        let bytes = with_parts(&native, &[(SHEET, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        saved_values(&start)?;
        stored(&start, 5, "=SUM(A1,1)", Some(Value::Number(99.)))?;
        let untouched = session.encode(&start, SaveTarget::NewFile)?;
        assert_eq!(part(&untouched, SHEET)?, xml);
        let initial = rebuild(doc, &start, &unsupported, 5, 3.);
        let edited = edit_after_rebuild(doc, &initial, 5)?;
        let checked = rebuild(doc, &edited, &unsupported, 5, 4.);
        let output = session.encode(&checked, SaveTarget::NewFile)?;
        assert!(part(&output, "xl/workbook.xml")?.contains(r#"fullCalcOnLoad="1""#));
        session.close(id)?;
        let id = session.open_bytes(&output)?;
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        saved_values(&reopened)?;
        stored(&reopened, 5, "=SUM(A1,1)", Some(Value::Number(4.)))?;
        rebuild(doc, &reopened, &unsupported, 5, 4.);
        saved_values(&start)?;

        assert!(!part(&bytes, "xl/workbook.xml")?.contains("fullCalcOnLoad"));
        let (direct, saved) = save_without_calculating(&bytes, Xlsx(class))?;
        assert!(part(&direct, "xl/workbook.xml")?.contains(r#"fullCalcOnLoad="1""#));
        saved_values(&saved)?;
        stored(&saved, 5, "=SUM(A1,1)", Some(Value::Number(99.)))?;
    }
    Ok(())
}

#[test]
fn ods_dde_cache_survives_open_but_expires_on_edit() -> Result<()> {
    const DDE: &str = r#"DDE(&quot;elynosuchapp&quot;;&quot;nofile&quot;;&quot;A1&quot;)"#;
    const LINK: &str = r#"<table:dde-links><table:dde-link>
        <office:dde-source office:dde-application="elynosuchapp" office:dde-topic="nofile" office:dde-item="A1" office:automatic-update="true"/>
        <table:table><table:table-column/><table:table-row>
        <table:table-cell office:value-type="float" office:value="42"><text:p>42</text:p></table:table-cell>
        </table:table-row></table:table></table:dde-link></table:dde-links>"#;
    let unsupported = [(1, "DDE"), (4, "DDE")];
    let saved_values = |state: &Snapshot, cached: bool| -> Result<()> {
        stored(
            state,
            1,
            r#"=DDE("elynosuchapp","nofile","A1")"#,
            cached.then_some(Value::Number(42.)),
        )?;
        stored(state, 2, "=B1+1", cached.then_some(Value::Number(43.)))?;
        stored(
            state,
            4,
            r#"=DDE("elynosuchapp","nofile","A1")+A1"#,
            cached.then_some(Value::Number(42.)),
        )
    };
    for format in formats().filter(|format| matches!(format, Ods(_))) {
        let native = blank(format)?;
        let empty = part(&native, CONTENT)?;
        let (head, rest) = empty.split_once("<office:body>").ok_or(Error::InvalidXml)?;
        let (_, tail) = rest.split_once("</office:body>").ok_or(Error::InvalidXml)?;
        let xml = format!(
            r#"{head}<office:body>
            <office:spreadsheet xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
            <table:table table:name="Sheet1"><table:table-column table:number-columns-repeated="5"/><table:table-row>
            <table:table-cell office:value-type="float" office:value="0"><text:p>0</text:p></table:table-cell>
            <table:table-cell table:formula="of:={DDE}" office:value-type="float" office:value="42"><text:p>42</text:p></table:table-cell>
            <table:table-cell table:formula="of:=[.B1]+1" office:value-type="float" office:value="43"><text:p>43</text:p></table:table-cell>
            <table:table-cell table:formula="of:=SUM([.A1];1)" office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell>
            <table:table-cell table:formula="of:={DDE}+[.A1]" office:value-type="float" office:value="42"><text:p>42</text:p></table:table-cell>
            </table:table-row></table:table>{LINK}</office:spreadsheet></office:body>{tail}"#
        );
        let bytes = with_parts(&native, &[(CONTENT, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        assert_eq!(start.model().order().len(), 1);
        saved_values(&start, true)?;
        stored(&start, 3, "=SUM(A1,1)", Some(Value::Number(1.)))?;
        let untouched = session.encode(&start, SaveTarget::NewFile)?;
        assert_eq!(part(&untouched, CONTENT)?, xml);
        let initial = rebuild(doc, &start, &unsupported, 3, 1.);
        let edited = edit_after_rebuild(doc, &initial, 3)?;
        let checked = rebuild(doc, &edited, &unsupported, 3, 4.);
        let output = session.encode(&checked, SaveTarget::NewFile)?;
        let saved = part(&output, CONTENT)?;
        assert!(saved.contains(LINK));
        assert_eq!(saved.matches("<text:p>42</text:p>").count(), 1);
        assert!(!saved.contains("<text:p>43</text:p>"));
        session.close(id)?;
        let id = session.open_bytes(&output)?;
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        saved_values(&reopened, false)?;
        stored(&reopened, 3, "=SUM(A1,1)", Some(Value::Number(4.)))?;
        rebuild(doc, &reopened, &unsupported, 3, 4.);
        saved_values(&start, true)?;

        let (direct, saved) = save_without_calculating(&bytes, format)?;
        stored(&saved, 3, "=SUM(A1,1)", None)?;
        stored(&saved, 4, r#"=DDE("elynosuchapp","nofile","A1")+A1"#, None)?;
        let xml = part(&direct, CONTENT)?;
        assert!(xml.contains(LINK));
        let content = roxmltree::Document::parse(&xml).unwrap();
        let affected = content.descendants().filter(|n| {
            n.attributes()
                .any(|a| a.name() == "formula" && a.value().contains("[.A1]"))
        });
        let mut count = 0;
        for node in affected {
            count += 1;
            assert!(
                !node
                    .attributes()
                    .any(|a| matches!(a.name(), "value-type" | "value"))
            );
            assert!(
                !node
                    .descendants()
                    .any(|n| n.is_text() && !n.text().unwrap().trim().is_empty())
            );
        }
        assert_eq!(count, 2);
    }
    Ok(())
}

#[test]
fn ods_direct_edits_expire_cached_dependents_across_transactions() -> Result<()> {
    const BODY: &str = r#"<office:spreadsheet xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2">
        <table:table table:name="Sheet1"><table:table-column table:number-columns-repeated="16"/><table:table-row>
        <table:table-cell office:value-type="float" office:value="2"><text:p>2</text:p></table:table-cell>
        <table:table-cell table:formula="of:=[.A1]+1" office:value-type="float" office:value="3"><text:p>3</text:p></table:table-cell>
        <table:table-cell table:formula="of:=[.B1]*2" office:value-type="float" office:value="6"><text:p>6</text:p></table:table-cell>
        <table:table-cell table:formula="of:=17" office:value-type="float" office:value="17"><text:p>17</text:p></table:table-cell>
        <table:table-cell table:formula="of:=[.H1]+1" office:value-type="float" office:value="11"><text:p>11</text:p></table:table-cell>
        <table:table-cell table:formula="of:=SUM([.K:.K])" office:value-type="float" office:value="0"><text:p>0</text:p></table:table-cell>
        <table:table-cell table:formula="of:=INDIRECT(&quot;L5&quot;)+1" office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell>
        <table:table-cell office:value-type="float" office:value="10"><text:p>10</text:p></table:table-cell>
        <table:table-cell table:formula="of:=[.G1]+1" office:value-type="float" office:value="2"><text:p>2</text:p></table:table-cell>
        <table:table-cell table:formula="of:=SUM([.P:.P])" office:value-type="float" office:value="0"><text:p>0</text:p></table:table-cell>
        <table:table-cell/>
        <table:table-cell table:formula="of:=[.M1]+5" office:value-type="float" office:value="5"><text:p>5</text:p></table:table-cell>
        </table:table-row></table:table></office:spreadsheet>"#;
    let affected = [
        (1, "=A1+1", 3.),
        (2, "=B1*2", 6.),
        (5, "=SUM(K:K)", 0.),
        (6, r#"=INDIRECT("L5")+1"#, 1.),
        (8, "=G1+1", 2.),
        (11, "=M1+5", 5.),
    ];
    let unchanged = [(3, "=17", 17.), (4, "=H1+1", 11.), (9, "=SUM(P:P)", 0.)];
    for format in formats().filter(|format| matches!(format, Ods(_))) {
        let native = blank(format)?;
        let empty = part(&native, CONTENT)?;
        let (head, rest) = empty.split_once("<office:body>").ok_or(Error::InvalidXml)?;
        let (_, tail) = rest.split_once("</office:body>").ok_or(Error::InvalidXml)?;
        let xml = format!("{head}<office:body>{BODY}</office:body>{tail}");
        let bytes = with_parts(&native, &[(CONTENT, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = cell(&start, 0).table;
        for &(column, formula, value) in affected.iter().chain(&unchanged) {
            stored(&start, column, formula, Some(Value::Number(value)))?;
        }

        let mut edited = change_input(doc, &start)?;
        // Only N1 belongs to the last ChangeSet. The package still contains the original inputs.
        let additions = [
            (1_048_575, 10, CellValue::Number(7.)),
            (4, 11, CellValue::Number(9.)),
            (0, 12, CellValue::Formula(r#"=INDIRECT("H1")"#.into())),
            (0, 13, CellValue::Number(8.)),
        ];
        for (row, column, value) in &additions {
            let at = CellAddress {
                table: sheet,
                row: *row,
                column: *column,
            };
            assert_eq!(
                table(edited.model(), sheet)?.value(*row, *column),
                CellValue::Blank
            );
            edited = doc.edit(edited.version(), |tx| set_value(tx, at, value.clone()))?;
        }
        assert!(
            edited
                .changes()
                .cells
                .iter()
                .copied()
                .eq([cell(&edited, 13)])
        );
        assert_eq!(edited.version().calculation, start.version().calculation);
        assert!(edited.calculated_cells().next().is_none());
        let output = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(doc.snapshot()?.version(), edited.version());
        let (package, reopened) = Package::open(&output)?;
        assert_eq!(package.input(), Input::Document(format));
        let saved = reopened.snapshot()?;
        let grid = table(saved.model(), cell(&saved, 0).table)?;
        assert_eq!(grid.value(0, 0), CellValue::Number(3.));
        assert_eq!(grid.value(0, 7), CellValue::Number(10.));
        for (row, column, value) in additions {
            assert_eq!(grid.value(row, column), value);
        }
        stored(&saved, 12, r#"=INDIRECT("H1")"#, None)?;
        for (column, formula, value) in affected {
            stored(&saved, column, formula, None)?;
            stored(&start, column, formula, Some(Value::Number(value)))?;
        }
        for (column, formula, value) in unchanged {
            stored(&saved, column, formula, Some(Value::Number(value)))?;
        }
    }
    Ok(())
}
