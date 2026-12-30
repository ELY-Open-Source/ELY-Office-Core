use super::*;
use eoc::model::{
    CalculatedValue::{self, Number, Text},
    CalculationMode, CalculationSettings, CellAddress, CellValue, DateSystem, Document,
};
use eoc::table::{
    calculation::{Calculator, Command, Stop},
    edit,
    eval::Context,
    workbook,
};

const CONTEXT: Context = Context {
    now: 60.75,
    seed: 57,
    cell_limit: 128,
};
const MARCH: DateSystem = DateSystem::Odf {
    year: 2000,
    month: 3,
    day: 1,
};
const JANUARY: DateSystem = DateSystem::Odf {
    year: 1904,
    month: 1,
    day: 1,
};

fn path(format: FileFormat) -> &'static str {
    match format {
        Xlsx(_) => "xl/workbook.xml",
        Ods(_) => "content.xml",
        _ => unreachable!(),
    }
}

fn cell(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn source_settings(format: FileFormat) -> CalculationSettings {
    let iteration = CalculationSettings {
        iterate: true,
        iterate_count: 17,
        iterate_delta: 0.125,
        ..Default::default()
    };
    match format {
        Xlsx(_) => CalculationSettings {
            date_system: DateSystem::Excel1904,
            mode: CalculationMode::Manual,
            calc_id: Some(31),
            calc_on_save: false,
            full_calc_on_load: true,
            force_full_calc: true,
            ..iteration
        },
        Ods(_) => CalculationSettings {
            date_system: MARCH,
            ..iteration
        },
        _ => unreachable!(),
    }
}

fn target_settings(format: FileFormat) -> CalculationSettings {
    let settings = CalculationSettings {
        iterate_count: 41,
        iterate_delta: 0.03125,
        ..Default::default()
    };
    match format {
        Xlsx(_) => CalculationSettings {
            mode: CalculationMode::AutomaticExceptTables,
            calc_id: Some(57),
            ..settings
        },
        Ods(_) => CalculationSettings {
            date_system: JANUARY,
            ..settings
        },
        _ => unreachable!(),
    }
}

fn calculate(calc: &mut Calculator, doc: &Document, base: &Snapshot, command: Command) -> Snapshot {
    let report = calc
        .calculate(doc, base.version(), command, CONTEXT)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert_eq!(report.evaluated.len(), 2);
    assert_eq!(report.snapshot.pending_formulas().count(), 0);
    report.snapshot
}

fn expected(system: DateSystem) -> [CalculatedValue; 2] {
    let (leap, sixty) = match system {
        DateSystem::Excel1900 => (45351., "1900-02-29"),
        DateSystem::Excel1904 | JANUARY => (43889., "1904-03-01"),
        DateSystem::ODF => (45351., "1900-02-28"),
        MARCH => (8765., "2000-04-30"),
        _ => unreachable!(),
    };
    [Number(leap), Text(sixty.into())]
}

fn check_dates(snapshot: &Snapshot, cached: bool, system: DateSystem) {
    let sheets = snapshot.model().order();
    assert_eq!(sheets.len(), 2);
    for (&sheet, value) in sheets.iter().zip(expected(system)) {
        let at = cell(sheet, 0);
        if cached {
            assert_eq!(snapshot.model().formula_cache(at), Some(&value));
            assert_eq!(snapshot.confirmed_result(at), None);
        } else {
            assert_eq!(snapshot.confirmed_result(at), Some(&value));
        }
    }
}

// Change only the native settings after encoding two sheets with caches in the default epoch.
fn source(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let first = blank.model().order()[0];
    let edited = doc.edit(blank.version(), |tx| {
        let second = workbook::add_sheet(tx, "Calc")?;
        for (sheet, formula) in [
            (first, "=DATE(2024,2,29)"),
            (second, r#"=TEXT(60,"yyyy-mm-dd")"#),
        ] {
            edit::set_value(tx, cell(sheet, 0), CellValue::Formula(formula.into()))?;
        }
        Ok(())
    })?;
    let ready = calculate(&mut Calculator::default(), doc, &edited, Command::Full);
    let bytes = session.encode(&ready, SaveTarget::NewFile)?;
    let original = part(&bytes, path(format))?;
    let xml = match format {
        Xlsx(_) => original
            .replacen(
                "<sheets>",
                r#"<workbookPr date1904="true" dateCompatibility="true"/><sheets>"#,
                1,
            )
            .replacen(
                "</workbook>",
                concat!(
                    r#"<calcPr calcId="31" calcMode="manual" calcOnSave="0" fullCalcOnLoad="1" "#,
                    r#"forceFullCalc="1" concurrentCalc="0" iterate="1" iterateCount="17" "#,
                    r#"iterateDelta="0.125"/></workbook>"#,
                ),
                1,
            ),
        Ods(_) => original.replacen(
            "<office:spreadsheet>",
            concat!(
                r#"<office:spreadsheet><table:calculation-settings table:null-year="1930">"#,
                r#"<table:null-date table:date-value="2000-03-01"/>"#,
                r#"<table:iteration table:status="enable" table:steps="17" "#,
                r#"table:maximum-difference="0.125"/></table:calculation-settings>"#,
            ),
            1,
        ),
        _ => unreachable!(),
    };
    assert_ne!(original, xml);
    with_parts(&bytes, &[(path(format), xml.as_bytes())])
}

fn check_saved_settings(format: FileFormat, bytes: &[u8]) -> Result<()> {
    let xml = part(bytes, path(format))?;
    let checks: &[&str] = match format {
        Xlsx(_) => &[
            r#"date1904="0""#,
            r#"dateCompatibility="true""#,
            r#"concurrentCalc="0""#,
            r#"calcMode="autoNoTable""#,
            r#"calcId="57""#,
            r#"calcOnSave="1""#,
            r#"fullCalcOnLoad="0""#,
            r#"forceFullCalc="0""#,
            r#"iterate="0""#,
            r#"iterateCount="41""#,
            r#"iterateDelta="0.03125""#,
        ],
        Ods(_) => &[
            r#"table:null-year="1930""#,
            r#"table:date-value="1904-01-01""#,
            r#"table:status="disable""#,
            r#"table:steps="41""#,
            r#"table:maximum-difference="0.03125""#,
        ],
        _ => unreachable!(),
    };
    for &attribute in checks {
        assert_eq!(xml.matches(attribute).count(), 1, "{format:?} {attribute}");
    }
    Ok(())
}

#[test]
fn native_dates_survive_batched_load_recalculation_settings_history_and_reopen() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let bytes = source(format)?;
        let initial = source_settings(format);
        let target = target_settings(format);
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let progress = session.load_progress(id)?.body;
        assert_eq!((progress.loaded, progress.total), (1, 2));
        let doc = session.document(id)?;
        let first = doc.snapshot()?;
        assert_eq!(first.model().calculation_settings(), initial);
        let denied = doc.edit(first.version(), |tx| tx.set_calculation_settings(target));
        assert!(matches!(denied, Err(ModelError::Restricted { .. })));
        assert_eq!(doc.snapshot()?.version(), first.version());
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;

        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        assert_eq!(loaded.model().calculation_settings(), initial);
        let default_epoch = if matches!(format, Xlsx(_)) {
            DateSystem::Excel1900
        } else {
            DateSystem::ODF
        };
        check_dates(&loaded, true, default_epoch);
        let mut calc = Calculator::default();
        let ready = calculate(&mut calc, doc, &loaded, Command::Full);
        check_dates(&ready, false, initial.date_system);
        let corrected = session.encode(&ready, SaveTarget::NewFile)?;
        let mut copy = Session::default();
        let corrected_id = copy.open_bytes(&corrected)?;
        let checked = copy.document(corrected_id)?.snapshot()?;
        assert_eq!(checked.model().calculation_settings(), initial);
        check_dates(&checked, true, initial.date_system);
        let edited = doc.edit(ready.version(), |tx| tx.set_calculation_settings(target))?;
        assert_eq!(edited.model().calculation_settings(), target);
        for &sheet in edited.model().order() {
            assert_eq!(edited.confirmed_result(cell(sheet, 0)), None);
        }
        let updated = calculate(&mut calc, doc, &edited, Command::Edit);
        check_dates(&updated, false, target.date_system);
        let saved = session.encode(&updated, SaveTarget::NewFile)?;
        check_saved_settings(format, &saved)?;

        let undone = doc.undo(updated.version())?;
        assert_eq!(undone.model().calculation_settings(), initial);
        let restored = calculate(&mut calc, doc, &undone, Command::Full);
        check_dates(&restored, false, initial.date_system);
        let redone = doc.redo(restored.version())?;
        assert_eq!(redone.model().calculation_settings(), target);
        check_dates(
            &calculate(&mut calc, doc, &redone, Command::Edit),
            false,
            target.date_system,
        );
        check_dates(&ready, false, initial.date_system);
        session.close(id)?;

        let id = session.open_bytes(&saved)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        assert_eq!(reopened.model().calculation_settings(), target);
        check_dates(&reopened, true, target.date_system);
        let verified = calculate(&mut Calculator::default(), doc, &reopened, Command::Rebuild);
        check_dates(&verified, false, target.date_system);
        assert!(!doc.needs_write(&verified)?);
    }
    Ok(())
}

#[test]
fn imported_mode_and_iteration_threshold_control_the_default_calculator() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.open_bytes(&source(format)?)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let at = cell(base.model().order()[0], 1);
        let edited = doc.edit(base.version(), |tx| {
            edit::set_value(tx, at, CellValue::Formula("=B1/2+1".into()))
        })?;
        let mut calc = Calculator::default();
        let mut report = calc
            .calculate(doc, edited.version(), Command::Edit, CONTEXT)
            .unwrap();
        if matches!(format, Xlsx(_)) {
            assert!(report.evaluated.is_empty());
            assert!(report.cycles.is_empty());
            assert!(
                report
                    .snapshot
                    .pending_formulas()
                    .any(|pending| pending == at)
            );
            report = calc
                .calculate(doc, report.snapshot.version(), Command::Full, CONTEXT)
                .unwrap();
        }
        assert!(report.failures.is_empty());
        assert_eq!(report.cycles.len(), 1);
        let cycle = &report.cycles[0];
        assert_eq!(cycle.members, [at]);
        assert_eq!(
            (cycle.stop, cycle.iterations, cycle.change),
            (Stop::Converged, 4, Some(0.125))
        );
        assert_eq!(report.snapshot.confirmed_result(at), Some(&Number(1.875)));

        let limited = doc.edit(report.snapshot.version(), |tx| {
            tx.set_calculation_settings(CalculationSettings {
                iterate_count: 2,
                ..source_settings(format)
            })?;
            edit::set_value(tx, at, CellValue::Formula("=B1+1".into()))
        })?;
        let report = calc
            .calculate(doc, limited.version(), Command::Full, CONTEXT)
            .unwrap();
        assert_eq!(report.cycles.len(), 1);
        assert_eq!(report.cycles[0].stop, Stop::Limit);
        assert_eq!(report.cycles[0].iterations, 2);
        assert_eq!(report.snapshot.confirmed_result(at), None);
    }
    Ok(())
}

#[test]
fn malformed_settings_and_invalid_transactions_leave_the_open_workbook_intact() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let bytes = source(format)?;
        let xml = part(&bytes, path(format))?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let base = session.document(id)?.snapshot()?;
        let invalid = match format {
            Xlsx(_) => [
                (r#"date1904="true""#, r#"date1904="2""#),
                (r#"calcMode="manual""#, r#"calcMode="1""#),
                (r#"iterateCount="17""#, r#"iterateCount="0""#),
                (r#"iterateDelta="0.125""#, r#"iterateDelta="-1""#),
            ],
            Ods(_) => [
                ("2000-03-01", "1900-02-29"),
                (r#"table:status="enable""#, r#"table:status="1""#),
                (r#"table:steps="17""#, r#"table:steps="0""#),
                (
                    r#"table:maximum-difference="0.125""#,
                    r#"table:maximum-difference="-1""#,
                ),
            ],
            _ => unreachable!(),
        };
        for (old, new) in invalid {
            let broken = xml.replacen(old, new, 1);
            assert_ne!(xml, broken);
            let package = with_parts(&bytes, &[(path(format), broken.as_bytes())])?;
            assert_eq!(
                session.open_bytes(&package),
                Err(Error::InvalidXml),
                "{format:?} {new}"
            );
            assert_eq!(
                session.open_first_bytes(&package, 1),
                Err(Error::InvalidXml)
            );
        }
        let doc = session.document(id)?;
        let at = cell(base.model().order()[0], 1);
        let rejected = doc.edit(base.version(), |tx| {
            edit::set_value(tx, at, CellValue::Number(57.))?;
            tx.set_calculation_settings(CalculationSettings {
                iterate_count: 0,
                ..source_settings(format)
            })
        });
        assert!(matches!(
            rejected,
            Err(ModelError::InvalidCalculationSettings)
        ));
        let unchanged = doc.snapshot()?;
        assert_eq!(unchanged.version(), base.version());
        assert_eq!(
            unchanged.model().calculation_settings(),
            source_settings(format)
        );
        assert_eq!(
            workbook::table(unchanged.model(), at.table)?.value(0, 1),
            CellValue::Blank
        );
        assert!(!doc.is_modified()?);

        let mut incompatible = source_settings(format);
        match format {
            Xlsx(_) => incompatible.date_system = MARCH,
            Ods(_) => incompatible.mode = CalculationMode::Manual,
            _ => unreachable!(),
        }
        let edited = doc.edit(base.version(), |tx| {
            tx.set_calculation_settings(incompatible)
        })?;
        assert_eq!(
            session.encode(&edited, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        assert_eq!(doc.snapshot()?.version(), edited.version());
        let restored = doc.undo(edited.version())?;
        assert_eq!(
            restored.model().calculation_settings(),
            source_settings(format)
        );
        assert!(!doc.is_modified()?);
        assert_eq!(
            part(
                &session.encode(&restored, SaveTarget::NewFile)?,
                path(format)
            )?,
            xml
        );
    }
    Ok(())
}
