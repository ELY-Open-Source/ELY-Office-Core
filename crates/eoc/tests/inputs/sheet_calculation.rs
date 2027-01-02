use super::*;
use eoc::chart;
use eoc::model::{
    CalculatedValue::{self, Boolean, Number, Text},
    CellAddress, CellRange, CellValue, Chart, ChartKind, Document, Series,
};
use eoc::table::{
    calculation::{Calculator, Command, Mode},
    edit,
    eval::Context,
    workbook,
};

const NOW: Context = Context {
    now: 45_123.75,
    seed: 31,
    cell_limit: 64,
};
const LINK: &str = "rId31";

fn address(sheet: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table: sheet,
        row: 0,
        column,
    }
}

fn range(sheet: ObjectId, column: u32) -> CellRange {
    CellRange {
        table: sheet,
        first_row: 0,
        first_column: column,
        row_count: 1,
        column_count: 1,
    }
}

fn calculate(calc: &mut Calculator, doc: &Document, base: &Snapshot, command: Command) -> Snapshot {
    let report = calc.calculate(doc, base.version(), command, NOW).unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report.snapshot
}

fn inputs(doc: &Document) -> Result<Snapshot> {
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    Ok(doc.edit(blank.version(), |tx| {
        edit::set_value(tx, address(sheet, 0), CellValue::Number(3.0))?;
        for (i, formula) in ["=A1*2", r#"="A"&A1"#, "=B1=6", r#"="""#]
            .into_iter()
            .enumerate()
        {
            edit::set_value(
                tx,
                address(sheet, i as u32 + 1),
                CellValue::Formula(formula.into()),
            )?;
        }
        Ok(())
    })?)
}

fn cached_values(snapshot: &Snapshot, input: u32) -> Result<()> {
    let model = snapshot.model();
    let sheet = model.order()[0];
    let cells = workbook::table(model, sheet)?;
    assert_eq!(cells.formula(0, 1), Some("=A1*2"));
    assert_eq!(cells.value(0, 0), CellValue::Number(f64::from(input)));
    for (column, expected) in [
        (1, Number(f64::from(input * 2))),
        (2, Text(format!("A{input}"))),
        (3, Boolean(input == 3)),
        (4, Text(String::new())),
    ] {
        let cell = address(sheet, column);
        assert_eq!(model.formula_cache(cell), Some(&expected));
        assert_eq!(snapshot.confirmed_result(cell), None);
        assert_eq!(snapshot.result(cell), None);
    }
    Ok(())
}

fn chart_for(sheet: ObjectId) -> Chart {
    let mut series = Series::new(String::new(), ChartKind::Column, range(sheet, 1));
    series.name_cell = Some(address(sheet, 2));
    Chart::new("X & Y < 8".into(), vec![series])
}

#[test]
fn six_profiles_reopen_calculated_numbers_booleans_text_and_empty_strings_as_caches() -> Result<()>
{
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let edited = inputs(doc)?;
        let mut calc = Calculator::default();
        let ready = calculate(&mut calc, doc, &edited, Command::Full);
        let before = session.encode(&ready, SaveTarget::NewFile)?;
        let sheet = edited.model().order()[0];
        let changed = doc.edit(ready.version(), |tx| {
            edit::set_value(tx, address(sheet, 0), CellValue::Number(7.0))
        })?;
        assert_eq!(changed.confirmed_result(address(sheet, 1)), None);
        let next = calculate(&mut calc, doc, &changed, Command::Edit);
        assert_eq!(
            next.confirmed_result(address(sheet, 1)),
            Some(&Number(14.0))
        );
        assert_eq!(
            ready.confirmed_result(address(sheet, 1)),
            Some(&Number(6.0))
        );
        let bytes = session.encode(&next, SaveTarget::NewFile)?;
        session.close(id)?;
        let id = session.open_bytes(&before)?;
        cached_values(&session.document(id)?.snapshot()?, 3)?;
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        cached_values(&reopened, 7)?;
        let confirmed = calculate(&mut Calculator::default(), doc, &reopened, Command::Rebuild);
        assert_eq!(confirmed.calculated_cells().count(), 0);
        assert_eq!(confirmed.pending_formulas().count(), 0);
        assert!(!doc.needs_write(&confirmed)?);
    }
    Ok(())
}

#[test]
fn pending_results_never_replace_native_caches_as_current_values() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = inputs(doc)?;
        let saved = calculate(&mut Calculator::default(), doc, &base, Command::Full);
        let bytes = session.encode(&saved, SaveTarget::NewFile)?;
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        let sheet = reopened.model().order()[0];
        let mut calc = Calculator::default();
        let ready = calculate(&mut calc, doc, &reopened, Command::Full);
        let changed = doc.edit(ready.version(), |tx| {
            edit::set_value(tx, address(sheet, 0), CellValue::Number(4.0))
        })?;
        let recalculated = calculate(&mut calc, doc, &changed, Command::Edit);
        assert_eq!(
            recalculated.confirmed_result(address(sheet, 1)),
            Some(&Number(8.0))
        );
        let changed = doc.edit(recalculated.version(), |tx| {
            edit::set_value(tx, address(sheet, 0), CellValue::Number(5.0))
        })?;
        calc.mode_override = Some(Mode::Manual);
        let pending = calculate(&mut calc, doc, &changed, Command::Edit);
        assert_eq!(pending.confirmed_result(address(sheet, 1)), None);
        assert!(pending.pending_formulas().any(|at| at == address(sheet, 1)));
        let deferred = session.encode(&pending, SaveTarget::NewFile)?;
        let (_, reopened) = Package::open(&deferred)?;
        let snapshot = reopened.snapshot()?;
        let original = snapshot.model().order()[0];
        assert_eq!(
            workbook::table(snapshot.model(), original)?.formula(0, 1),
            Some("=A1*2")
        );
        let cache = snapshot.model().formula_cache(address(original, 1));
        if matches!(format, Xlsx(_)) {
            assert_eq!(cache, Some(&Number(6.0)));
            let workbook = part(&deferred, "xl/workbook.xml")?;
            assert!(workbook.contains(r#"fullCalcOnLoad="1""#));
        } else {
            assert_eq!(cache, None);
        }
        let current = calculate(&mut calc, doc, &pending, Command::Recalculate);
        let (_, reopened) = Package::open(&session.encode(&current, SaveTarget::NewFile)?)?;
        cached_values(&reopened.snapshot()?, 5)?;
    }
    Ok(())
}

fn check_chart(snapshot: &Snapshot, chart: ObjectId, n: u32) -> Result<()> {
    let data = snapshot.chart_data(chart)?;
    assert_eq!(data.version, snapshot.version());
    assert_eq!(data.series[0].name, format!("A{n}"));
    assert_eq!(data.series[0].values, [Some(f64::from(n * 2))]);
    Ok(())
}

#[test]
fn an_embedded_chart_and_its_workbook_publish_the_same_calculation_round() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Xlsx(class))?;
        let doc = session.document(id)?;
        let base = inputs(doc)?;
        let sheet = base.model().order()[0];
        let source = doc.edit(base.version(), |tx| {
            tx.insert(Object::Chart(chart_for(sheet)))?;
            Ok(())
        })?;
        let chart = source.model().order()[1];
        let ready = calculate(&mut Calculator::default(), doc, &source, Command::Full);
        check_chart(&ready, chart, 3)?;
        let (xml, book) = session.encode_embedded_chart(&ready, chart, LINK)?;
        assert!(xml.contains("<c:v>A3</c:v>") && xml.contains("<c:v>6</c:v>"));
        session.close(id)?;
        let (id, chart) = session.open_embedded_chart(&xml, &book, LINK)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        cached_values(&initial, 3)?;
        let sheet = initial.model().order()[0];
        let unconfirmed = ModelError::UnconfirmedCell(address(sheet, 2));
        assert_eq!(initial.chart_data(chart), Err(unconfirmed));
        let mut calc = Calculator::default();
        let ready = calculate(&mut calc, doc, &initial, Command::Full);
        check_chart(&ready, chart, 3)?;
        let changed = doc.edit(ready.version(), |tx| {
            edit::set_value(tx, address(sheet, 0), CellValue::Number(7.0))
        })?;
        assert_eq!(
            session.encode_embedded_chart(&changed, chart, LINK),
            Err(Error::Model(unconfirmed))
        );
        let updated = calculate(&mut calc, doc, &changed, Command::Edit);
        check_chart(&updated, chart, 7)?;
        let (chart_xml, data) = session.encode_embedded_chart(&updated, chart, LINK)?;
        assert!(chart_xml.contains("<c:v>A7</c:v>") && chart_xml.contains("<c:v>14</c:v>"));
        assert!(!chart_xml.contains("<c:v>6</c:v>"));
        let (id, key) = session.open_embedded_chart(&chart_xml, &data, LINK)?;
        let doc = session.document(id)?;
        let fresh = doc.snapshot()?;
        cached_values(&fresh, 7)?;
        let ready = calculate(&mut Calculator::default(), doc, &fresh, Command::Rebuild);
        check_chart(&ready, key, 7)?;
    }
    Ok(())
}

fn local_cache(xml: &str, name: &str, value: &str) -> Result<()> {
    const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
    const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
    const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
    let doc = roxmltree::Document::parse(xml).map_err(|_| Error::InvalidXml)?;
    let mut cells = doc
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-cell")));
    let header = cells.next().ok_or(Error::InvalidXml)?;
    let number = cells.next().ok_or(Error::InvalidXml)?;
    assert_eq!(header.attribute((OFFICE, "value-type")), Some("string"));
    assert_eq!(number.attribute((OFFICE, "value-type")), Some("float"));
    assert_eq!(number.attribute((OFFICE, "value")), Some(value));
    for (cell, expected) in [(header, name), (number, value)] {
        let p = cell
            .children()
            .find(|n| n.has_tag_name((TEXT, "p")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(p.text(), Some(expected));
    }
    assert!(cells.next().is_none());
    Ok(())
}

#[test]
fn odf_chart_local_tables_require_confirmed_cells_after_the_workbook_reopens() -> Result<()> {
    for format in formats() {
        let Ods(version) = format else { continue };
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = inputs(doc)?;
        let current = calculate(&mut Calculator::default(), doc, &base, Command::Full);
        let data = session.encode(&current, SaveTarget::NewFile)?;
        session.close(id)?;
        let id = session.open_bytes(&data)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let source = doc.edit(initial.version(), |tx| {
            tx.insert(Object::Chart(chart_for(sheet)))?;
            Ok(())
        })?;
        let key = source.model().order()[1];
        let binding = [(sheet, "Sheet1")];
        assert_eq!(
            chart::write_odf(&source, key, &binding, version),
            Err(Error::Model(ModelError::UnconfirmedCell(address(sheet, 2)))),
        );
        let mut calc = Calculator::default();
        let ready = calculate(&mut calc, doc, &source, Command::Full);
        let before = chart::write_odf(&ready, key, &binding, version)?;
        local_cache(&before, "A3", "6")?;
        let changed = doc.edit(ready.version(), |tx| {
            edit::set_value(tx, address(sheet, 0), CellValue::Number(7.0))
        })?;
        let ready = calculate(&mut calc, doc, &changed, Command::Edit);
        check_chart(&ready, key, 7)?;
        let after = chart::write_odf(&ready, key, &binding, version)?;
        local_cache(&after, "A7", "14")?;
        let reopened = chart::read_odf(&after, &binding)?;
        assert_eq!(reopened.series[0].name, "A7");
        assert_eq!(reopened.series[0].values, Some(range(sheet, 1)));
    }
    Ok(())
}

#[test]
fn arrays_reopen_with_caches_and_shrink_without_overwriting_neighbors() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let owner = address(sheet, 0);
        let neighbor = address(sheet, 2);
        let edited = doc.edit(initial.version(), |tx| {
            edit::set_value(tx, owner, CellValue::Formula("={1,2;3,4}".into()))?;
            edit::set_value(tx, neighbor, CellValue::Text("00123".into()))
        })?;
        let mut calc = Calculator::default();
        let array = calculate(&mut calc, doc, &edited, Command::Full);
        let span = CellRange {
            row_count: 2,
            column_count: 2,
            ..range(sheet, 0)
        };
        assert_eq!(array.spill(owner), Some(span));
        let last = CellAddress {
            table: sheet,
            row: 1,
            column: 1,
        };
        assert_eq!(array.confirmed_result(last), Some(&Number(4.0)));
        let bytes = session.encode(&array, SaveTarget::NewFile)?;
        let (_, reopened) = Package::open(&bytes)?;
        let loaded = reopened.snapshot()?;
        let id = loaded.model().order()[0];
        let tab = workbook::table(loaded.model(), id)?;
        assert_eq!(tab.value(0, 2), CellValue::Text("00123".into()));
        assert_eq!(
            tab.formula_region(1, 1).unwrap().range(id),
            CellRange { table: id, ..span }
        );
        let refreshed = calculate(
            &mut Calculator::default(),
            &reopened,
            &loaded,
            Command::Full,
        );
        for row in 0..2 {
            for column in 0..2 {
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let expected = Number(f64::from(row * 2 + column + 1));
                assert_eq!(loaded.model().formula_cache(at), Some(&expected));
                assert_eq!(refreshed.confirmed_result(at), Some(&expected));
            }
        }
        assert_eq!(doc.snapshot()?.version(), array.version());
        assert_eq!(array.confirmed_result(last), Some(&Number(4.0)));
        let changed = doc.edit(array.version(), |tx| {
            edit::set_value(tx, owner, CellValue::Formula("=1+2".into()))
        })?;
        let scalar = calculate(&mut calc, doc, &changed, Command::Edit);
        assert_eq!(scalar.spill(owner), None);
        assert_eq!(scalar.result(last), None);
        let bytes = session.encode(&scalar, SaveTarget::NewFile)?;
        let (_, doc) = Package::open(&bytes)?;
        let saved = doc.snapshot()?;
        let sheet = saved.model().order()[0];
        let table = workbook::table(saved.model(), sheet)?;
        assert_eq!(
            saved.model().formula_cache(address(sheet, 0)),
            Some(&CalculatedValue::Number(3.0))
        );
        assert_eq!(table.value(0, 2), CellValue::Text("00123".into()));
        for (r, c) in [(1, 0), (1, 1), (0, 1)] {
            assert_eq!(table.value(r, c), CellValue::Blank);
        }
    }
    Ok(())
}

#[test]
fn direct_confirmation_equal_to_the_source_cache_expires_on_edit() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = inputs(doc)?;
        let initial = calculate(&mut Calculator::default(), doc, &base, Command::Full);
        let bytes = session.encode(&initial, SaveTarget::NewFile)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let formula = address(sheet, 1);
        let current = doc.publish_calculation(
            doc.begin_calculation(before.version())?,
            [(formula, Number(6.0))],
        )?;
        assert_eq!(current.calculated_cells().count(), 0);
        assert!(!doc.needs_write(&current)?);
        let changed = doc.edit(current.version(), |tx| {
            edit::set_value(tx, address(sheet, 0), CellValue::Number(4.0))
        })?;
        assert_eq!(changed.confirmed_result(formula), None);
        assert_eq!(changed.pending_formulas().collect::<Vec<_>>(), [formula]);
        let saved = session.encode(&changed, SaveTarget::NewFile)?;
        if matches!(format, Xlsx(_)) {
            assert!(part(&saved, "xl/workbook.xml")?.contains(r#"fullCalcOnLoad="1""#));
        } else {
            let (_, doc) = Package::open(&saved)?;
            let after = doc.snapshot()?;
            let sheet = after.model().order()[0];
            assert_eq!(after.model().formula_cache(address(sheet, 1)), None);
            assert_eq!(
                after.model().formula_cache(address(sheet, 4)),
                Some(&Text(String::new()))
            );
        }
    }
    Ok(())
}
