use super::*;
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::Context,
    workbook::table,
};
use eoc_model::{
    CalculatedValue as Value, CalculationSettings, CellAddress as A, CellValue, Document,
    PrecisionLoss,
};

const CONTEXT: Context = Context {
    now: 45_030.25,
    seed: 11,
    cell_limit: 100,
};
fn calculate(doc: &Document, calc: &mut Calculator) -> Result<Snapshot> {
    let result = calc
        .calculate(doc, doc.snapshot()?.version(), Command::Edit, CONTEXT)
        .unwrap();
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    Ok(result.snapshot)
}
fn addresses(snapshot: &Snapshot) -> [A; 4] {
    let sheet = snapshot.model().order()[0];
    std::array::from_fn(|column| A {
        table: sheet,
        row: 0,
        column: column as u32,
    })
}

fn check_bytes(bytes: &[u8], format: FileFormat, expected: [f64; 3], full: bool) -> Result<()> {
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(format));
    let base = doc.snapshot()?;
    let [a, b, c, _] = addresses(&base);
    let sheet = table(base.model(), a.table)?;
    assert_eq!(base.model().calculation_settings().full_precision, full);
    assert_eq!(
        sheet.value(0, 0),
        CellValue::Number(expected[0]),
        "{format:?}"
    );
    assert_eq!(
        sheet.value(0, 3),
        CellValue::Text("000123456789012345678901".to_string())
    );
    for (cell, n) in [(b, expected[1]), (c, expected[2])] {
        assert_eq!(
            base.model().formula_cache(cell),
            Some(&Value::Number(n)),
            "{format:?} {cell:?}"
        );
        assert_eq!(base.confirmed_result(cell), None);
    }
    let fresh = calculate(&doc, &mut Calculator::default())?;
    assert_eq!(fresh.confirmed_result(b), Some(&Value::Number(expected[1])));
    assert_eq!(fresh.confirmed_result(c), Some(&Value::Number(expected[2])));
    Ok(())
}

#[test]
fn displayed_precision_requires_a_live_preview_and_changes_storage_and_downstream_math()
-> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let [a, b, c, d] = addresses(&base);
        let mut calc = Calculator::default();
        let raw = doc.edit(base.version(), |tx| {
            set_value(tx, a, CellValue::Number(1.235))?;
            set_number_format(tx, a, Some("0.00".into()))?;
            set_value(tx, b, CellValue::Formula("=A1/2".to_string()))?;
            set_number_format(tx, b, Some("0.0".into()))?;
            set_value(tx, c, CellValue::Formula("=B1*10".to_string()))?;
            set_value(tx, d, CellValue::Text("000123456789012345678901".into()))
        })?;
        let old = raw.preview_display_precision()?;
        let measured = calculate(doc, &mut calc)?;
        assert_eq!(
            measured.confirmed_result(b),
            Some(&Value::Number(1.235 / 2.0))
        );
        assert!(matches!(
            old.confirm(doc),
            Err(ModelError::StaleCalculation { .. })
        ));
        assert_eq!(
            doc.edit(measured.version(), |tx| tx.set_calculation_settings(
                CalculationSettings {
                    full_precision: false,
                    ..tx.model().calculation_settings()
                }
            ))
            .err(),
            Some(ModelError::PrecisionConfirmationRequired)
        );
        let pending = measured.preview_display_precision()?;
        assert_eq!(
            pending.losses(),
            &[PrecisionLoss {
                address: a,
                original: 1.235,
                stored: 1.24
            }]
        );
        assert_eq!(pending.formulas_to_recalculate(), 2);
        assert_eq!(doc.snapshot()?.version(), measured.version());
        let enabled = pending.confirm(doc)?;
        assert_eq!(enabled.confirmed_result(c), None);
        assert!(!enabled.model().calculation_settings().full_precision);
        assert_eq!(
            table(enabled.model(), a.table)?.value(0, 0),
            CellValue::Number(1.24)
        );
        let rounded = calculate(doc, &mut calc)?;
        assert_eq!(rounded.confirmed_result(b), Some(&Value::Number(0.6)));
        assert_eq!(rounded.confirmed_result(c), Some(&Value::Number(6.)));
        let saved = session.encode(&rounded, SaveTarget::NewFile)?;
        check_bytes(&saved, format, [1.24, 0.6, 6.], false)?;
        let undone = doc.undo(rounded.version())?;
        assert!(undone.model().calculation_settings().full_precision);
        assert_eq!(
            table(undone.model(), a.table)?.value(0, 0),
            CellValue::Number(1.235)
        );
        let redone = doc.redo(undone.version())?;
        assert_eq!(
            table(redone.model(), a.table)?.value(0, 0),
            CellValue::Number(1.24)
        );
        let id = session.open_bytes(&saved)?;
        let loaded = session.document(id)?;
        let mut calc = Calculator::default();
        let s = calculate(loaded, &mut calc)?;
        let [a, b, c, _] = addresses(&s);
        let edited = loaded.edit(s.version(), |tx| {
            set_number_format(tx, b, Some("0.00".into()))
        })?;
        assert_eq!(edited.confirmed_result(c), None);
        let result = calculate(loaded, &mut calc)?;
        check_bytes(
            &session.encode(&result, SaveTarget::NewFile)?,
            format,
            [1.24, 0.62, 6.2],
            false,
        )?;
        let changed = loaded.edit(result.version(), |tx| {
            set_number_format(tx, a, Some("0.0".into()))?;
            set_number_format(tx, b, Some("0.0".into()))
        })?;
        assert_eq!(
            table(changed.model(), a.table)?.value(0, 0),
            CellValue::Number(1.2)
        );
        let after = calculate(loaded, &mut calc)?;
        let disabled = loaded.edit(after.version(), |tx| {
            tx.set_calculation_settings(CalculationSettings {
                full_precision: true,
                ..tx.model().calculation_settings()
            })
        })?;
        assert_eq!(
            table(disabled.model(), a.table)?.value(0, 0),
            CellValue::Number(1.2)
        );
        let ready = calculate(loaded, &mut calc)?;
        check_bytes(
            &session.encode(&ready, SaveTarget::NewFile)?,
            format,
            [1.2, 0.6, 6.],
            true,
        )?;
    }
    Ok(())
}

#[test]
fn changing_a_formula_format_expires_the_anchor_and_its_users_before_recalculation() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let document = session.document(id)?;
        let base = document.snapshot()?;
        let [a, b, c, _] = addresses(&base);
        let raw = document.edit(base.version(), |tx| {
            set_value(tx, a, CellValue::Formula("=1/8".into()))?;
            set_number_format(tx, a, Some("0.0".into()))?;
            set_value(tx, b, CellValue::Formula("=A1*10".into()))?;
            set_value(tx, c, CellValue::Formula("=4+3".into()))
        })?;
        raw.preview_display_precision()?.confirm(document)?;
        let calculated = calculate(document, &mut Calculator::default())?;
        let stored = session.encode(&calculated, SaveTarget::NewFile)?;
        let id = session.open_bytes(&stored)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let [a, b, c, _] = addresses(&base);
        for (at, expected) in [(a, 0.1), (b, 1.), (c, 7.)] {
            assert_eq!(
                base.model().formula_cache(at),
                Some(&Value::Number(expected))
            );
        }
        let edited = doc.edit(base.version(), |tx| {
            set_number_format(tx, a, Some("0.00".into()))
        })?;
        assert_eq!(
            eoc::table::calculation::stale_caches(base.model(), &edited)?,
            [a, b].into()
        );
        let bytes = session.encode(&edited, SaveTarget::NewFile)?;
        let (_, reopened) = Package::open(&bytes)?;
        let saved = reopened.snapshot()?;
        let [x, y, z, _] = addresses(&saved);
        if matches!(format, Ods(_)) {
            assert_eq!(saved.model().formula_cache(x), None);
            assert_eq!(saved.model().formula_cache(y), None);
        } else {
            assert!(saved.model().calculation_settings().full_calc_on_load);
        }
        assert_eq!(saved.model().formula_cache(z), Some(&Value::Number(7.)));
        let final_state = calculate(&reopened, &mut Calculator::default())?;
        assert_eq!(final_state.confirmed_result(x), Some(&Value::Number(0.13)));
        assert_eq!(final_state.confirmed_result(y), Some(&Value::Number(1.3)));
        let restored = doc.undo(edited.version())?;
        assert!(eoc::table::calculation::stale_caches(base.model(), &restored)?.is_empty());
        let off = doc.edit(restored.version(), |tx| {
            tx.set_calculation_settings(CalculationSettings {
                full_precision: true,
                ..tx.model().calculation_settings()
            })
        })?;
        assert_eq!(
            eoc::table::calculation::stale_caches(base.model(), &off)?,
            [a, b, c].into()
        );
    }
    Ok(())
}

#[test]
fn imported_extra_digits_are_preserved_until_a_precision_dependent_edit() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let [a, b, _, _] = addresses(&base);
        let raw = doc.edit(base.version(), |tx| {
            set_value(tx, a, CellValue::Number(2.56))?;
            set_number_format(tx, a, Some("0.00".into()))?;
            set_value(tx, b, CellValue::Formula("=A1*100".into()))
        })?;
        let enabled = raw.preview_display_precision()?.confirm(doc)?;
        let bytes = session.encode(&enabled, SaveTarget::NewFile)?;
        let path = if matches!(format, Ods(_)) {
            "content.xml"
        } else {
            "xl/worksheets/sheet1.xml"
        };
        let original = part(&bytes, path)?;
        let xml = original.replace("2.56", "2.56499");
        assert_ne!(xml, original);
        let input = with_parts(&bytes, &[(path, xml.as_bytes())])?;
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let [a, b, _, d] = addresses(&base);
        assert!(!base.model().calculation_settings().full_precision);
        assert_eq!(
            table(base.model(), a.table)?.value(0, 0),
            CellValue::Number(2.56499)
        );
        let mut calc = Calculator::default();
        let first = calculate(doc, &mut calc)?;
        assert_eq!(first.confirmed_result(b), Some(&Value::Number(256.)));
        let unrelated = doc.edit(first.version(), |tx| {
            set_value(tx, d, CellValue::Boolean(true))
        })?;
        let saved = session.encode(&unrelated, SaveTarget::NewFile)?;
        assert!(part(&saved, path)?.contains("2.56499"));
        let rounded = doc.edit(unrelated.version(), |tx| {
            set_number_format(tx, a, Some("0.0".into()))
        })?;
        assert_eq!(
            table(rounded.model(), a.table)?.value(0, 0),
            CellValue::Number(2.6)
        );
        let ready = calculate(doc, &mut calc)?;
        assert_eq!(ready.confirmed_result(b), Some(&Value::Number(260.)));
        let saved = session.encode(&ready, SaveTarget::NewFile)?;
        let (_, read) = Package::open(&saved)?;
        let loaded = read.snapshot()?;
        let [a, b, _, _] = addresses(&loaded);
        assert_eq!(
            table(loaded.model(), a.table)?.value(0, 0),
            CellValue::Number(2.6)
        );
        assert_eq!(loaded.model().formula_cache(b), Some(&Value::Number(260.)));
    }
    Ok(())
}
