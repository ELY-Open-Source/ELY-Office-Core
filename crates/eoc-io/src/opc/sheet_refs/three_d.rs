use super::*;
use crate::{Conformance, FileFormat, Package};
use eoc_model::{
    CalculatedValue, CellAddress, CellValue, Document as BookDocument, SheetVisibility, Snapshot,
};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::edit::set_value;
use eoc_table::eval::Context;
use eoc_table::workbook::{
    add_sheet, define_name, move_sheet, removal, rename_sheet, set_visibility, table,
};

const FORWARD_REVERSE: &str = "=SUM('S1:S3'!A1,'S3:S1'!B1)";
const DEFINED: &str = "=SUM('S1:S3'!C1)";

fn workbook(class: Conformance) -> Result<(Package, eoc_model::Document)> {
    let (package, doc) = Package::create(FileFormat::Xlsx(class))?;
    let start = doc.snapshot()?;
    let summary = start.model().order()[0];
    let staged = doc.edit(start.version(), |tx| {
        for name in ["S1", "S2", "S3"] {
            add_sheet(tx, name)?;
        }
        set_value(
            tx,
            CellAddress {
                table: summary,
                row: 0,
                column: 0,
            },
            CellValue::Formula(FORWARD_REVERSE.into()),
        )?;
        define_name(tx, None, "AllYears", DEFINED)
    })?;
    Package::open(&package.encode(&staged)?)
}

fn verify(
    package: &Package,
    snapshot: &Snapshot,
    formula: &str,
    name: &str,
    members: &[&str],
) -> Result<()> {
    let (_, loaded) = Package::open(&package.encode(snapshot)?)?;
    let opened = loaded.snapshot()?;
    let model = opened.model();
    let sheets: Vec<_> = model
        .order()
        .iter()
        .map(|&id| (id, model.sheet(id).unwrap().name.as_str()))
        .collect();
    for (&old, &(new, _)) in snapshot.model().order().iter().zip(&sheets) {
        assert_eq!(snapshot.model().sheet(old), model.sheet(new));
    }
    assert_eq!(sheets.len(), snapshot.model().order().len());
    let summary = sheets[0].0;
    let source = table(model, summary)?.formula(0, 0).unwrap();
    let defined = &model.defined_name(None, "AllYears").unwrap().formula;
    assert_eq!(source, formula);
    assert_eq!(defined, name);
    let expected: Vec<_> = members
        .iter()
        .map(|sheet| model.sheet_by_name(sheet).unwrap())
        .collect();
    for (value, count) in [(source, 2), (defined.as_str(), 1)] {
        let parsed = formula::parse(value).unwrap();
        assert_eq!(parsed.references().len(), count);
        for reference in parsed.references() {
            let areas = reference.jump(summary, &sheets).unwrap();
            assert!(areas.iter().map(|r| r.table).eq(expected.iter().copied()));
        }
    }
    Ok(())
}

#[test]
fn removal_keeps_interior_bindings_and_shrinks_both_directions() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = workbook(class)?;
        let start = doc.snapshot()?;
        let ids = start.model().order();
        let pending = removal(&start, ids[2])?;
        assert_eq!(pending.impacts().len(), 2);
        let middle = pending.confirm(&doc)?;
        verify(&package, &middle, FORWARD_REVERSE, DEFINED, &["S1", "S3"])?;
        let restored = doc.undo(middle.version())?;
        verify(
            &package,
            &restored,
            FORWARD_REVERSE,
            DEFINED,
            &["S1", "S2", "S3"],
        )?;
        let first = removal(&restored, ids[1])?.confirm(&doc)?;
        verify(
            &package,
            &first,
            "=SUM('S2:S3'!A1,'S3:S2'!B1)",
            "=SUM('S2:S3'!C1)",
            &["S2", "S3"],
        )?;
        let last = removal(&first, ids[3])?.confirm(&doc)?;
        verify(
            &package,
            &last,
            "=SUM('S2'!A1,'S2'!B1)",
            "=SUM('S2'!C1)",
            &["S2"],
        )?;
    }
    Ok(())
}

#[test]
fn verified_order_includes_new_hidden_tabs_and_excludes_moved_tabs() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = workbook(class)?;
        let start = doc.snapshot()?;
        let ids = start.model().order();
        let changed = doc.edit(start.version(), |tx| {
            move_sheet(tx, ids[2], 3)?;
            let added = add_sheet(tx, "S4")?;
            move_sheet(tx, added, 2)?;
            set_visibility(tx, added, SheetVisibility::Hidden)?;
            rename_sheet(tx, ids[3], "A' B")
        })?;
        verify(
            &package,
            &changed,
            "=SUM('S1:A'' B'!A1,'A'' B:S1'!B1)",
            "=SUM('S1:A'' B'!C1)",
            &["S1", "S4", "A' B"],
        )?;
    }
    Ok(())
}

#[test]
fn stale_endpoints_cannot_be_captured_even_when_the_other_endpoint_changes() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        for (reuse, rename) in [(false, false), (true, false), (true, true)] {
            let (package, doc) = workbook(class)?;
            let start = doc.snapshot()?;
            let changed = doc.edit(start.version(), |tx| {
                tx.remove(start.model().order()[1])?;
                if reuse {
                    add_sheet(tx, "S1")?;
                }
                if rename {
                    rename_sheet(tx, start.model().order()[3], "S4")?;
                }
                Ok(())
            })?;
            assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}

#[test]
fn unresolved_external_spans_do_not_bypass_structural_checks() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = workbook(class)?;
        let mut base = doc.snapshot()?;
        for source in ["=SUM(S1:S4!A1)", "=[1]S1:S3!A1"] {
            let changed = doc.edit(base.version(), |tx| {
                move_sheet(tx, base.model().order()[2], 3)?;
                define_name(tx, None, "Tax", source)
            })?;
            assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
            base = doc.undo(changed.version())?;
        }
    }
    Ok(())
}

const LITERAL: &str = r#"=INDIRECT("S1!B2")"#;
const LOCAL: &str = r#"=INDIRECT("$B$2")"#;

fn address(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn literal_book(class: Conformance) -> Result<(Package, BookDocument)> {
    let (package, doc) = Package::create(FileFormat::Xlsx(class))?;
    let start = doc.snapshot()?;
    let summary = start.model().order()[0];
    let staged = doc.edit(start.version(), |tx| {
        let first = add_sheet(tx, "S1")?;
        let second = add_sheet(tx, "S2")?;
        for (sheet, number) in [(summary, 11.0), (first, 42.0), (second, 7.0)] {
            set_value(tx, address(sheet, 1, 1), CellValue::Number(number))?;
        }
        set_value(
            tx,
            address(summary, 0, 0),
            CellValue::Formula(LITERAL.into()),
        )?;
        set_value(tx, address(summary, 1, 0), CellValue::Formula(LOCAL.into()))
    })?;
    Package::open(&package.encode(&staged)?)
}

fn check_indirect(
    package: &Package,
    doc: &BookDocument,
    class: Conformance,
    sheets: &[&str],
    source: &str,
    value: f64,
) -> Result<Snapshot> {
    assert_eq!(
        package.input(),
        crate::Input::Document(FileFormat::Xlsx(class))
    );
    let opened = doc.snapshot()?;
    let model = opened.model();
    let names = model
        .order()
        .iter()
        .map(|&id| model.sheet(id).unwrap().name.as_str());
    assert!(names.eq(sheets.iter().copied()));
    let summary = model.sheet_by_name("Sheet1").unwrap();
    assert_eq!(table(model, summary)?.formula(0, 0), Some(source));
    assert_eq!(table(model, summary)?.formula(1, 0), Some(LOCAL));
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 32,
    };
    let report = Calculator::default()
        .calculate(doc, opened.version(), Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty());
    assert!(report.cycles.is_empty());
    for (row, expected) in [(0, value), (1, 11.0)] {
        assert_eq!(
            report.snapshot.confirmed_result(address(summary, row, 0)),
            Some(&CalculatedValue::Number(expected))
        );
    }
    Ok(report.snapshot)
}

#[test]
fn literal_indirect_follows_internal_cells_across_creation_reorder_and_same_target_edits()
-> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = literal_book(class)?;
        let start = check_indirect(
            &package,
            &doc,
            class,
            &["Sheet1", "S1", "S2"],
            LITERAL,
            42.0,
        )?;
        let moved = doc.edit(start.version(), |tx| {
            move_sheet(tx, start.model().order()[1], 0)
        })?;
        let (package, doc) = Package::open(&package.encode(&moved)?)?;
        let loaded = check_indirect(
            &package,
            &doc,
            class,
            &["S1", "Sheet1", "S2"],
            LITERAL,
            42.0,
        )?;
        let revised = r#"=1+INDIRECT("'s1'!$B$2")"#;
        let edited = doc.edit(loaded.version(), |tx| {
            rename_sheet(tx, loaded.model().order()[2], "S3")?;
            set_value(
                tx,
                address(loaded.model().order()[1], 0, 0),
                CellValue::Formula(revised.into()),
            )
        })?;
        let (package, doc) = Package::open(&package.encode(&edited)?)?;
        check_indirect(
            &package,
            &doc,
            class,
            &["S1", "Sheet1", "S3"],
            revised,
            43.0,
        )?;
    }
    Ok(())
}

/// Saves, opens and calculates, and gives the results of both formulas on the first sheet.
fn calculated(package: &Package, changed: &Snapshot, source: &str) -> Result<[CalculatedValue; 2]> {
    let (_, doc) = Package::open(&package.encode(changed)?)?;
    let opened = doc.snapshot()?;
    let (wanted, found) = (changed.model(), opened.model());
    let names = |model: &Model| -> Vec<String> {
        let order = model.order().iter();
        order
            .map(|&id| model.sheet(id).unwrap().name.clone())
            .collect()
    };
    assert_eq!(names(wanted), names(found));
    let summary = found.sheet_by_name("Sheet1").unwrap();
    assert_eq!(table(found, summary)?.formula(0, 0), Some(source));
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 32,
    };
    let report = Calculator::default()
        .calculate(&doc, opened.version(), Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{source}");
    Ok([0, 1].map(|row| {
        let result = report.snapshot.confirmed_result(address(summary, row, 0));
        result.unwrap().clone()
    }))
}

// Excel keeps the text when sheets are renamed, moved, added or deleted, and finds the sheet that has the name now.
#[test]
fn indirect_finds_the_sheet_that_has_the_name_when_it_is_calculated() -> Result<()> {
    use CalculatedValue::{Error as Failed, Number};
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = literal_book(class)?;
        let start = doc.snapshot()?;
        let first = start.model().sheet_by_name("S1").unwrap();
        let changed = doc.edit(start.version(), |tx| {
            rename_sheet(tx, first, "S3")?;
            let replacement = add_sheet(tx, "S1")?;
            set_value(tx, address(replacement, 1, 1), CellValue::Number(100.0))
        })?;
        assert_eq!(
            calculated(&package, &changed, LITERAL)?,
            [Number(100.0), Number(11.0)]
        );
        let restored = doc.undo(changed.version())?;
        assert_eq!(restored.model().sheet_by_name("S1"), Some(first));
        let removed = removal(&restored, first)?.confirm(&doc)?;
        assert_eq!(
            calculated(&package, &removed, LITERAL)?,
            [Failed("#REF!".into()), Number(11.0)]
        );
        let restored = doc.undo(removed.version())?;
        assert_eq!(
            calculated(&package, &restored, LITERAL)?,
            [Number(42.0), Number(11.0)]
        );
    }
    Ok(())
}

#[test]
fn any_text_for_indirect_is_saved_as_typed_after_sheets_moved() -> Result<()> {
    use CalculatedValue::{Error as Failed, Number};
    let missing = || Failed("#REF!".into());
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = literal_book(class)?;
        let mut base = doc.snapshot()?;
        for (source, expected) in [
            (r#"=INDIRECT("'[1]S1'!B2")"#, missing()),
            (r#"=SUM(INDIRECT("S1!B2"),INDIRECT("S2!B2"))"#, Number(49.0)),
            (r#"=INDIRECT("S1!"&"B2")"#, Number(42.0)),
            (r#"=INDIRECT("S1!B"&B3+2)"#, Number(42.0)),
            (r#"=INDIRECT("S1!B2+1")"#, missing()),
            (r#"=INDIRECT("=S1!B2")"#, missing()),
            (r#"=INDIRECT("Tax")"#, missing()),
            (r#"=INDIRECT("S1:S2!B2")"#, missing()),
            (r#"=INDIRECT("S1!R2C2",FALSE)"#, Number(42.0)),
        ] {
            let ids = base.model().order();
            let changed = doc.edit(base.version(), |tx| {
                move_sheet(tx, ids[2], 1)?;
                set_value(tx, address(ids[0], 0, 0), CellValue::Formula(source.into()))
            })?;
            assert_eq!(
                calculated(&package, &changed, source)?,
                [expected, Number(11.0)],
                "{source}"
            );
            base = doc.undo(changed.version())?;
        }
    }
    Ok(())
}
