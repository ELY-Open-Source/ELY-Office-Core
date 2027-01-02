use super::*;
use eoc::model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, FormulaKind,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    formula::from_excel_formula,
    workbook::table,
};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const CTX: Context = Context {
    now: 45678.5,
    seed: 33,
    cell_limit: 4096,
};

fn pos(id: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: id,
        row,
        column,
    }
}

fn range(id: ObjectId, row: u32, column: u32, rows: u32, cols: u32) -> CellRange {
    CellRange {
        table: id,
        first_row: row,
        first_column: column,
        row_count: rows,
        column_count: cols,
    }
}

fn recalc(calculator: &mut Calculator, doc: &Document, command: Command) -> Result<Snapshot> {
    let result = calculator
        .calculate(doc, doc.snapshot()?.version(), command, CTX)
        .unwrap();
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    assert!(result.cycles.is_empty(), "{:?}", result.cycles);
    Ok(result.snapshot)
}

fn base(class: Conformance, rows: &str) -> Result<Vec<u8>> {
    let mut context = Session::default();
    let id = context.create(Xlsx(class))?;
    let original = context.encode(&context.document(id)?.snapshot()?, SaveTarget::NewFile)?;
    let xml = part(&original, SHEET)?;
    let target = xml.replace("<sheetData/>", &format!("<sheetData>{rows}</sheetData>"));
    assert_ne!(xml, target);
    with_parts(&original, &[(SHEET, target.as_bytes())])
}

#[test]
fn legacy_broadcasts_scalar_input_changes_and_prohibits_partial_writes() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = base(
            class,
            r#"<row r="1"><c r="A1"><v>2</v></c><c r="B1"><f>D1+1</f><v>4</v></c>
        <c r="C1"><f t="array" ref="C1:D1">SUM($A:$A)+B3*2</f><v>2</v></c></row>"#,
        )?;
        let (pkg, doc) = Package::open(&source)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        assert_eq!(
            table(original.model(), id)?.formula_kind(0, 3),
            Some(&FormulaKind::Array)
        );
        assert_eq!(original.model().formula_cache(pos(id, 0, 3)), None);
        let mut calc = Calculator::default();
        let first = recalc(&mut calc, &doc, Command::Range(range(id, 0, 1, 1, 1)))?;
        assert_eq!(
            first.confirmed_result(pos(id, 0, 1)),
            Some(&Value::Number(3.))
        );
        assert_eq!(first.spill(pos(id, 0, 2)), Some(range(id, 0, 2, 1, 2)));
        for column in [2, 3] {
            let at = pos(id, 0, column);
            assert_eq!(
                first.model().cell_capability(at)?,
                eoc_model::Capability::Preserve
            );
            assert!(
                doc.edit(first.version(), |tx| tx
                    .replace_utf8(eoc_model::EditTarget::Cell(at), &[(0..0, "3")]))
                    .is_err()
            );
            for content in [
                CellValue::Formula("=3".into()),
                CellValue::Number(2.),
                CellValue::Blank,
            ] {
                assert!(
                    doc.edit(first.version(), |tx| edit::set_value(tx, at, content))
                        .is_err()
                );
            }
            assert!(
                doc.edit(first.version(), |tx| edit::clear_array_formula(
                    tx,
                    range(id, 0, column, 1, 1)
                ))
                .is_err()
            );
        }
        assert_eq!(doc.snapshot()?.version(), first.version());
        doc.edit(first.version(), |tx| {
            edit::set_value(tx, pos(id, 2, 1), CellValue::Number(7.))
        })?;
        let next = recalc(&mut calc, &doc, Command::Edit)?;
        for (col, value) in [(1, 17.), (2, 16.), (3, 16.)] {
            assert_eq!(
                next.confirmed_result(pos(id, 0, col)),
                Some(&Value::Number(value))
            );
        }
        let saved = pkg.encode(&next)?;
        let xml = part(&saved, SHEET)?;
        assert!(xml.contains(r#"<f t="array" ref="C1:D1">SUM($A:$A)+B3*2</f>"#));
        assert!(!xml.contains("cm="));
        let (next_pkg, reopened) = Package::open(&saved)?;
        let opened = reopened.snapshot()?;
        let id = opened.model().order()[0];
        assert_eq!(
            opened.model().formula_cache(pos(id, 0, 3)),
            Some(&Value::Number(16.))
        );
        let whole = range(id, 0, 2, 1, 2);
        let clear = reopened.edit(opened.version(), |tx| edit::clear_array_formula(tx, whole))?;
        assert_eq!(clear.model().formula_cache(pos(id, 0, 3)), None);
        let new_bytes = next_pkg.encode(&clear)?;
        let (_, cleared) = Package::open(&new_bytes)?;
        let snapshot = cleared.snapshot()?;
        let table = table(snapshot.model(), snapshot.model().order()[0])?;
        for column in [2, 3] {
            assert_eq!(table.value(0, column), CellValue::Blank);
        }
        let undo = reopened.undo(clear.version())?;
        assert_eq!(
            undo.model().formula_cache(pos(id, 0, 3)),
            Some(&Value::Number(16.))
        );
    }
    Ok(())
}

#[test]
fn fixed_arrays_keep_extent_when_results_are_smaller_larger_or_errors() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let area = range(id, 0, 0, 3, 2);
        let mut calc = Calculator::default();
        for (source, expected) in [
            (
                "={1,2;3,4}",
                vec![
                    Value::Number(1.),
                    Value::Number(2.),
                    Value::Number(3.),
                    Value::Number(4.),
                    Value::Error("#N/A".into()),
                    Value::Error("#N/A".into()),
                ],
            ),
            (
                "=SEQUENCE(4,3)",
                [1., 2., 4., 5., 7., 8.].map(Value::Number).to_vec(),
            ),
            (
                "{={10;11;12}}",
                [10., 10., 11., 11., 12., 12.].map(Value::Number).to_vec(),
            ),
            ("=1/0", vec![Value::Error("#DIV/0!".into()); 6]),
        ] {
            doc.edit(doc.snapshot()?.version(), |tx| {
                edit::set_array_formula(tx, area, source)
            })?;
            let done = recalc(&mut calc, doc, Command::Edit)?;
            assert_eq!(done.spill(pos(id, 0, 0)), Some(area));
            let bytes = session.encode(&done, SaveTarget::NewFile)?;
            let (_, check) = Package::open(&bytes)?;
            let loaded = check.snapshot()?;
            let new = loaded.model().order()[0];
            assert_eq!(
                table(loaded.model(), new)?.formula_kind(0, 0),
                Some(&FormulaKind::Array)
            );
            for i in 0..6 {
                assert_eq!(
                    done.confirmed_result(pos(id, i / 2, i % 2)),
                    Some(&expected[i as usize])
                );
                assert_eq!(
                    loaded.model().formula_cache(pos(new, i / 2, i % 2)),
                    Some(&expected[i as usize])
                );
            }
        }
    }
    Ok(())
}

#[test]
fn dynamic_array_expands_shrinks_and_yields_to_real_input_on_reopen() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        doc.edit(start.version(), |tx| {
            for (column, source) in [(0, "=SUM(D1#)"), (3, "=SEQUENCE(B1,2)"), (7, "=@D1#")] {
                edit::set_value(tx, pos(id, 0, column), CellValue::Formula(source.into()))?;
            }
            edit::set_number_format(tx, pos(id, 2, 4), Some("0.00".into()))?;
            edit::set_value(tx, pos(id, 0, 1), CellValue::Number(3.))
        })?;
        let done = recalc(&mut Calculator::default(), doc, Command::Full)?;
        let mut bytes = session.encode(&done, SaveTarget::NewFile)?;
        let types = part(&bytes, "[Content_Types].xml")?;
        let manifest = roxmltree::Document::parse(&types).unwrap();
        let path = manifest
            .descendants()
            .find(|node| {
                node.attribute("ContentType")
                    .is_some_and(|mime| mime.ends_with("sheetMetadata+xml"))
            })
            .unwrap()
            .attribute("PartName")
            .unwrap()
            .trim_start_matches('/');
        let metadata = part(&bytes, path)?;
        assert!(metadata.contains("XLDAPR"));
        let xml = part(&bytes, SHEET)?;
        assert!(xml.contains("_xlfn.ANCHORARRAY(D1)"));
        // Excel 16.0.20625 stores a typed =@F1# as a plain _xlfn.ANCHORARRAY(F1). Of three rows and two columns it is
        // #VALUE! beside them.
        assert!(!xml.contains("_xlfn.SINGLE("));
        let (_, doc) = Package::open(&bytes)?;
        let state = recalc(&mut Calculator::default(), &doc, Command::Full)?;
        let single = pos(state.model().order()[0], 0, 7);
        let stored = table(state.model(), single.table)?.formula(0, 7).unwrap();
        assert_eq!(from_excel_formula(stored).unwrap(), "=@D1#");
        assert_eq!(state.spill(single), None);
        assert_eq!(
            state.confirmed_result(single),
            Some(&Value::Error("#VALUE!".into()))
        );
        for height in [1u32, 4, 3] {
            let (pkg, doc) = Package::open(&bytes)?;
            let loaded = doc.snapshot()?;
            let id = loaded.model().order()[0];
            let grid = table(loaded.model(), id)?;
            assert_eq!(grid.formula_kind(0, 3), Some(&FormulaKind::Dynamic));
            doc.edit(loaded.version(), |tx| {
                edit::set_value(tx, pos(id, 0, 1), CellValue::Number(height as f64))
            })?;
            let current = recalc(&mut Calculator::default(), &doc, Command::Full)?;
            assert_eq!(
                current.spill(pos(id, 0, 3)),
                Some(range(id, 0, 3, height, 2))
            );
            assert_eq!(
                current.confirmed_result(pos(id, 0, 0)),
                Some(&Value::Number(f64::from(height * (height * 2 + 1))))
            );
            bytes = pkg.encode(&current)?;
            assert_eq!(part(&bytes, path)?, metadata);
            let (_, reopened) = Package::open(&bytes)?;
            let saved = reopened.snapshot()?;
            let id = saved.model().order()[0];
            let grid = table(saved.model(), id)?;
            assert_eq!(grid.number_format(2, 4), Some("0.00"));
            for row in 0..4 {
                assert_eq!(grid.value(row, 4), CellValue::Blank);
                assert_eq!(
                    saved.model().formula_cache(pos(id, row, 4)),
                    (row < height)
                        .then_some(Value::Number(f64::from((row + 1) * 2)))
                        .as_ref()
                );
            }
        }
        let (pkg, doc) = Package::open(&bytes)?;
        let loaded = doc.snapshot()?;
        let id = loaded.model().order()[0];
        let blocker = pos(id, 2, 4);
        doc.edit(loaded.version(), |tx| {
            edit::set_value(tx, blocker, CellValue::Text(ORIGINAL.into()))
        })?;
        let mut calc = Calculator::default();
        let blocked = recalc(&mut calc, &doc, Command::Full)?;
        assert_eq!(blocked.spill(pos(id, 0, 3)), None);
        assert_eq!(
            blocked.confirmed_result(pos(id, 0, 3)),
            Some(&Value::Error("#SPILL!".into()))
        );
        let blocked_bytes = pkg.encode(&blocked)?;
        let (_, check) = Package::open(&blocked_bytes)?;
        let state = check.snapshot()?;
        let check_id = state.model().order()[0];
        assert!(state.model().calculation_settings().full_calc_on_load);
        assert_eq!(
            table(state.model(), check_id)?.value(2, 4),
            CellValue::Text(ORIGINAL.into())
        );
        assert_eq!(state.model().formula_cache(pos(check_id, 1, 4)), None);
        assert_eq!(state.model().formula_cache(pos(check_id, 0, 0)), None);
        doc.edit(blocked.version(), |tx| {
            edit::set_value(tx, blocker, CellValue::Blank)
        })?;
        let ready = recalc(&mut calc, &doc, Command::Edit)?;
        assert_eq!(
            ready.confirmed_result(pos(id, 0, 0)),
            Some(&Value::Number(21.))
        );
        assert_eq!(ready.confirmed_result(blocker), Some(&Value::Number(6.)));
    }
    Ok(())
}

#[test]
fn formulas_that_inherit_a_blocked_array_save_without_a_cache_on_any_sheet() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let mut second = None;
        doc.edit(start.version(), |tx| {
            eoc::table::workbook::rename_sheet(tx, first, "One")?;
            let other = eoc::table::workbook::add_sheet(tx, "Two")?;
            second = Some(other);
            edit::set_value(
                tx,
                pos(first, 0, 3),
                CellValue::Formula("=SEQUENCE(3)".into()),
            )?;
            for (row, source) in ["=SUM(One!D1#)", "=One!D1+1", "=2*3"]
                .into_iter()
                .enumerate()
            {
                let cell = pos(other, row as u32, 0);
                edit::set_value(tx, cell, CellValue::Formula(source.into()))?;
            }
            Ok(())
        })?;
        let other = second.unwrap();
        let mut calc = Calculator::default();
        let good = recalc(&mut calc, doc, Command::Full)?;
        let bytes = session.encode(&good, SaveTarget::NewFile)?;
        assert_eq!(
            good.confirmed_result(pos(other, 0, 0)),
            Some(&Value::Number(6.))
        );

        // The saved file holds usable caches. Blocking the array has to remove the old ones.
        let (package, doc) = Package::open(&bytes)?;
        let loaded = doc.snapshot()?;
        let [first, other] = loaded.model().order() else {
            panic!()
        };
        let (first, other) = (*first, *other);
        let old = loaded.model().formula_cache(pos(other, 1, 0));
        assert_eq!(old, Some(&Value::Number(2.)));
        doc.edit(loaded.version(), |tx| {
            edit::set_value(tx, pos(first, 1, 3), CellValue::Number(9.))
        })?;
        let mut calc = Calculator::default();
        let blocked = recalc(&mut calc, &doc, Command::Full)?;
        let error = Value::Error("#SPILL!".into());
        for row in 0..2 {
            assert_eq!(blocked.confirmed_result(pos(other, row, 0)), Some(&error));
        }
        let (_, reopened) = Package::open(&package.encode(&blocked)?)?;
        let saved = reopened.snapshot()?;
        let [first, other] = saved.model().order() else {
            panic!()
        };
        let (first, other) = (*first, *other);
        assert!(saved.model().calculation_settings().full_calc_on_load);
        for (row, expected) in [None, None, Some(Value::Number(6.))].iter().enumerate() {
            let cache = saved.model().formula_cache(pos(other, row as u32, 0));
            assert_eq!(cache, expected.as_ref(), "{row}");
        }
        let mut calc = Calculator::default();
        let again = recalc(&mut calc, &reopened, Command::Full)?;
        assert_eq!(again.confirmed_result(pos(other, 0, 0)), Some(&error));
        reopened.edit(again.version(), |tx| {
            edit::set_value(tx, pos(first, 1, 3), CellValue::Blank)
        })?;
        let ready = recalc(&mut calc, &reopened, Command::Edit)?;
        for (row, expected) in [6., 2.].into_iter().enumerate() {
            let cell = pos(other, row as u32, 0);
            assert_eq!(ready.confirmed_result(cell), Some(&Value::Number(expected)));
        }
    }
    Ok(())
}

#[test]
fn a_declared_shared_group_must_reconstruct_the_actual_followers() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = base(
            class,
            r#"<row r="1"><c r="A1"><f>B1+$C$1</f></c></row>
        <row r="2"><c r="A2"><f>B2+$C$1</f></c></row>"#,
        )?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        for formula in ["=B2+$C$1", "=B2+$C$2"] {
            let edited = doc.edit(doc.snapshot()?.version(), |tx| {
                let mut grid = table(tx.model(), id)?.clone();
                grid.set_value(1, 0, CellValue::Formula(formula.into()))
                    .unwrap();
                grid.set_formula_regions(vec![eoc_model::FormulaRegion {
                    rows: 0..2,
                    columns: 0..1,
                    kind: FormulaKind::Shared {
                        index: 7,
                        master: (0, 0),
                        members: [(0, 0), (1, 0)].into(),
                    },
                }])
                .unwrap();
                tx.replace(id, Object::Table(grid))
            })?;
            let result = package.encode(&edited);
            if formula == "=B2+$C$1" {
                let saved = result?;
                let (_, reopened) = Package::open(&saved)?;
                let state = reopened.snapshot()?;
                let grid = table(state.model(), state.model().order()[0])?;
                assert!(matches!(
                    grid.formula_kind(1, 0),
                    Some(FormulaKind::Shared { index: 7, .. })
                ));
                assert_eq!(grid.formula(1, 0), Some(formula));
            } else {
                assert_eq!(result, Err(Error::Unrepresentable));
            }
            doc.undo(edited.version())?;
        }
    }
    Ok(())
}

#[test]
fn empty_filter_requests_recalculation_without_leaking_the_last_spill() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        doc.edit(blank.version(), |tx| {
            edit::set_value(tx, pos(id, 0, 0), CellValue::Number(0.))?;
            edit::set_value(
                tx,
                pos(id, 0, 2),
                CellValue::Formula("=FILTER({4;5},{4;5}>A1)".into()),
            )?;
            edit::set_value(tx, pos(id, 2, 2), CellValue::Number(7.))
        })?;
        let full = recalc(&mut Calculator::default(), doc, Command::Full)?;
        assert_eq!(
            full.confirmed_result(pos(id, 1, 2)),
            Some(&Value::Number(5.))
        );
        let bytes = session.encode(&full, SaveTarget::NewFile)?;
        let (book, reopened) = Package::open(&bytes)?;
        let saved = reopened.snapshot()?;
        let id = saved.model().order()[0];
        reopened.edit(saved.version(), |tx| {
            edit::set_value(tx, pos(id, 0, 0), CellValue::Number(5.))
        })?;
        let empty = recalc(&mut Calculator::default(), &reopened, Command::Full)?;
        assert_eq!(
            empty.confirmed_result(pos(id, 0, 2)),
            Some(&Value::Error("#CALC!".into()))
        );
        let (_, cleared) = Package::open(&book.encode(&empty)?)?;
        let result = cleared.snapshot()?;
        let id = result.model().order()[0];
        assert!(result.model().calculation_settings().full_calc_on_load);
        let grid = table(result.model(), id)?;
        assert_eq!(grid.formula_kind(0, 2), Some(&FormulaKind::Dynamic));
        for r in 0..2 {
            assert_eq!(result.model().formula_cache(pos(id, r, 2)), None);
        }
        assert_eq!(grid.value(2, 2), CellValue::Number(7.));
        cleared.edit(result.version(), |tx| {
            edit::set_value(tx, pos(id, 0, 0), CellValue::Number(4.))
        })?;
        let one = recalc(&mut Calculator::default(), &cleared, Command::Full)?;
        assert_eq!(
            one.confirmed_result(pos(id, 0, 2)),
            Some(&Value::Number(5.))
        );
        assert_eq!(one.confirmed_result(pos(id, 1, 2)), None);
    }
    Ok(())
}

#[test]
fn a_volatile_spill_written_by_excel_calculates_resizes_and_yields_to_input() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        doc.edit(start.version(), |tx| {
            let source = "=SEQUENCE(B1,2)+RAND()*0";
            edit::set_value(tx, pos(id, 0, 3), CellValue::Formula(source.into()))?;
            edit::set_value(tx, pos(id, 0, 1), CellValue::Number(3.))
        })?;
        let done = recalc(&mut Calculator::default(), doc, Command::Full)?;
        let plain = session.encode(&done, SaveTarget::NewFile)?;
        let mut xml = part(&plain, SHEET)?;
        for member in ["E1", "D2", "E2", "D3", "E3"] {
            let cell = xml.find(&format!(r#"r="{member}""#)).unwrap();
            let at = cell + xml[cell..].find('>').unwrap() + 1;
            assert!(xml[at..].starts_with("<v"), "{xml}");
            xml.insert_str(at, r#"<f ca="1"/>"#);
        }
        let mut bytes = with_parts(&plain, &[(SHEET, xml.as_bytes())])?;
        for height in [3u32, 1, 4] {
            let (pkg, doc) = Package::open(&bytes)?;
            let loaded = doc.snapshot()?;
            let id = loaded.model().order()[0];
            let grid = table(loaded.model(), id)?;
            assert_eq!(grid.formula_kind(0, 3), Some(&FormulaKind::Dynamic));
            assert_eq!(grid.formula(0, 4), None);
            doc.edit(loaded.version(), |tx| {
                edit::set_value(tx, pos(id, 0, 1), CellValue::Number(height as f64))
            })?;
            let current = recalc(&mut Calculator::default(), &doc, Command::Full)?;
            assert_eq!(
                current.spill(pos(id, 0, 3)),
                Some(range(id, 0, 3, height, 2))
            );
            bytes = pkg.encode(&current)?;
            let (_, reopened) = Package::open(&bytes)?;
            let saved = reopened.snapshot()?;
            let id = saved.model().order()[0];
            for row in 0..4 {
                let expected = (row < height).then_some(Value::Number(f64::from(row * 2 + 2)));
                assert_eq!(
                    saved.model().formula_cache(pos(id, row, 4)),
                    expected.as_ref()
                );
            }
        }
        let marked = with_parts(&plain, &[(SHEET, xml.as_bytes())])?;
        let (pkg, doc) = Package::open(&marked)?;
        let loaded = doc.snapshot()?;
        let id = loaded.model().order()[0];
        doc.edit(loaded.version(), |tx| {
            edit::set_value(tx, pos(id, 2, 4), CellValue::Number(9.))
        })?;
        let blocked = recalc(&mut Calculator::default(), &doc, Command::Full)?;
        assert_eq!(blocked.spill(pos(id, 0, 3)), None);
        let (_, check) = Package::open(&pkg.encode(&blocked)?)?;
        let state = check.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(table(state.model(), id)?.value(2, 4), CellValue::Number(9.));
        assert_eq!(state.model().formula_cache(pos(id, 1, 4)), None);
    }
    Ok(())
}

#[test]
fn a_spill_that_ends_leaves_no_stored_number_visible() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut context = Session::default();
        let id = context.create(Xlsx(class))?;
        let doc = context.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        doc.edit(start.version(), |tx| {
            edit::set_value(tx, pos(sheet, 0, 0), CellValue::Number(3.))?;
            edit::set_value(
                tx,
                pos(sheet, 0, 5),
                CellValue::Formula("=SEQUENCE(A1)".into()),
            )
        })?;
        let full = recalc(&mut Calculator::default(), doc, Command::Full)?;
        let saved = context.encode(&full, SaveTarget::NewFile)?;
        let (_, doc) = Package::open(&saved)?;
        let opened = doc.snapshot()?;
        let sheet = opened.model().order()[0];
        let shown = |snapshot: &Snapshot| {
            [0, 1, 2].map(|row| eoc::table::grid::shown_text(snapshot, pos(sheet, row, 5)).unwrap())
        };
        assert_eq!(shown(&opened), ["1", "2", "3"]);
        let mut calc = Calculator::default();
        for (input, expected) in [
            (CellValue::Number(0.), ["#CALC!", "", ""]),
            (CellValue::Number(2.), ["1", "2", ""]),
            (CellValue::Text("x".into()), ["#VALUE!", "", ""]),
        ] {
            doc.edit(doc.snapshot()?.version(), |tx| {
                edit::set_value(tx, pos(sheet, 0, 0), input)
            })?;
            let next = recalc(&mut calc, &doc, Command::Edit)?;
            assert_eq!(shown(&next), expected);
        }
    }
    Ok(())
}
