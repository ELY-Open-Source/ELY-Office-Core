use super::*;
use crate::xml;
use crate::{Conformance, DocumentApp, Package, Parts, opc, sheet::settings};
use eoc_model::DateSystem::{Excel1900, Excel1904};
use eoc_model::{CalculatedValue, CalculationSettings, Document, Snapshot};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::{edit, eval::Context, workbook::table};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const SHEET: &str = "xl/worksheets/sheet1.xml";
const CELLS: &str = r#"<c r="A1" x:t="n" t="d"><v>1904-01-02T12:00:00.000Z</v></c>
    <c r="B1" x:t="str" t="d"><f>A1+1</f><v xml:space="default">1904-01-03T12:00:00Z</v></c>
    <c r="C1" x:t="d"><v>1.25E+1</v></c><c r="D1" t="d"><v/></c>"#;

fn fixture(class: Conformance, date_system: DateSystem, cells: &str) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Table, class)?;
    let ns = class.sheet();
    parts.set(SHEET, format!(r#"<worksheet xmlns="{ns}" xmlns:x="urn:unknown"><sheetData><row r="1">{cells}</row></sheetData></worksheet>"#))?;
    settings::write(
        &mut parts,
        CalculationSettings {
            date_system,
            ..Default::default()
        },
    )?;
    Ok(parts)
}

fn at(snapshot: &Snapshot, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column,
    }
}

fn check(snapshot: &Snapshot, system: DateSystem, serial: f64) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.calculation_settings().date_system, system);
    let values = table(model, at(snapshot, 0).table)?;
    assert_eq!(values.value(0, 0), CellValue::Number(serial));
    assert_eq!(values.value(0, 1), CellValue::Formula("=A1+1".into()));
    assert_eq!(values.value(0, 2), CellValue::Number(12.5));
    assert_eq!(values.value(0, 3), CellValue::Blank);
    assert_eq!(
        model.formula_cache(at(snapshot, 1)),
        Some(&CalculatedValue::Number(serial + 1.0))
    );
    assert_eq!(snapshot.confirmed_result(at(snapshot, 1)), None);
    Ok(())
}

fn calculate(doc: &Document, before: &Snapshot, expected: f64) -> Snapshot {
    let report = Calculator::default()
        .calculate(
            doc,
            before.version(),
            Command::Full,
            Context {
                now: 45_123.0,
                seed: 57,
                cell_limit: 64,
            },
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        report.snapshot.confirmed_result(at(before, 1)),
        Some(&CalculatedValue::Number(expected))
    );
    report.snapshot
}

#[test]
fn civil_days_and_fractional_times_do_not_accept_excel_display_labels() -> Result<()> {
    assert_eq!(date("1900-02-28", Excel1900)?, 59.);
    assert_eq!(date("1900-03-01", Excel1900)?, 61.);
    assert_eq!(date("1904-01-01", Excel1904)?, 0.);
    assert_eq!(date("1904-02-29T06:00:00Z", Excel1904)?, 59.25);
    assert_eq!(date("1904-01-01T00:00:00.125", Excel1904)?, 0.125 / 86400.);
    assert_eq!(write(0., Excel1900)?, "1899-12-31");
    assert_eq!(write(60., Excel1900), Err(Error::Unrepresentable));
    assert_eq!(write(60., Excel1904)?, "1904-03-01");
    for text in [
        "1900-01-00",
        "1900-02-29",
        "1900-02-29T01:02:03Z",
        "2000-13-01",
        "2026-02-29",
        "2026-01-01T24:00:00",
        "2026-01-01T00:61:00",
        "2026-01-01T00:00:00.Z",
    ] {
        assert_eq!(date(text, Excel1900), Err(Error::InvalidXml));
    }
    assert_eq!(
        date("2026-01-01T00:00:00+01:00", Excel1900),
        Err(Error::Unsupported)
    );
    Ok(())
}

#[test]
fn typed_dates_recalculate_as_numbers_and_keep_untouched_xml() -> Result<()> {
    for class in CLASSES {
        for (system, serial) in [(Excel1900, 1463.5), (Excel1904, 1.5)] {
            let input = fixture(class, system, CELLS)?;
            let (pkg, doc) = Package::open(&input.encode()?)?;
            let before = doc.snapshot()?;
            check(&before, system, serial)?;
            let computed = calculate(&doc, &before, serial + 1.);
            assert_eq!(
                Parts::read(&pkg.encode(&computed)?)?.text(SHEET)?,
                input.text(SHEET)?
            );
            let edited = doc.edit(computed.version(), |tx| {
                edit::set_value(tx, at(&before, 0), CellValue::Number(serial + 2.))
            })?;
            let recomputed = calculate(&doc, &edited, serial + 3.);
            let encoded = pkg.encode(&recomputed)?;
            let output = Parts::read(&encoded)?;
            let expected = input
                .text(SHEET)?
                .replace("1904-01-02T12:00:00.000Z", "1904-01-04T12:00:00")
                .replace("1904-01-03T12:00:00Z", "1904-01-05T12:00:00");
            assert_eq!(output.text(SHEET)?, expected);
            check(&Package::open(&encoded)?.1.snapshot()?, system, serial + 2.)?;
        }
    }
    Ok(())
}

fn switch(doc: &Document, target: DateSystem) -> Result<Snapshot> {
    let current = doc.snapshot()?;
    let mut settings = current.model().calculation_settings();
    settings.date_system = target;
    Ok(doc.edit(current.version(), |tx| {
        tx.set_calculation_settings(settings)
    })?)
}

#[test]
fn formula_edits_remove_the_old_iso_cache_and_recompute_with_the_workbook_calendar() -> Result<()> {
    for class in CLASSES {
        let cells = r#"<c r="A1" t="d"><v>1904-01-02</v></c><c r="B1" x:t="n" t="d"><f>A1+1</f><v>1904-01-03</v></c>"#;
        let input = fixture(class, Excel1904, cells)?;
        let (pkg, doc) = Package::open(&input.encode()?)?;
        let before = doc.snapshot()?;
        let edited = doc.edit(before.version(), |tx| {
            edit::set_value(tx, at(&before, 1), CellValue::Formula("=A1+2".into()))
        })?;
        let pending = Parts::read(&pkg.encode(&edited)?)?;
        assert!(
            pending
                .text(SHEET)?
                .contains(r#"x:t="n" t="d"><f>A1+2</f></c>"#)
        );
        let calculated = calculate(&doc, &edited, 3.);
        let bytes = pkg.encode(&calculated)?;
        let out = Parts::read(&bytes)?;
        let source = xml::parse(out.text(SHEET)?)?;
        let cell = source
            .descendants()
            .find(|n| n.attribute("r") == Some("B1"))
            .unwrap();
        assert_eq!(strings::kind(cell), "d");
        assert_eq!(cell.attribute(("urn:unknown", "t")), Some("n"));
        assert_eq!(child(cell, "v")?.unwrap().text(), Some("1904-01-04"));
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        assert_eq!(
            reopened.model().formula_cache(at(&reopened, 1)),
            Some(&CalculatedValue::Number(3.))
        );
        assert_eq!(reopened.confirmed_result(at(&reopened, 1)), None);
    }
    Ok(())
}

#[test]
fn epoch_switch_changes_only_the_iso_day_for_literals_and_formula_caches() -> Result<()> {
    for class in CLASSES {
        let input = fixture(class, Excel1904, CELLS)?;
        let (pkg, doc) = Package::open(&input.encode()?)?;
        let changed = switch(&doc, Excel1900)?;
        let bytes = pkg.encode(&changed)?;
        let marked = input
            .text(SHEET)?
            .replace("<f>A1+1</f>", r#"<f ca="1">A1+1</f>"#);
        assert_eq!(
            Parts::read(&bytes)?.text(SHEET)?,
            marked
                .replace("1904-01-02", "1900-01-01")
                .replace("1904-01-03", "1900-01-02")
        );
        let (pkg, doc) = Package::open(&bytes)?;
        let saved = doc.snapshot()?;
        check(&saved, Excel1900, 1.5)?;
        assert_eq!(
            saved.calculation_state(at(&saved, 1)),
            eoc_model::CalculationState::Stale
        );
        let reverted = switch(&doc, Excel1904)?;
        let back = pkg.encode(&reverted)?;
        assert_eq!(Parts::read(&back)?.text(SHEET)?, marked);
        let saved = Package::open(&back)?.1.snapshot()?;
        check(&saved, Excel1904, 1.5)?;
        assert_eq!(
            saved.calculation_state(at(&saved, 1)),
            eoc_model::CalculationState::Stale
        );
    }
    Ok(())
}

#[test]
fn concurrent_value_and_epoch_changes_encode_the_target_serial_once() -> Result<()> {
    for class in CLASSES {
        let input = fixture(class, Excel1900, CELLS)?;
        let (pkg, doc) = Package::open(&input.encode()?)?;
        let before = doc.snapshot()?;
        let mut settings = before.model().calculation_settings();
        settings.date_system = Excel1904;
        let edited = doc.edit(before.version(), |tx| {
            tx.set_calculation_settings(settings)?;
            edit::set_value(tx, at(&before, 0), CellValue::Number(60.))
        })?;
        let recomputed = calculate(&doc, &edited, 61.);
        let bytes = pkg.encode(&recomputed)?;
        let out = Parts::read(&bytes)?;
        assert!(out.text(SHEET)?.contains("<v>1904-03-01</v>"));
        assert!(out.text(SHEET)?.contains(">1904-03-02</v>"));
        check(&Package::open(&bytes)?.1.snapshot()?, Excel1904, 60.)?;
    }
    Ok(())
}

#[test]
fn unrepresentable_epoch_and_locked_source_fail_without_touching_original() -> Result<()> {
    for class in CLASSES {
        for protected in [false, true] {
            let cells = if protected {
                CELLS
            } else {
                r#"<c r="A1" t="d"><v>1904-03-01</v></c>"#
            };
            let mut input = fixture(class, Excel1904, cells)?;
            if protected {
                input.set(
                    SHEET,
                    input.text(SHEET)?.replace(
                        "</worksheet>",
                        r#"<sheetProtection sheet="1"/></worksheet>"#,
                    ),
                )?;
            }
            let (pkg, doc) = Package::open(&input.encode()?)?;
            let original = doc.snapshot()?;
            let result = switch(&doc, Excel1900).and_then(|changed| pkg.encode(&changed));
            if protected {
                assert!(matches!(
                    result,
                    Err(Error::Model(_) | Error::Unrepresentable)
                ));
            } else {
                assert_eq!(result, Err(Error::Unrepresentable));
            }
            assert_eq!(
                Parts::read(&pkg.encode(&original)?)?.text(SHEET)?,
                input.text(SHEET)?
            );
        }
    }
    Ok(())
}
