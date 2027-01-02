use super::xlsx_groups::{
    calculate, cell, check_tables, numbers, scenarios, shared_book, shared_cells,
};
use super::*;
use eoc::model::{CellRange, CellValue, FormulaKind};
use eoc::table::{calculation::DataTable, edit, workbook::table};
use eoc_io::{ConversionEffect, ConversionSubject};

const SHEET: &str = "xl/worksheets/sheet1.xml";

fn versions() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| matches!(format, Ods(_)))
}

fn profiles() -> [(Conformance, Conformance); 2] {
    [(Strict, Transitional), (Transitional, Strict)]
}

fn converted(bytes: &[u8], target: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let state = session.document(id)?.snapshot()?;
    session.plan_conversion(&state, target)?.encode_confirmed()
}

fn refused(bytes: &[u8], target: FileFormat) -> Result<()> {
    let (package, doc) = Package::open(bytes)?;
    let source = doc.snapshot()?;
    let result = package
        .plan_conversion(&source, target)
        .and_then(|plan| plan.encode_confirmed());
    assert_eq!(result, Err(Error::Unrepresentable));
    assert_eq!(doc.snapshot()?.version(), source.version());
    assert_eq!(part(&package.encode(&source)?, SHEET)?, part(bytes, SHEET)?);
    Ok(())
}

#[test]
fn shared_members_expand_only_for_ods_and_name_the_source_master_in_the_plan() -> Result<()> {
    let values = [
        (2, 2, 44.),
        (2, 3, 100.),
        (3, 2, 68.),
        (3, 3, 72.),
        (0, 5, 284.),
    ];
    for (class, other) in profiles() {
        let source = shared_book(class)?;
        let xml = part(&source, SHEET)?;
        let (package, doc) = Package::open(&source)?;
        let saved = doc.snapshot()?;
        let grid = table(saved.model(), saved.model().order()[0])?;
        let same = package.plan_conversion(&saved, Xlsx(other))?;
        assert!(!same.differences().iter().any(|d| matches!(
            &d.subject, ConversionSubject::Markup { name, .. } if name == "si" || name == "f"
        )));
        let bytes = same.encode_confirmed()?;
        let (_, copy) = Package::open(&bytes)?;
        let loaded = copy.snapshot()?;
        shared_cells(&loaded, "=A1*10")?;
        numbers(&loaded, &values, false);
        numbers(&calculate(&copy, &loaded), &values, true);
        for ods in versions() {
            let plan = package.plan_conversion(&saved, ods)?;
            let changes: Vec<_> = plan
                .differences()
                .iter()
                .filter_map(|d| {
                    let ConversionSubject::Markup { part, name, bytes } = &d.subject else {
                        return None;
                    };
                    (part == SHEET && (name == "si" || name == "f"))
                        .then_some((bytes.clone(), d.effect))
                })
                .collect();
            let start = xml.find(r#"si="7""#).unwrap();
            assert_eq!(changes, [(start..start + 6, ConversionEffect::Flatten)]);
            assert!(plan.requires_confirmation());
            let open = plan.encode_confirmed()?;
            let back = converted(&open, Xlsx(other))?;
            for (bytes, format) in [(&open, ods), (&back, Xlsx(other))] {
                let (target, reopened) = Package::open(bytes)?;
                assert_eq!(target.input(), Input::Document(format));
                let copy = reopened.snapshot()?;
                let current = table(copy.model(), copy.model().order()[0])?;
                assert!(current.formula_regions().is_empty());
                for (r, c, _) in values {
                    assert_eq!(current.formula_kind(r, c), Some(&FormulaKind::Ordinary));
                    let plain = grid
                        .formula(r, c)
                        .map(|source| source.replace("'Sheet2'", "Sheet2"));
                    assert_eq!(current.formula(r, c), plain.as_deref());
                }
                numbers(&copy, &values, false);
                numbers(&calculate(&reopened, &copy), &values, true);
            }
        }
    }
    Ok(())
}

fn area(id: ObjectId, first_column: u32, row_count: u32) -> CellRange {
    CellRange {
        table: id,
        first_row: 0,
        first_column,
        row_count,
        column_count: 2,
    }
}

fn arrays(class: Conformance, fixed: &str, dynamic: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let key = session.create(Xlsx(class))?;
    let doc = session.document(key)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let state = doc.edit(start.version(), |tx| {
        edit::set_value(tx, cell(id, 0, 0), CellValue::Number(2.))?;
        edit::set_array_formula(tx, area(id, 2, 2), fixed)?;
        edit::set_value(tx, cell(id, 0, 5), CellValue::Formula(dynamic.into()))?;
        edit::set_value(
            tx,
            cell(id, 0, 8),
            CellValue::Formula("=SUM(F1#)+SUM(C1:D2)".into()),
        )
    })?;
    session.encode(&calculate(doc, &state), SaveTarget::NewFile)
}

fn check_arrays(bytes: &[u8], format: FileFormat) -> Result<()> {
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(format));
    let saved = doc.snapshot()?;
    let id = saved.model().order()[0];
    let sheet = table(saved.model(), id)?;
    assert_eq!(sheet.formula_regions().len(), 2);
    for (column, kind) in [(2, FormulaKind::Array), (5, FormulaKind::Dynamic)] {
        let group = sheet.formula_region(1, column + 1).unwrap();
        assert_eq!(group.kind, kind);
        assert_eq!(group.range(id), area(id, column, 2));
        assert_eq!(sheet.value(1, column + 1), CellValue::Blank);
    }
    assert_eq!(sheet.formula_kind(0, 8), Some(&FormulaKind::Ordinary));
    let original = [
        (0, 2, 10.),
        (0, 3, 20.),
        (1, 2, 30.),
        (1, 3, 40.),
        (0, 5, 1.),
        (0, 6, 2.),
        (1, 5, 3.),
        (1, 6, 4.),
        (0, 8, 110.),
    ];
    numbers(&saved, &original, false);
    let first = calculate(&doc, &saved);
    numbers(&first, &original, true);
    let expanded = doc.edit(first.version(), |tx| {
        edit::set_value(tx, cell(id, 0, 0), CellValue::Number(3.))
    })?;
    let changed = calculate(&doc, &expanded);
    assert_eq!(changed.spill(cell(id, 0, 2)), Some(area(id, 2, 2)));
    assert_eq!(changed.spill(cell(id, 0, 5)), Some(area(id, 5, 3)));
    numbers(
        &changed,
        &[(1, 3, 40.), (2, 5, 5.), (2, 6, 6.), (0, 8, 121.)],
        true,
    );
    Ok(())
}

#[test]
fn fixed_and_resizable_arrays_keep_their_extents_caches_and_spill_references() -> Result<()> {
    for (class, other) in profiles() {
        let bytes = arrays(class, "={10,20;30,40}", "=SEQUENCE(A1,2)")?;
        check_arrays(&converted(&bytes, Xlsx(other))?, Xlsx(other))?;
        for ods in versions() {
            let open = converted(&bytes, ods)?;
            let xml = part(&open, "content.xml")?;
            assert_eq!(xml.matches("number-matrix-rows-spanned=").count(), 2);
            assert_eq!(xml.matches("number-matrix-columns-spanned=").count(), 2);
            assert!(xml.contains("COM.MICROSOFT.SEQUENCE("));
            assert!(xml.contains("COM.MICROSOFT.ANCHORARRAY("));
            check_arrays(&open, ods)?;
            let back = converted(&open, Xlsx(other))?;
            let xml = part(&back, SHEET)?;
            assert_eq!(xml.matches(r#"t="array""#).count(), 2);
            assert_eq!(xml.matches(" cm=").count(), 1);
            assert!(xml.contains("_xlfn.ANCHORARRAY(F1)"));
            check_arrays(&back, Xlsx(other))?;
        }
    }
    Ok(())
}

#[test]
fn matrix_members_keep_boolean_text_number_and_supported_error_caches() -> Result<()> {
    use eoc::model::CalculatedValue as Value;
    for (class, other) in profiles() {
        for (formula, last) in [
            (r#"={1.25,TRUE;"00123",FALSE}"#, Value::Boolean(false)),
            (r#"={1.25,TRUE;"00123",#N/A}"#, Value::Error("#N/A".into())),
        ] {
            let source = arrays(class, formula, "=SEQUENCE(A1,2)")?;
            let expected = [
                (0, 2, Value::Number(1.25)),
                (0, 3, Value::Boolean(true)),
                (1, 2, Value::Text("00123".into())),
                (1, 3, last),
            ];
            for ods in versions() {
                if matches!(ods, Ods(OdfVersion::V1_2 | OdfVersion::V1_3))
                    && matches!(expected[3].2, Value::Error(_))
                {
                    refused(&source, ods)?;
                    continue;
                }
                let open = converted(&source, ods)?;
                let back = converted(&open, Xlsx(other))?;
                for bytes in [&open, &back] {
                    let (_, doc) = Package::open(bytes)?;
                    let saved = doc.snapshot()?;
                    let id = saved.model().order()[0];
                    let grid = table(saved.model(), id)?;
                    let computed = calculate(&doc, &saved);
                    for (r, c, value) in &expected {
                        let address = cell(id, *r, *c);
                        assert_eq!(grid.formula_kind(*r, *c), Some(&FormulaKind::Array));
                        assert_eq!(saved.model().formula_cache(address), Some(value));
                        assert_eq!(saved.confirmed_result(address), None);
                        assert_eq!(computed.confirmed_result(address), Some(value));
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn changing_an_input_without_recalculation_drops_only_the_affected_group_caches() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = arrays(class, "={10,20;30,40}", "=SEQUENCE(A1,2)")?;
        let (package, doc) = Package::open(&source)?;
        let saved = doc.snapshot()?;
        let sheet = saved.model().order()[0];
        let pending = doc.edit(saved.version(), |tx| {
            edit::set_value(tx, cell(sheet, 0, 0), CellValue::Number(3.))
        })?;
        assert!(pending.calculated_cells().next().is_none());
        for ods in versions() {
            let open = package.plan_conversion(&pending, ods)?.encode_confirmed()?;
            let (_, copy) = Package::open(&open)?;
            let loaded = copy.snapshot()?;
            let id = loaded.model().order()[0];
            let grid = table(loaded.model(), id)?;
            assert_eq!(grid.formula_kind(1, 6), Some(&FormulaKind::Dynamic));
            for (r, c) in [(0, 5), (0, 6), (1, 5), (1, 6), (0, 8)] {
                assert_eq!(loaded.model().formula_cache(cell(id, r, c)), None);
            }
            numbers(
                &loaded,
                &[(0, 2, 10.), (0, 3, 20.), (1, 2, 30.), (1, 3, 40.)],
                false,
            );
            let ready = calculate(&copy, &loaded);
            numbers(&ready, &[(2, 5, 5.), (2, 6, 6.), (0, 8, 121.)], true);
        }
        assert_eq!(doc.snapshot()?.version(), pending.version());
        numbers(&saved, &[(1, 6, 4.), (0, 8, 110.)], false);
    }
    Ok(())
}

#[test]
fn an_ambiguous_matrix_root_cannot_change_the_resize_contract() -> Result<()> {
    for (fixed, dynamic) in [
        ("=SEQUENCE(2,2)", "=SEQUENCE(A1,2)"),
        ("={10,20;30,40}", "={1,2;3,4}"),
    ] {
        let source = arrays(Strict, fixed, dynamic)?;
        let (_, doc) = Package::open(&source)?;
        let saved = doc.snapshot()?;
        let sheet = table(saved.model(), saved.model().order()[0])?;
        assert_eq!(sheet.formula_kind(0, 2), Some(&FormulaKind::Array));
        assert_eq!(sheet.formula_kind(0, 5), Some(&FormulaKind::Dynamic));
        for ods in versions() {
            refused(&source, ods)?;
        }
    }
    Ok(())
}

fn trials(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let key = session.create(Xlsx(class))?;
    let doc = session.document(key)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let entered = doc.edit(start.version(), |tx| {
        for (r, c, n) in [
            (0, 0, 2.),
            (1, 0, 3.),
            (1, 2, 4.),
            (1, 3, 5.),
            (5, 1, 6.),
            (6, 1, 7.),
            (1, 6, 4.),
            (1, 7, 5.),
            (2, 5, 6.),
            (3, 5, 7.),
        ] {
            edit::set_value(tx, cell(id, r, c), CellValue::Number(n))?;
        }
        for (r, c, source) in [(2, 1, "=A1+10"), (4, 2, "=A2*2"), (1, 5, "=A1*A2")] {
            edit::set_value(tx, cell(id, r, c), CellValue::Formula(source.into()))?;
        }
        for spec in scenarios(id) {
            spec.insert(tx)?;
        }
        Ok(())
    })?;
    session.encode(&calculate(doc, &entered), SaveTarget::NewFile)
}

fn check_trials(bytes: &[u8], format: FileFormat) -> Result<()> {
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(format));
    let saved = doc.snapshot()?;
    let id = saved.model().order()[0];
    let grid = table(saved.model(), id)?;
    assert_eq!(grid.formula_regions().len(), 3);
    for spec in scenarios(id) {
        assert_eq!(DataTable::from_sheet(saved.model(), spec.results), Ok(spec));
    }
    let expected = [
        (2, 2, 14.),
        (2, 3, 15.),
        (5, 2, 12.),
        (6, 2, 14.),
        (2, 6, 24.),
        (2, 7, 30.),
        (3, 6, 28.),
        (3, 7, 35.),
    ];
    numbers(&saved, &expected, false);
    numbers(&calculate(&doc, &saved), &expected, true);
    let edited = doc.edit(doc.snapshot()?.version(), |tx| {
        edit::set_value(tx, cell(id, 3, 5), CellValue::Number(8.))
    })?;
    numbers(&calculate(&doc, &edited), &[(3, 6, 32.), (3, 7, 40.)], true);
    Ok(())
}

#[test]
fn one_and_two_input_tables_translate_each_substitution_and_restore_the_original_group()
-> Result<()> {
    for (class, other) in profiles() {
        let source = trials(class)?;
        let copy = converted(&source, Xlsx(other))?;
        check_tables(&copy)?;
        check_trials(&copy, Xlsx(other))?;
        for ods in versions() {
            let open = converted(&source, ods)?;
            let xml = part(&open, "content.xml")?;
            assert_eq!(xml.matches("MULTIPLE.OPERATIONS(").count(), 8);
            assert!(!xml.contains("=TABLE("));
            check_trials(&open, ods)?;
            let back = converted(&open, Xlsx(other))?;
            check_tables(&back)?;
            check_trials(&back, Xlsx(other))?;
        }
    }
    Ok(())
}

#[test]
fn calculated_columns_stay_bound_to_the_table_when_the_destination_can_represent_it() -> Result<()>
{
    for (class, other) in profiles() {
        let (source, definition) = structured::sample(class)?;
        let bytes = converted(&source, Xlsx(other))?;
        structured::check_package(&bytes, other, &definition)?;
        let (_, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let grid = table(state.model(), state.model().order()[0])?;
        for row in [2, 3] {
            assert_eq!(
                grid.formula_kind(row, 3),
                Some(&FormulaKind::CalculatedColumn)
            );
        }
        numbers(
            &calculate(&doc, &state),
            &[(2, 3, 10.), (3, 3, 21.), (0, 7, 31.)],
            true,
        );
        for ods in versions() {
            refused(&source, ods)?;
        }
    }
    Ok(())
}
