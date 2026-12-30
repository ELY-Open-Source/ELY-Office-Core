use super::*;
use eoc::model::{
    CalculatedValue as Value, CalculationMode, CalculationSettings, CellAddress, CellValue,
    DateSystem, Document,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::Context,
    format::{Locale, display},
    workbook::table,
};
use eoc::{ConversionEffect, ConversionSubject};

const JANUARY: DateSystem = DateSystem::Odf {
    year: 1904,
    month: 1,
    day: 1,
};
const CUSTOM: DateSystem = DateSystem::Odf {
    year: 2000,
    month: 3,
    day: 1,
};

fn sheets() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| format.app() == Table)
}

fn at(sheet: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table: sheet,
        row: 0,
        column,
    }
}

fn calculate(doc: &Document) -> Result<Snapshot> {
    let context = Context {
        now: 60.5,
        seed: 17,
        cell_limit: 128,
    };
    let report = Calculator::default()
        .calculate(doc, doc.snapshot()?.version(), Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    Ok(report.snapshot)
}

fn common(format: FileFormat) -> CalculationSettings {
    CalculationSettings {
        date_system: if matches!(format, Xlsx(_)) {
            DateSystem::Excel1904
        } else {
            JANUARY
        },
        iterate: true,
        iterate_count: 17,
        iterate_delta: 0.03125,
        ..CalculationSettings::default()
    }
}

fn book(format: FileFormat, settings: CalculationSettings) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let edited = doc.edit(start.version(), |tx| tx.set_calculation_settings(settings))?;
    session.encode(&edited, SaveTarget::NewFile)
}

#[test]
fn iteration_and_1904_need_no_confirmation_and_excel_flags_are_reported_separately() -> Result<()> {
    for source in sheets() {
        let bytes = book(source, common(source))?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        assert_eq!(start.model().calculation_settings(), common(source));
        for target in sheets().filter(|&format| format != source) {
            let plan = package.plan_conversion(&start, target)?;
            assert!(
                !plan.requires_confirmation(),
                "{source:?} {target:?} {:?}",
                plan.differences()
            );
            let result = plan.encode()?;
            let (file, reopened) = Package::open(&result)?;
            assert_eq!(file.input(), Input::Document(target));
            assert_eq!(
                reopened.snapshot()?.model().calculation_settings(),
                common(target)
            );
        }
    }
    for (source, same, mode) in [
        (Xlsx(Strict), Xlsx(Transitional), CalculationMode::Manual),
        (
            Xlsx(Transitional),
            Xlsx(Strict),
            CalculationMode::AutomaticExceptTables,
        ),
    ] {
        let original = CalculationSettings {
            mode,
            calc_on_save: false,
            full_calc_on_load: true,
            force_full_calc: true,
            calc_id: Some(0),
            ..common(source)
        };
        let bytes = book(source, original)?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        let output = package.plan_conversion(&start, same)?.encode()?;
        let (_, reopened) = Package::open(&output)?;
        assert_eq!(
            reopened.snapshot()?.model().calculation_settings(),
            original
        );
        for target in sheets().filter(|format| matches!(format, Ods(_))) {
            let plan = package.plan_conversion(&start, target)?;
            assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
            let losses: Vec<_> = plan
                .differences()
                .iter()
                .filter(|change| change.effect == ConversionEffect::Discard)
                .map(|change| change.subject.clone())
                .collect();
            assert_eq!(
                losses,
                [
                    ConversionSubject::CalculationSetting("calcMode"),
                    ConversionSubject::CalculationSetting("calcOnSave"),
                    ConversionSubject::CalculationSetting("forceFullCalc"),
                    ConversionSubject::CalculationSetting("calcId"),
                    ConversionSubject::Recalculation,
                ]
            );
            let (_, reopened) = Package::open(&plan.encode_confirmed()?)?;
            assert_eq!(
                reopened.snapshot()?.model().calculation_settings(),
                common(target)
            );
        }
        assert_eq!(doc.snapshot()?.version(), start.version());
        assert_eq!(doc.snapshot()?.model().calculation_settings(), original);
    }
    Ok(())
}

#[test]
fn display_precision_formats_stored_numbers_and_date_caches_survive_both_directions() -> Result<()>
{
    for source in sheets() {
        let mut session = Session::default();
        let id = session.create(source)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let values = doc.edit(start.version(), |tx| {
            tx.set_calculation_settings(common(source))?;
            for (column, (value, code)) in [
                (CellValue::Number(60.), "yyyy-mm-dd"),
                (CellValue::Number(1.235), "0.00"),
                (CellValue::Formula("=B1/2".into()), "0.0"),
                (CellValue::Formula("=DATE(2024,2,29)".into()), "yyyy-mm-dd"),
            ]
            .into_iter()
            .enumerate()
            {
                let cell = at(sheet, column as u32);
                set_value(tx, cell, value)?;
                set_number_format(tx, cell, Some(code.into()))?;
            }
            Ok(())
        })?;
        values.preview_display_precision()?.confirm(doc)?;
        let calculated = calculate(doc)?;
        let saved = session.encode(&calculated, SaveTarget::NewFile)?;
        let (package, loaded) = Package::open(&saved)?;
        let original = loaded.snapshot()?;
        for target in sheets().filter(|&format| format != source) {
            let plan = package.plan_conversion(&original, target)?;
            assert!(plan.differences().iter().all(|change| !matches!(
                change.subject,
                ConversionSubject::CalculationSetting(_) | ConversionSubject::Recalculation
            )));
            let output = plan.encode_confirmed()?;
            let (_, reopened) = Package::open(&output)?;
            let result = reopened.snapshot()?;
            let settings = result.model().calculation_settings();
            assert_eq!(
                settings,
                CalculationSettings {
                    full_precision: false,
                    ..common(target)
                }
            );
            let id = result.model().order()[0];
            let tab = table(result.model(), id)?;
            assert_eq!(tab.value(0, 0), CellValue::Number(60.));
            assert_eq!(tab.value(0, 1), CellValue::Number(1.24));
            assert_eq!(tab.number_format(0, 0), Some("yyyy-mm-dd"));
            assert_eq!(tab.number_format(0, 2), Some("0.0"));
            assert_eq!(
                display(
                    &Value::Number(60.),
                    tab.number_format(0, 0).unwrap(),
                    Locale::EnUs,
                    settings.date_system
                )
                .unwrap(),
                "1904-03-01"
            );
            let fresh = calculate(&reopened)?;
            for (column, n) in [(2, 0.6), (3, 43_889.)] {
                let cell = at(id, column);
                assert_eq!(result.model().formula_cache(cell), Some(&Value::Number(n)));
                assert_eq!(result.confirmed_result(cell), None);
                assert_eq!(fresh.confirmed_result(cell), Some(&Value::Number(n)));
            }
        }
    }
    Ok(())
}

#[test]
fn early_calendar_labels_are_checked_without_treating_all_sixties_as_dates() -> Result<()> {
    for source in sheets() {
        let target = if matches!(source, Xlsx(_)) {
            Ods(OdfVersion::V1_4)
        } else {
            Xlsx(Strict)
        };
        let mut session = Session::default();
        let id = session.create(source)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let cell = at(start.model().order()[0], 0);
        let raw = doc.edit(start.version(), |tx| {
            set_value(tx, cell, CellValue::Number(60.))
        })?;
        let plain = session.plan_conversion(&raw, target)?.encode()?;
        let (_, reopened) = Package::open(&plain)?;
        let result = reopened.snapshot()?;
        assert_eq!(
            table(result.model(), result.model().order()[0])?.value(0, 0),
            CellValue::Number(60.)
        );
        let clock = doc.edit(raw.version(), |tx| {
            set_number_format(tx, cell, Some("hh:mm:ss".into()))
        })?;
        session
            .plan_conversion(&clock, target)?
            .encode_confirmed()?;
        let dated = doc.edit(clock.version(), |tx| {
            set_number_format(tx, cell, Some("yyyy-mm-dd".into()))
        })?;
        assert_eq!(
            session.plan_conversion(&dated, target).err(),
            Some(Error::Unrepresentable)
        );
        let previous = doc.edit(dated.version(), |tx| {
            set_value(tx, cell, CellValue::Number(59.))
        })?;
        assert_eq!(
            session.plan_conversion(&previous, target).err(),
            Some(Error::Unrepresentable)
        );
        let march = doc.edit(previous.version(), |tx| {
            set_value(tx, cell, CellValue::Number(61.))
        })?;
        let bytes = session
            .plan_conversion(&march, target)?
            .encode_confirmed()?;
        let (_, reopened) = Package::open(&bytes)?;
        let model = reopened.snapshot()?;
        assert_eq!(
            model
                .model()
                .calculation_settings()
                .date_system
                .date(61)
                .unwrap(),
            (1900, 3, 1)
        );
        let formula = doc.edit(march.version(), |tx| {
            set_value(tx, cell, CellValue::Formula("=30+30".into()))
        })?;
        let calculated = calculate(doc)?;
        assert_eq!(calculated.confirmed_result(cell), Some(&Value::Number(60.)));
        assert_eq!(
            session.plan_conversion(&calculated, target).err(),
            Some(Error::Unrepresentable)
        );
        assert_eq!(doc.snapshot()?.content_id(), formula.content_id());
    }
    Ok(())
}

#[test]
fn custom_null_date_stays_in_ods_and_unknown_options_still_require_confirmation() -> Result<()> {
    for source in sheets().filter(|format| matches!(format, Ods(_))) {
        let settings = CalculationSettings {
            date_system: CUSTOM,
            ..common(source)
        };
        let bytes = book(source, settings)?;
        let original = part(&bytes, "content.xml")?;
        let xml = original.replacen(
            "t:calculation-settings ",
            r#"t:calculation-settings t:null-year="1930" "#,
            1,
        );
        assert_ne!(xml, original);
        let (package, doc) =
            Package::open(&with_parts(&bytes, &[("content.xml", xml.as_bytes())])?)?;
        let start = doc.snapshot()?;
        for target in sheets().filter(|&format| format != source) {
            let result = package.plan_conversion(&start, target);
            if matches!(target, Xlsx(_)) {
                assert_eq!(result.err(), Some(Error::Unrepresentable));
                continue;
            }
            let plan = result?;
            assert!(
                plan.differences()
                    .iter()
                    .any(|change| matches!(&change.subject,
                ConversionSubject::Markup { name, .. } if name == "null-year"))
            );
            assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
            let (_, reopened) = Package::open(&plan.encode_confirmed()?)?;
            assert_eq!(
                reopened.snapshot()?.model().calculation_settings(),
                settings
            );
        }
    }
    Ok(())
}

#[test]
fn changing_the_epoch_does_not_publish_previous_epoch_formula_caches() -> Result<()> {
    for source in sheets() {
        let mut session = Session::default();
        let id = session.create(source)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let cell = at(base.model().order()[0], 0);
        doc.edit(base.version(), |tx| {
            set_value(tx, cell, CellValue::Formula("=DATE(2024,2,29)".into()))
        })?;
        let saved = session.encode(&calculate(doc)?, SaveTarget::NewFile)?;
        let (package, reopened) = Package::open(&saved)?;
        let initial = reopened.snapshot()?;
        let old = at(initial.model().order()[0], 0);
        assert_eq!(
            initial.model().formula_cache(old),
            Some(&Value::Number(45_351.))
        );
        let edited = reopened.edit(initial.version(), |tx| {
            tx.set_calculation_settings(common(source))
        })?;
        let target = if matches!(source, Xlsx(_)) {
            Ods(OdfVersion::V1_4)
        } else {
            Xlsx(Strict)
        };
        let plan = package.plan_conversion(&edited, target)?;
        assert_eq!(
            plan.differences()
                .iter()
                .any(|change| change.subject == ConversionSubject::Recalculation),
            matches!(source, Xlsx(_))
        );
        let bytes = plan.encode_confirmed()?;
        let (_, result) = Package::open(&bytes)?;
        let converted = result.snapshot()?;
        let fresh = at(converted.model().order()[0], 0);
        let mut expected = common(target);
        if matches!(target, Xlsx(_)) {
            expected.full_calc_on_load = true;
            assert_eq!(
                converted.calculation_state(fresh),
                eoc_model::CalculationState::Stale
            );
            assert!(part(&bytes, "xl/workbook.xml")?.contains(r#"calcCompleted="0""#));
            assert!(part(&bytes, "xl/worksheets/sheet1.xml")?.contains(r#"ca="1""#));
        }
        assert_eq!(converted.model().calculation_settings(), expected);
        assert_eq!(converted.model().formula_cache(fresh), None);
        let tab = table(converted.model(), fresh.table)?;
        assert_eq!(tab.formula(0, 0), Some("=DATE(2024,2,29)"));
        assert!(tab.cell(0, 0).unwrap().text.is_empty());
        assert_eq!(
            calculate(&result)?.confirmed_result(fresh),
            Some(&Value::Number(43_889.))
        );
        assert_eq!(
            initial.model().formula_cache(old),
            Some(&Value::Number(45_351.))
        );
        assert_eq!(reopened.snapshot()?.version(), edited.version());
    }
    Ok(())
}

#[test]
fn xlsx_recalculation_is_preserved_in_excel_and_only_expired_results_are_cleared_in_ods()
-> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(Xlsx(class))?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        doc.edit(start.version(), |tx| {
            set_value(tx, at(sheet, 0), CellValue::Number(2.))?;
            set_value(tx, at(sheet, 1), CellValue::Formula("=A1+1".into()))?;
            set_value(tx, at(sheet, 2), CellValue::Formula("=B1*10".into()))?;
            set_value(tx, at(sheet, 3), CellValue::Formula("=7*6".into()))
        })?;
        let saved = session.encode(&calculate(doc)?, SaveTarget::NewFile)?;
        let (package, reopened) = Package::open(&saved)?;
        let initial = reopened.snapshot()?;
        let sheet = initial.model().order()[0];
        let changed = reopened.edit(initial.version(), |tx| {
            set_value(tx, at(sheet, 0), CellValue::Number(5.))
        })?;
        let target = Xlsx(if class == Strict {
            Transitional
        } else {
            Strict
        });
        let plan = package.plan_conversion(&changed, target)?;
        assert!(
            !plan
                .differences()
                .iter()
                .any(|d| d.subject == ConversionSubject::Recalculation)
        );
        let (_, excel) = Package::open(&plan.encode_confirmed()?)?;
        assert!(
            excel
                .snapshot()?
                .model()
                .calculation_settings()
                .full_calc_on_load
        );
        let plan = package.plan_conversion(&changed, Ods(OdfVersion::V1_3))?;
        assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
        let (_, open) = Package::open(&plan.encode_confirmed()?)?;
        let saved = open.snapshot()?;
        let table = saved.model().order()[0];
        assert_eq!(saved.model().formula_cache(at(table, 1)), None);
        assert_eq!(saved.model().formula_cache(at(table, 2)), None);
        assert_eq!(
            saved.model().formula_cache(at(table, 3)),
            Some(&Value::Number(42.))
        );
        let fresh = calculate(&open)?;
        for (column, n) in [(1, 6.), (2, 60.), (3, 42.)] {
            assert_eq!(
                fresh.confirmed_result(at(table, column)),
                Some(&Value::Number(n))
            );
        }
    }
    Ok(())
}
