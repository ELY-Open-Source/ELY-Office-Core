use super::*;
use eoc::model::{
    CalculatedValue as Value, CalculationMode as Mode, CalculationState as State, CellAddress,
    CellValue, Document,
};
use eoc::table::{
    calculation::{self, Calculator, Command, Failure, Report},
    edit::set_value,
    eval::Context,
    workbook::table,
};
use eoc::{SavePlan, WorkbookSaveError as SaveError};
use std::sync::{Arc, atomic::AtomicBool};

const FIXED: Context = Context {
    now: 45_613.5,
    seed: 1234,
    cell_limit: 4096,
};
const SHEET: &str = "xl/worksheets/sheet1.xml";

fn at(snapshot: &Snapshot, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column,
    }
}

fn input(doc: &Document, n: f64) -> Result<Snapshot> {
    let snapshot = doc.snapshot()?;
    Ok(doc.edit(snapshot.version(), |tx| {
        set_value(tx, at(&snapshot, 0), CellValue::Number(n))
    })?)
}

fn plan(
    session: &Session<'_>,
    base: &Snapshot,
    calc: &mut Calculator,
    target: SaveTarget,
) -> std::result::Result<(Report, SavePlan), SaveError> {
    session.prepare_workbook_save(
        base.version(),
        target,
        calc,
        FIXED,
        Arc::new(AtomicBool::new(false)),
    )
}

fn output(plan: SavePlan) -> Vec<u8> {
    let SavePlan::Write(bytes) = plan else {
        panic!()
    };
    bytes
}

fn book(format: FileFormat, mode: Mode, calc_on_save: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let mut settings = blank.model().calculation_settings();
    settings.mode = mode;
    settings.calc_on_save = calc_on_save;
    let edited = doc.edit(blank.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        set_value(tx, at(&blank, 0), CellValue::Number(2.))?;
        for (i, expr) in ["=A1*3", "=B1+1", "=42"].into_iter().enumerate() {
            set_value(
                tx,
                at(&blank, i as u32 + 1),
                CellValue::Formula(expr.into()),
            )?;
        }
        Ok(())
    })?;
    let report = Calculator::default()
        .calculate(doc, edited.version(), Command::Full, FIXED)
        .unwrap();
    assert!(report.failures.is_empty());
    session.encode(&report.snapshot, SaveTarget::NewFile)
}

#[test]
fn two_open_workbooks_alternate_original_saves_without_sharing_modes_or_caches() -> Result<()> {
    for class in [Strict, Transitional] {
        let automatic = book(Xlsx(class), Mode::Automatic, false)?;
        let manual = book(Xlsx(class), Mode::Manual, false)?;
        with_file(&automatic, |a| {
            with_file(&manual, |m| {
                let mut session = Session::default();
                let auto = session.open(Source {
                    file: a,
                    credential: None,
                })?;
                let hand = session.open(Source {
                    file: m,
                    credential: None,
                })?;
                let mut calc = Calculator::default();
                for (id, n) in [(auto, 3.), (hand, 8.), (auto, 4.), (hand, 9.)] {
                    let doc = session.document(id)?;
                    let mode = if id == auto {
                        Mode::Automatic
                    } else {
                        Mode::Manual
                    };
                    let changed = input(doc, n)?;
                    calc.mode_override = Some(if id == auto {
                        Mode::Manual
                    } else {
                        Mode::Automatic
                    });
                    let (round, saved) =
                        plan(&session, &changed, &mut calc, SaveTarget::Original).unwrap();
                    let snapshot = round.snapshot;
                    assert!(round.failures.is_empty());
                    assert_eq!(snapshot.version().revision, changed.version().revision);
                    assert_eq!(snapshot.model().calculation_settings().mode, mode);
                    assert!(doc.is_modified()?);
                    let bytes = output(saved);
                    let (package, reopened) = Package::open(&bytes)?;
                    assert_eq!(package.input(), Input::Document(Xlsx(class)));
                    let check = reopened.snapshot()?;
                    let settings = check.model().calculation_settings();
                    assert_eq!(settings.mode, mode);
                    assert!(!settings.calc_on_save);
                    let address = at(&check, 1);
                    let sheet = table(check.model(), address.table)?;
                    assert_eq!(sheet.value(0, 0), CellValue::Number(n));
                    assert_eq!(sheet.formula(0, 1), Some("=A1*3"));
                    assert_eq!(sheet.formula(0, 2), Some("=B1+1"));
                    assert_eq!(check.confirmed_result(address), None);
                    if id == auto {
                        assert_eq!(snapshot.pending_formulas().count(), 0);
                        assert_eq!(
                            snapshot.confirmed_result(at(&snapshot, 1)),
                            Some(&Value::Number(n * 3.))
                        );
                        assert_eq!(
                            check.model().formula_cache(address),
                            Some(&Value::Number(n * 3.))
                        );
                        assert_eq!(
                            check.model().formula_cache(at(&check, 2)),
                            Some(&Value::Number(n * 3. + 1.))
                        );
                        assert_eq!(check.calculation_state(address), State::FileCache);
                    } else {
                        assert!(round.evaluated.is_empty());
                        assert!(snapshot.pending_formulas().any(|c| c == at(&snapshot, 2)));
                        assert!(settings.full_calc_on_load);
                        assert_eq!(
                            check.model().formula_cache(address),
                            Some(&Value::Number(6.))
                        );
                        assert_eq!(
                            check.model().formula_cache(at(&check, 2)),
                            Some(&Value::Number(7.))
                        );
                        assert_eq!(check.calculation_state(address), State::Stale);
                        assert_eq!(check.calculation_state(at(&check, 2)), State::Stale);
                        let formula = part(&bytes, SHEET)?;
                        assert!(formula.contains(r#"ca="1""#), "{formula}");
                        assert!(part(&bytes, "xl/workbook.xml")?.contains(r#"calcCompleted="0""#));
                    }
                    doc.mark_saved(&snapshot)?;
                    assert!(!doc.is_modified()?);
                }
                Ok(())
            })
        })?;
    }
    Ok(())
}

#[test]
fn manual_workbook_with_recalculate_before_save_and_ods_with_unrepresentable_deferral() -> Result<()>
{
    for format in formats().filter(|f| f.app() == Table) {
        let native = matches!(format, Xlsx(_));
        let bytes = book(
            format,
            if native {
                Mode::Manual
            } else {
                Mode::Automatic
            },
            true,
        )?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let edited = input(doc, 15.)?;
            let mut calc = Calculator::default();
            let (calculated, saved) =
                plan(&session, &edited, &mut calc, SaveTarget::Original).unwrap();
            let snapshot = calculated.snapshot;
            let (_, loaded) = Package::open(&output(saved))?;
            let opened = loaded.snapshot()?;
            assert_eq!(
                opened.model().formula_cache(at(&opened, 2)),
                Some(&Value::Number(46.))
            );
            assert_eq!(
                opened.model().calculation_settings().mode,
                snapshot.model().calculation_settings().mode
            );
            let mut settings = snapshot.model().calculation_settings();
            settings.mode = Mode::Manual;
            settings.calc_on_save = false;
            let changed = doc.edit(snapshot.version(), |tx| {
                tx.set_calculation_settings(settings)?;
                set_value(tx, at(&snapshot, 0), CellValue::Number(17.))
            })?;
            let attempt = plan(&session, &changed, &mut calc, SaveTarget::Original);
            if native {
                let (later, saved) = attempt.unwrap();
                assert!(later.evaluated.is_empty());
                let (_, loaded) = Package::open(&output(saved))?;
                let reopened = loaded.snapshot()?;
                assert_eq!(reopened.model().calculation_settings().mode, Mode::Manual);
                assert_eq!(reopened.calculation_state(at(&reopened, 2)), State::Stale);
            } else {
                assert!(matches!(attempt, Err(SaveError::RecalculateOrSaveAs(_))));
                assert!(doc.is_modified()?);
                let current = doc.snapshot()?;
                let conversion = session.plan_conversion(&current, Xlsx(Strict))?;
                let (_, copy) = Package::open(&conversion.encode_confirmed()?)?;
                let copy = copy.snapshot()?;
                let settings = copy.model().calculation_settings();
                assert!(!settings.calc_on_save);
                assert_eq!(settings.mode, Mode::Manual);
                for column in [1, 2] {
                    assert_eq!(copy.calculation_state(at(&copy, column)), State::Stale);
                }
                assert!(doc.is_modified()?);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn failed_automatic_calculation_never_yields_original_bytes_or_uses_a_historical_result()
-> Result<()> {
    for class in [Strict, Transitional] {
        let native = book(Xlsx(class), Mode::Automatic, true)?;
        let sheet = part(&native, SHEET)?.replace("A1*3", "X_UNKNOWN(A1)");
        assert!(sheet.contains("X_UNKNOWN(A1)"));
        let bytes = with_parts(&native, &[(SHEET, sheet.as_bytes())])?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            let bad = at(&before, 1);
            let indirect = at(&before, 2);
            let skipped = at(&before, 3);
            assert_eq!(before.calculation_state(bad), State::FileCache);
            let edited = doc.edit(before.version(), |tx| {
                set_value(tx, at(&before, 0), CellValue::Number(99.))?;
                set_value(tx, skipped, CellValue::Formula("=IF(FALSE,B1,17)".into()))
            })?;
            let mut calc = Calculator::default();
            let Err(SaveError::Failed(failures)) =
                plan(&session, &edited, &mut calc, SaveTarget::Original)
            else {
                panic!()
            };
            assert_eq!(failures.len(), 2);
            assert_eq!(failures[&bad], Failure::Unsupported("X_UNKNOWN".into()));
            assert_eq!(failures[&indirect], Failure::Dependency(bad));
            let failed = doc.snapshot()?;
            assert_eq!(failed.calculation_state(bad), State::Uncomputed);
            assert_eq!(failed.calculation_state(indirect), State::Uncomputed);
            assert_eq!(failed.model().formula_cache(bad), Some(&Value::Number(6.)));
            assert_eq!(failed.confirmed_result(bad), None);
            assert_eq!(failed.confirmed_result(indirect), None);
            assert_eq!(failed.confirmed_result(skipped), Some(&Value::Number(17.)));
            let error = Error::Model(ModelError::UnconfirmedCell(bad));
            assert_eq!(
                session.prepare_save(&failed, SaveTarget::Original),
                Err(error)
            );
            assert_eq!(session.encode(&failed, SaveTarget::Original), Err(error));
            assert_eq!(
                session.encode_workbook(&failed, SaveTarget::Original, |_| false),
                Err(error)
            );
            assert!(doc.is_modified()?);
            let copy = session.encode(&failed, SaveTarget::NewFile)?;
            let (round, saved) = plan(&session, &failed, &mut calc, SaveTarget::NewFile).unwrap();
            assert_eq!(round.failures, failures);
            assert_eq!(output(saved), copy);
            let failed = round.snapshot.clone();
            let (_, loaded) = Package::open(&copy)?;
            let opened = loaded.snapshot()?;
            let ref_bad = at(&opened, 1);
            assert_eq!(opened.calculation_state(ref_bad), State::Stale);
            assert_eq!(
                table(opened.model(), ref_bad.table)?.formula(0, 1),
                // Excel 16.0.20625 shows =@MYUNKNOWN(A1) for such a function of a file.
                Some("=@X_UNKNOWN(A1)")
            );
            let fixed = doc.edit(failed.version(), |tx| {
                set_value(tx, bad, CellValue::Formula("=A1/0".into()))
            })?;
            let (round, saved) = plan(&session, &fixed, &mut calc, SaveTarget::Original).unwrap();
            let (_, loaded) = Package::open(&output(saved))?;
            let reopened = loaded.snapshot()?;
            for col in [1, 2] {
                let at_now = at(&round.snapshot, col);
                assert_eq!(round.snapshot.calculation_state(at_now), State::Calculated);
                let div = Value::Error("#DIV/0!".into());
                assert_eq!(round.snapshot.confirmed_result(at_now), Some(&div));
                assert_eq!(
                    reopened.model().formula_cache(at(&reopened, col)),
                    Some(&div)
                );
                assert_eq!(
                    reopened.calculation_state(at(&reopened, col)),
                    State::FileCache
                );
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn stale_revision_stale_round_and_cancelled_save_keep_the_new_input() -> Result<()> {
    let bytes = book(Xlsx(Strict), Mode::Automatic, true)?;
    with_file(&bytes, |file| {
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let edited = input(doc, 13.)?;
        let mut calc = Calculator::default();
        assert!(matches!(
            plan(&session, &before, &mut calc, SaveTarget::Original),
            Err(SaveError::File(Error::Model(
                ModelError::StaleRevision { .. }
            )))
        ));
        assert!(matches!(
            session.prepare_save(&before, SaveTarget::Original),
            Err(Error::Model(ModelError::StaleRevision { .. }))
        ));
        assert!(matches!(
            session.prepare_workbook_save(
                edited.version(),
                SaveTarget::Original,
                &mut calc,
                FIXED,
                Arc::new(AtomicBool::new(true))
            ),
            Err(SaveError::Calculation(calculation::Error::Cancelled))
        ));
        assert_eq!(doc.snapshot()?.version(), edited.version());
        assert!(doc.is_modified()?);
        let (round, _) = plan(&session, &edited, &mut calc, SaveTarget::Original).unwrap();
        assert!(matches!(
            plan(&session, &edited, &mut calc, SaveTarget::Original),
            Err(SaveError::File(Error::Model(
                ModelError::StaleCalculation { .. }
            )))
        ));
        let snapshot = round.snapshot;
        assert_eq!(
            snapshot.confirmed_result(at(&snapshot, 1)),
            Some(&Value::Number(39.))
        );
        assert!(doc.is_modified()?);
        Ok(())
    })
}

#[test]
fn verify_phase_rechecks_the_source_file_before_returning_original_bytes() -> Result<()> {
    let bytes = book(Xlsx(Transitional), Mode::Automatic, true)?;
    with_path(&bytes, |file, path| {
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        let doc = session.document(id)?;
        let edited = input(doc, 3.)?;
        let calculated = Calculator::default()
            .calculate(doc, edited.version(), Command::Full, FIXED)
            .unwrap();
        let target = path.to_path_buf();
        let result =
            session.encode_workbook(&calculated.snapshot, SaveTarget::Original, move |event| {
                if event.phase == eoc::StreamPhase::Verify {
                    std::fs::OpenOptions::new()
                        .append(true)
                        .open(&target)
                        .unwrap()
                        .write_all(&[0])
                        .unwrap();
                }
                false
            });
        assert_eq!(result, Err(Error::SourceChanged));
        assert!(doc.is_modified()?);
        Ok(())
    })
}

#[test]
fn fixed_inputs_match_across_parallel_incremental_undo_redo_rebuild_and_reopen() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let bytes = book(format, Mode::Automatic, true)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let mut calc = Calculator::default();
        let values = |snapshot: &Snapshot| {
            [1, 2, 3].map(|column| {
                let pos = at(snapshot, column);
                assert_eq!(snapshot.calculation_state(pos), State::Calculated);
                snapshot.confirmed_result(pos).unwrap().clone()
            })
        };
        calc.parallelism = std::num::NonZeroUsize::new(1);
        let first = calc
            .calculate(doc, doc.snapshot()?.version(), Command::Full, FIXED)
            .unwrap();
        let baseline = values(&first.snapshot);
        assert_eq!(baseline, [6., 7., 42.].map(Value::Number));
        let edit = input(doc, 0.125)?;
        let step = calc
            .calculate(doc, edit.version(), Command::Edit, FIXED)
            .unwrap();
        let edited = values(&step.snapshot);
        assert_eq!(edited, [0.375, 1.375, 42.].map(Value::Number));
        assert!(!step.evaluated.contains(&at(&edit, 3)));
        let undo = doc.undo(step.snapshot.version())?;
        let restored = calc
            .calculate(doc, undo.version(), Command::Edit, FIXED)
            .unwrap();
        assert_eq!(values(&restored.snapshot), baseline);
        let redo = doc.redo(restored.snapshot.version())?;
        let again = calc
            .calculate(doc, redo.version(), Command::Edit, FIXED)
            .unwrap();
        assert_eq!(values(&again.snapshot), edited);
        for threads in [1, 4] {
            calc.parallelism = std::num::NonZeroUsize::new(threads);
            for command in [Command::Full, Command::Rebuild] {
                let round = calc
                    .calculate(doc, doc.snapshot()?.version(), command, FIXED)
                    .unwrap();
                assert_eq!(values(&round.snapshot), edited);
                assert!(round.failures.is_empty());
            }
        }
        let (saved, bytes) =
            plan(&session, &doc.snapshot()?, &mut calc, SaveTarget::NewFile).unwrap();
        assert_eq!(values(&saved.snapshot), edited);
        let (_, reopened) = Package::open(&output(bytes))?;
        let file = reopened.snapshot()?;
        for (col, value) in (1..=3).zip(&edited) {
            let pos = at(&file, col);
            assert_eq!(file.calculation_state(pos), State::FileCache);
            assert_eq!(file.model().formula_cache(pos), Some(value));
        }
        let final_round = calc
            .calculate(&reopened, file.version(), Command::Rebuild, FIXED)
            .unwrap();
        assert_eq!(values(&final_round.snapshot), edited);
        assert_eq!(values(&first.snapshot), baseline);
    }
    Ok(())
}

#[test]
fn opening_a_manual_file_and_saving_it_without_edits_does_not_invalidate_its_caches() -> Result<()>
{
    for class in [Strict, Transitional] {
        let bytes = book(Xlsx(class), Mode::Manual, false)?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let current = doc.snapshot()?;
            let mut engine = Calculator::default();
            let (round, plan) =
                plan(&session, &current, &mut engine, SaveTarget::Original).unwrap();
            assert_eq!(plan, SavePlan::Unchanged);
            assert!(round.evaluated.is_empty());
            assert_eq!(
                round.snapshot.calculation_state(at(&current, 1)),
                State::FileCache
            );
            assert_eq!(round.snapshot.version(), current.version());
            assert!(!doc.needs_write(&round.snapshot)?);
            let refreshed = engine
                .calculate(doc, current.version(), Command::Recalculate, FIXED)
                .unwrap();
            assert_eq!(
                refreshed.snapshot.confirmed_result(at(&current, 2)),
                Some(&Value::Number(7.))
            );
            Ok(())
        })?;
    }
    Ok(())
}
