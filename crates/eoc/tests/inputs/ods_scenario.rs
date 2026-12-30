use super::*;
use eoc::model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, FormulaKind,
};
use eoc::table::{
    calculation::{Calculator, Command, DataTable},
    edit::{set_number_format, set_value},
    eval::Context,
    workbook::table,
};

const FILE: &str = "content.xml";
const FIRST: &str = "MULTIPLE.OPERATIONS([.$D$2];[.$A$2];[.$D3];[.$A$1];[.E$2])";

#[derive(Clone, Copy, Eq, PartialEq)]
enum Axis {
    Row,
    Column,
    Both,
}

fn versions() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| matches!(format, Ods(_)))
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn spec(sheet: ObjectId, axis: Axis) -> DataTable {
    DataTable {
        results: CellRange {
            table: sheet,
            first_row: 2,
            first_column: 4,
            row_count: 2,
            column_count: 2,
        },
        row_input: (axis != Axis::Column).then_some(cell(sheet, 0, 0)),
        column_input: (axis != Axis::Row).then_some(cell(sheet, 1, 0)),
    }
}

fn full(doc: &Document) -> Result<Snapshot> {
    let context = Context {
        now: 0.,
        seed: 21,
        cell_limit: 4096,
    };
    let result = Calculator::default()
        .calculate(doc, doc.snapshot()?.version(), Command::Full, context)
        .unwrap();
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    assert!(result.cycles.is_empty());
    assert!(result.snapshot.pending_formulas().next().is_none());
    Ok(result.snapshot)
}

fn fixture(format: FileFormat, axis: Axis) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let base = doc.snapshot()?;
    let sheet = base.model().order()[0];
    let f = |s: &str| CellValue::Formula(s.into());
    let inserted = doc.edit(base.version(), |tx| {
        for (r, c, value) in [
            (0, 0, CellValue::Number(2.)),
            (1, 0, CellValue::Number(3.)),
            (0, 1, f("=A1*2")),
            (1, 1, f("=B1+A2")),
            (1, 3, f("=B2*10")),
            (0, 7, CellValue::Text("00123".into())),
        ] {
            set_value(tx, cell(sheet, r, c), value)?;
        }
        for (offset, formula, top, left) in [(0, "=A1+A2", 4., 7.), (1, "=A1*A2", 5., 11.)] {
            set_value(
                tx,
                cell(sheet, 1, 4 + offset),
                if axis == Axis::Column {
                    f(formula)
                } else {
                    CellValue::Number(top)
                },
            )?;
            set_value(
                tx,
                cell(sheet, 2 + offset, 3),
                if axis == Axis::Row {
                    f(formula)
                } else {
                    CellValue::Number(left)
                },
            )?;
        }
        set_number_format(tx, cell(sheet, 3, 5), Some("0.00".into()))?;
        spec(sheet, axis).insert(tx)
    })?;
    let raw = session.encode(&inserted, SaveTarget::NewFile)?;
    let (_, uncomputed) = Package::open(&raw)?;
    verify(&uncomputed.snapshot()?, axis, None)?;
    let calculated = full(doc)?;
    assert_eq!(
        calculated.spill(cell(sheet, 2, 4)),
        Some(spec(sheet, axis).results)
    );
    session.encode(&calculated, SaveTarget::NewFile)
}

fn verify(snapshot: &Snapshot, axis: Axis, expected: Option<[f64; 4]>) -> Result<()> {
    let model = snapshot.model();
    let sheet = model.order()[0];
    let tab = table(model, sheet)?;
    let range = spec(sheet, axis).results;
    assert_eq!(tab.formula_regions().len(), 1);
    assert_eq!(tab.formula_regions()[0].kind, FormulaKind::DataTable);
    assert_eq!(tab.formula_regions()[0].range(sheet), range);
    assert_eq!(
        DataTable::from_sheet(model, range).unwrap(),
        spec(sheet, axis)
    );
    assert_eq!(
        tab.formula(2, 4),
        Some(match axis {
            Axis::Row => "=TABLE($A$1,)",
            Axis::Column => "=TABLE(,$A$2)",
            Axis::Both => "=TABLE($A$1,$A$2)",
        })
    );
    assert_eq!(tab.number_format(3, 5), Some("0.00"));
    assert_eq!(tab.value(0, 7), CellValue::Text("00123".into()));
    for i in 0..4 {
        let at = cell(sheet, 2 + i / 2, 4 + i % 2);
        if i > 0 {
            assert_eq!(tab.value(at.row, at.column), CellValue::Blank);
        }
        let value = expected.map(|v| Value::Number(v[i as usize]));
        assert_eq!(model.formula_cache(at), value.as_ref());
        assert_eq!(snapshot.confirmed_result(at), None);
    }
    Ok(())
}

#[test]
fn one_and_two_variable_trials_bind_headers_and_templates_on_all_ods_profiles() -> Result<()> {
    for format in versions() {
        for (axis, first, last, expected) in [
            (
                Axis::Row,
                "MULTIPLE.OPERATIONS([.$D3];[.$A$1];[.E$2])",
                "MULTIPLE.OPERATIONS([.$D4];[.$A$1];[.F$2])",
                [7., 8., 12., 15.],
            ),
            (
                Axis::Column,
                "MULTIPLE.OPERATIONS([.E$2];[.$A$2];[.$D3])",
                "MULTIPLE.OPERATIONS([.F$2];[.$A$2];[.$D4])",
                [9., 14., 13., 22.],
            ),
            (
                Axis::Both,
                FIRST,
                "MULTIPLE.OPERATIONS([.$D$2];[.$A$2];[.$D4];[.$A$1];[.F$2])",
                [150., 170., 190., 210.],
            ),
        ] {
            let bytes = fixture(format, axis)?;
            let xml = part(&bytes, FILE)?;
            assert_eq!(xml.matches("MULTIPLE.OPERATIONS(").count(), 4);
            assert!(xml.contains(first) && xml.contains(last));
            assert!(!xml.contains(":=TABLE(") && !xml.contains("number-matrix-"));
            let (file, doc) = Package::open(&bytes)?;
            let loaded = doc.snapshot()?;
            verify(&loaded, axis, Some(expected))?;
            assert_eq!(part(&file.encode(&loaded)?, FILE)?, xml);
            let current = full(&doc)?;
            let sheet = current.model().order()[0];
            for i in 0..4 {
                let at = cell(sheet, 2 + i / 2, 4 + i % 2);
                assert_eq!(
                    current.confirmed_result(at),
                    Some(&Value::Number(expected[i as usize]))
                );
            }
            assert_eq!(part(&file.encode(&current)?, FILE)?, xml);
        }
    }
    Ok(())
}

#[test]
fn an_input_edit_expires_every_substitution_and_removal_keeps_the_templates_and_style() -> Result<()>
{
    for format in versions() {
        let raw = fixture(format, Axis::Both)?;
        let changed = part(&raw, FILE)?.replace(
            FIRST,
            "multiple.operations([.$D$2];[.$A$1];[.E$2];[.$A$2];[.$D3])",
        );
        let bytes = with_parts(&raw, &[(FILE, changed.as_bytes())])?;
        let (file, doc) = Package::open(&bytes)?;
        let original = doc.snapshot()?;
        let sheet = original.model().order()[0];
        verify(&original, Axis::Both, Some([150., 170., 190., 210.]))?;
        assert!(
            doc.edit(original.version(), |tx| set_value(
                tx,
                cell(sheet, 3, 5),
                CellValue::Number(0.)
            ))
            .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), original.version());
        let edited = doc.edit(original.version(), |tx| {
            set_value(tx, cell(sheet, 1, 4), CellValue::Number(8.))
        })?;
        let (_, stale) = Package::open(&file.encode(&edited)?)?;
        verify(&stale.snapshot()?, Axis::Both, None)?;
        let calculated = full(&doc)?;
        let raw = file.encode(&calculated)?;
        assert!(
            part(&raw, FILE)?
                .contains("multiple.operations([.$D$2];[.$A$1];[.E$2];[.$A$2];[.$D3])")
        );
        let (file, loaded) = Package::open(&raw)?;
        let updated = loaded.snapshot()?;
        verify(&updated, Axis::Both, Some([230., 170., 270., 210.]))?;
        let sheet = updated.model().order()[0];
        let removed = loaded.edit(updated.version(), |tx| spec(sheet, Axis::Both).remove(tx))?;
        let output = file.encode(&removed)?;
        assert!(
            !part(&output, FILE)?
                .to_ascii_uppercase()
                .contains("MULTIPLE.OPERATIONS(")
        );
        let (_, reopened) = Package::open(&output)?;
        let clean = reopened.snapshot()?;
        let id = clean.model().order()[0];
        let tab = table(clean.model(), id)?;
        assert!(tab.formula_regions().is_empty());
        assert_eq!(tab.formula(1, 3), Some("=B2*10"));
        assert_eq!(tab.value(1, 4), CellValue::Number(8.));
        assert_eq!(tab.number_format(3, 5), Some("0.00"));
        for r in 2..4 {
            for c in 4..6 {
                assert_eq!(tab.value(r, c), CellValue::Blank);
                assert_eq!(clean.model().formula_cache(cell(id, r, c)), None);
            }
        }
        let restored = loaded.undo(removed.version())?;
        assert_eq!(part(&file.encode(&restored)?, FILE)?, part(&raw, FILE)?);
    }
    Ok(())
}

#[test]
fn isolated_or_unaligned_substitutions_remain_protected_and_plain_table_is_never_serialized()
-> Result<()> {
    for format in versions() {
        let raw = fixture(format, Axis::Both)?;
        let xml = part(&raw, FILE)?;
        for changed in [
            xml.replace("MULTIPLE.OPERATIONS([.$D$2]", "MULTIPLE.OPERATIONS([.$B$2]"),
            xml.replace(
                FIRST,
                "MULTIPLE.OPERATIONS([.$D$2];[.$A$1];[.$D3];[.$A$1];[.E$2])",
            ),
            xml.replace(FIRST, "MULTIPLE.OPERATIONS([.$D$2];[.$A$2];[.$D3];[.$A$1])"),
        ] {
            assert_ne!(xml, changed);
            let original = with_parts(&raw, &[(FILE, changed.as_bytes())])?;
            let (file, doc) = Package::open(&original)?;
            let base = doc.snapshot()?;
            let sheet = base.model().order()[0];
            let tab = table(base.model(), sheet)?;
            assert!(tab.formula_regions().is_empty());
            assert!(tab.formula(2, 4).is_none());
            assert!(
                doc.edit(base.version(), |tx| set_value(
                    tx,
                    cell(sheet, 2, 4),
                    CellValue::Blank
                ))
                .is_err()
            );
            assert_eq!(part(&file.encode(&base)?, FILE)?, changed);
        }
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let sheet = blank.model().order()[0];
        let bad = doc.edit(blank.version(), |tx| {
            set_value(
                tx,
                cell(sheet, 2, 4),
                CellValue::Formula("=TABLE(A1,A2)".into()),
            )
        })?;
        assert_eq!(
            session.encode(&bad, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        assert_eq!(doc.snapshot()?.version(), bad.version());
    }
    Ok(())
}
