use super::*;
use crate::{Conformance, FileFormat, Package};
use eoc_model::{CellAddress, CellValue, SheetVisibility, Snapshot};
use eoc_table::edit::set_value;
use eoc_table::workbook::{
    add_sheet, define_name, move_sheet, removal, rename_sheet, set_visibility, table,
};

const FORWARD_REVERSE: &str = "=SUM(S1:S3!A1,S3:S1!B1)";
const DEFINED: &str = "=SUM(S1:S3!C1)";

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
fn unresolved_external_or_dynamic_spans_do_not_bypass_structural_checks() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = workbook(class)?;
        let mut base = doc.snapshot()?;
        for source in ["=SUM(S1:S4!A1)", "=[1]S1:S3!A1", r#"=INDIRECT("S1:S3!A1")"#] {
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
