use super::*;
use eoc::model::{CalculatedValue as Value, CellAddress, Document};
use eoc::table::{
    calculation::{Calculator, Command, Failure, Report},
    eval::Context,
    workbook::table as worksheet,
};

const DIRECT: &str = "'[1]S1:S3'!A1";
const INDIRECT: &str = r#"INDIRECT("'[1]S1:S3'!A1")"#;

fn formulas(first: f64) -> Vec<(String, Value)> {
    let mut tests = Vec::new();
    for source in [DIRECT, INDIRECT] {
        for (function, n) in [
            ("SUM", first + 2.),
            ("COUNT", 2.),
            ("COUNTA", 2.),
            ("PRODUCT", first * 2.),
            ("SUMSQ", first * first + 4.),
            ("AVERAGE", (first + 2.) / 2.),
        ] {
            // Excel reaches several sheets only through a written reference, never through a text.
            let value = match function {
                _ if source == DIRECT => Value::Number(n),
                "COUNT" => Value::Number(0.),
                "COUNTA" => Value::Number(1.),
                _ => Value::Error("#REF!".into()),
            };
            tests.push((format!("={function}({source})"), value));
        }
        let index = if source == DIRECT { "#VALUE!" } else { "#REF!" };
        tests.push((format!("=INDEX({source},1,1)"), Value::Error(index.into())));
        let missing = source.replace("S3", "S9");
        tests.push((format!("=SUM({missing})"), Value::Error("#REF!".into())));
    }
    tests
}

fn spanned(class: Conformance) -> Result<Vec<u8>> {
    let bytes = workbook(class)?;
    let book = part(&bytes, "links/a.xml")?.replace(
        r#"<sheetName val="Sheet1"/>"#,
        r#"<sheetName val="S1"/><sheetName val="S2"/><sheetName val="S3"/>"#,
    );
    let mut data = String::from("<x:sheetData>");
    for (i, (formula, _)) in formulas(1.).iter().enumerate() {
        let r = i + 1;
        let source = formula.strip_prefix('=').unwrap();
        data.push_str(&format!(
            r#"<x:row r="{r}"><x:c r="H{r}"><x:f>{source}</x:f></x:c></x:row>"#
        ));
    }
    data.push_str("</x:sheetData>");
    let sheet = part(&bytes, "grid/b.xml")?.replace("<x:sheetData/>", &data);
    with_parts(
        &bytes,
        &[
            ("links/a.xml", book.as_bytes()),
            ("grid/b.xml", sheet.as_bytes()),
        ],
    )
}

fn values(class: Conformance, first: &str) -> String {
    cache(class, first)
        .replace(r#"t="str""#, r#"t="n""#)
        .replace(
            "</sheetDataSet>",
            concat!(
                r#"<sheetData sheetId="1"><row r="1"><cell r="A1" t="n"><v>2</v></cell></row></sheetData>"#,
                r#"<sheetData sheetId="2"></sheetData></sheetDataSet>"#,
            ),
        )
}

fn calculate(calc: &mut Calculator, doc: &Document, snapshot: &Snapshot) -> Report {
    let context = Context {
        now: 45_123.75,
        seed: 31,
        cell_limit: 64,
    };
    let report = calc
        .calculate(doc, snapshot.version(), Command::Full, context)
        .unwrap();
    assert!(report.cycles.is_empty());
    report
}

fn verify(report: &Report, refreshed: Option<f64>) -> Result<()> {
    let snapshot = &report.snapshot;
    let sheet = snapshot.model().order()[1];
    let data = worksheet(snapshot.model(), sheet)?;
    let tests = formulas(refreshed.unwrap_or(1.));
    for (row, (source, expected)) in tests.iter().enumerate() {
        let at = CellAddress {
            table: sheet,
            row: row as u32,
            column: 7,
        };
        assert_eq!(
            data.formula(at.row, at.column),
            Some(source.as_str()),
            "{source}"
        );
        if refreshed.is_some() || source.contains("INDIRECT") {
            assert_eq!(report.failures.get(&at), None, "{source}");
            assert_eq!(snapshot.confirmed_result(at), Some(expected), "{source}");
        } else {
            assert_eq!(snapshot.confirmed_result(at), None, "{source}");
            assert_eq!(
                report.failures.get(&at),
                Some(&Failure::Unsupported("[]".into())),
                "{source}"
            );
        }
    }
    assert_eq!(
        report.failures.len(),
        if refreshed.is_none() {
            tests.len() / 2
        } else {
            0
        }
    );
    Ok(())
}

#[test]
fn explicit_external_refresh_reads_all_three_sheets_and_declines_single_area_index() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let bytes = spanned(class)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let links = session.external_links(&start)?;
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].part, "links/a.xml");
        assert_eq!(links[0].cache, Some(cache(class, "").as_bytes()));
        let mut calc = Calculator::default();
        let stale = calculate(&mut calc, doc, &start);
        verify(&stale, None)?;
        let grant = session.authorize_external(id, links[0].id)?;
        let xml = values(class, "1");
        let input = grant.update(stale.snapshot.version(), xml.as_bytes())?;
        let ready = calculate(&mut calc, doc, &input);
        verify(&ready, Some(1.))?;
        assert_eq!(
            session.external_links(&ready.snapshot)?[0].cache,
            Some(xml.as_bytes())
        );
        assert_eq!(session.external_links(&ready.snapshot)?[1].cache, None);
        let next = grant.update(ready.snapshot.version(), values(class, "10").as_bytes())?;
        let refreshed = calculate(&mut calc, doc, &next);
        verify(&refreshed, Some(10.))?;
        verify(&ready, Some(1.))?;
    }
    Ok(())
}

#[test]
fn reopening_saved_formula_and_sheet_caches_requires_fresh_authorization_even_for_identical_bytes()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = spanned(class)?;
        let xml = values(class, "1");
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let key = session.external_links(&base)?[0].id;
        let updated = session
            .authorize_external(id, key)?
            .update(base.version(), xml.as_bytes())?;
        let mut calc = Calculator::default();
        let ready = calculate(&mut calc, doc, &updated);
        verify(&ready, Some(1.))?;
        let saved = session.encode(&ready.snapshot, SaveTarget::NewFile)?;
        assert_eq!(part(&bytes, "links/b.xml")?, part(&saved, "links/b.xml")?);
        let link = part(&saved, "links/a.xml")?;
        assert!(link.contains(&xml));
        session.close(id)?;
        let id = session.open_bytes(&saved)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        let link = &session.external_links(&reopened)?[0];
        assert_eq!(link.cache, Some(xml.as_bytes()));
        let sheet = reopened.model().order()[1];
        for (row, (_, expected)) in formulas(1.).into_iter().enumerate() {
            let at = CellAddress {
                table: sheet,
                row: row as u32,
                column: 7,
            };
            assert_eq!(
                reopened.model().formula_cache(at),
                Some(&expected),
                "{at:?}"
            );
            assert_eq!(reopened.confirmed_result(at), None);
        }
        let stale = calculate(&mut calc, doc, &reopened);
        verify(&stale, None)?;
        let grant = session.authorize_external(id, link.id)?;
        let approved = grant.update(stale.snapshot.version(), xml.as_bytes())?;
        verify(&calculate(&mut calc, doc, &approved), Some(1.))?;
        verify(&stale, None)?;
    }
    Ok(())
}
