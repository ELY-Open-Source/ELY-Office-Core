use eoc_model::{CalculationMode, CalculationState, FormulaKind, Object};

use super::*;

fn at(snapshot: &Snapshot, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row,
        column,
    }
}

fn completed(parts: &Parts) -> Result<bool> {
    crate::sheet::settings::completed(xml::parse(parts.text(MAIN)?)?.root_element())
}

#[test]
fn pending_unknown_and_uncached_formulas_are_local_even_in_manual_mode() -> Result<()> {
    let cells = concat!(
        "<c><f>1+1</f><v>2</v></c>",
        "<c t='str'><f>_xlfn.TRANSLATE(A1,1,2)</f><v>3</v></c>",
        "<c><f>3+1</f></c>",
        "<c t='e'><f>1/0</f><v>#DIV/0!</v></c>",
    );
    for class in CLASSES {
        let parts = workbook(
            class,
            cells,
            "<calcPr calcMode='manual' calcId='17' calcOnSave='0'/>",
        )?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let mut ticket = doc.begin_calculation(before.version())?;
        ticket.mark_uncomputed(at(&before, 0, 1))?;
        ticket.mark_failed(at(&before, 0, 2))?;
        let postponed = doc.publish_calculation(ticket, [])?;
        let bytes = package.encode(&postponed)?;
        let (saved, reopened) = Package::open(&bytes)?;
        assert!(!completed(&saved.parts)?);
        let settings = crate::sheet::settings::read(&Opc::open(&saved.parts)?)?;
        assert_eq!(settings.mode, CalculationMode::Manual);
        assert_eq!(settings.calc_id, Some(17));
        assert!(!settings.calc_on_save);
        assert!(settings.full_calc_on_load);
        let text = saved.parts.text(SHEET)?;
        assert!(text.contains("_xlfn.TRANSLATE(A1,1,2)</f><v>3</v>"));
        assert_eq!(text.matches(r#" ca="1""#).count(), 2);
        let opened = reopened.snapshot()?;
        for col in [0, 3] {
            assert_eq!(
                opened.calculation_state(at(&opened, 0, col)),
                CalculationState::FileCache
            );
        }
        for col in [1, 2] {
            let pos = at(&opened, 0, col);
            assert_eq!(opened.calculation_state(pos), CalculationState::Stale);
            assert_eq!(opened.confirmed_result(pos), None);
        }
        assert_eq!(
            opened.model().formula_cache(at(&opened, 0, 1)),
            Some(&Text("3".into()))
        );
        assert_eq!(opened.model().formula_cache(at(&opened, 0, 2)), None);
        assert_eq!(
            opened.model().formula_cache(at(&opened, 0, 3)),
            Some(&CalculatedValue::Error("#DIV/0!".into()))
        );
        let partial = publish(&reopened, [(2, Number(4.0))], None)?;
        let (third, doc) = Package::open(&saved.encode(&partial)?)?;
        assert!(!completed(&third.parts)?);
        assert_eq!(third.parts.text(SHEET)?.matches(r#" ca="1""#).count(), 1);
        let next = doc.snapshot()?;
        assert_eq!(
            next.calculation_state(at(&next, 0, 2)),
            CalculationState::FileCache
        );
        assert_eq!(
            next.calculation_state(at(&next, 0, 1)),
            CalculationState::Stale
        );
        assert_eq!(
            next.model().formula_cache(at(&next, 0, 2)),
            Some(&Number(4.))
        );
    }
    Ok(())
}

#[test]
fn same_value_publication_clears_only_completed_markers_and_keeps_independent_ca() -> Result<()> {
    let cells = "<c><f ca='1'>1+1</f><v>2</v></c><c><f>1+2</f><v>3</v></c>";
    for class in CLASSES {
        for suffix in [
            "<calcPr fullCalcOnLoad='1'/>",
            "<calcPr fullCalcOnLoad='1' calcCompleted='false'/>",
        ] {
            let parts = workbook(class, cells, suffix)?;
            let (package, doc) = Package::open(&parts.encode()?)?;
            let before = doc.snapshot()?;
            let stale = !completed(&parts)?;
            assert_eq!(before.model().stale_formula_cache(at(&before, 0, 0)), stale);
            assert_eq!(
                before.calculation_state(at(&before, 0, 1)),
                CalculationState::FileCache
            );
            let changed = publish(&doc, [(0, Number(2.)), (1, Number(3.))], None)?;
            assert_eq!(changed.calculated_cells().count(), usize::from(stale));
            let (saved, doc) = Package::open(&package.encode(&changed)?)?;
            assert!(completed(&saved.parts)?);
            assert_eq!(recalculate_on_load(&saved.parts)?, !stale);
            assert_eq!(saved.parts.text(SHEET)?.contains("ca='1'"), !stale);
            let next = doc.snapshot()?;
            assert_eq!(next.model().stale_formula_cells().count(), 0);
            for col in 0..2 {
                assert_eq!(
                    next.calculation_state(at(&next, 0, col)),
                    CalculationState::FileCache
                );
            }
        }
    }
    Ok(())
}

#[test]
fn broad_markers_narrow_after_partial_refresh_and_clear_after_all_formulas() -> Result<()> {
    let cells = "<c><f>1+1</f><v>2</v></c><c><f>1+2</f><v>3</v></c>";
    for class in CLASSES {
        for (suffix, sheet) in [
            ("<calcPr calcCompleted='0'/>", ""),
            ("", "<sheetCalcPr fullCalcOnLoad='true'/>"),
        ] {
            let mut parts = workbook(class, cells, suffix)?;
            let body = parts
                .text(SHEET)?
                .replace("<sheetData>", &format!("{sheet}<sheetData>"));
            parts.set(SHEET, body)?;
            let (pkg, doc) = Package::open(&parts.encode()?)?;
            assert_eq!(doc.snapshot()?.model().stale_formula_cells().count(), 2);
            let first = publish(&doc, [(0, Number(2.))], None)?;
            let (pkg, doc) = Package::open(&pkg.encode(&first)?)?;
            let partial = doc.snapshot()?;
            assert_eq!(
                partial.calculation_state(at(&partial, 0, 0)),
                CalculationState::FileCache
            );
            assert_eq!(
                partial.calculation_state(at(&partial, 0, 1)),
                CalculationState::Stale
            );
            let next = publish(&doc, [(0, Number(2.)), (1, Number(3.))], None)?;
            let (pkg, doc) = Package::open(&pkg.encode(&next)?)?;
            assert!(completed(&pkg.parts)?);
            assert_eq!(doc.snapshot()?.model().stale_formula_cells().count(), 0);
            assert!(!pkg.parts.text(SHEET)?.contains("fullCalcOnLoad='true'"));
        }
    }
    Ok(())
}

#[test]
fn delayed_matrix_and_data_table_caches_follow_their_own_anchors() -> Result<()> {
    for class in CLASSES {
        let mut parts = workbook(class, "", "")?;
        let rows = concat!(
            r#"<row><c><v>3</v></c><c><f t="array" ref="B1:C1">A1+1</f><v>4</v></c><c><v>4</v></c></row>"#,
            r#"<row><c r="C2"><v>5</v></c><c><v>8</v></c></row>"#,
            r#"<row><c r="B3"><f>A1+A2</f><v>1</v></c><c><f t="dataTable" ref="C3:D4" r1="A1" dtr="1"/><v>13</v></c><c><v>14</v></c></row>"#,
            r#"<row><c r="B4"><f>A1-A2</f></c><c><v>15</v></c><c><v>16</v></c></row>"#,
        );
        parts.set(SHEET, parts.text(SHEET)?.replace("<row></row>", rows))?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let first = doc.snapshot()?;
        let mut ticket = doc.begin_calculation(first.version())?;
        ticket.mark_pending([at(&first, 0, 1), at(&first, 2, 2)])?;
        let saved = doc.publish_calculation(ticket, [])?;
        let (pkg, reopened) = Package::open(&pkg.encode(&saved)?)?;
        assert_eq!(pkg.parts.text(SHEET)?.matches(r#" ca="1""#).count(), 2);
        let next = reopened.snapshot()?;
        let Object::Table(sheet) = next.model().object(next.model().order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        for (r, c, n) in [
            (0, 1, 4.),
            (0, 2, 4.),
            (2, 2, 13.),
            (2, 3, 14.),
            (3, 2, 15.),
            (3, 3, 16.),
        ] {
            let pos = at(&next, r, c);
            assert_eq!(next.calculation_state(pos), CalculationState::Stale);
            assert_eq!(next.model().formula_cache(pos), Some(&Number(n)));
            let kind = if r == 0 {
                FormulaKind::Array
            } else {
                FormulaKind::DataTable
            };
            assert_eq!(sheet.formula_kind(r, c), Some(&kind));
        }
        assert_eq!(
            next.calculation_state(at(&next, 2, 1)),
            CalculationState::FileCache
        );
    }
    Ok(())
}

#[test]
fn reopened_deferred_caches_survive_xlsx_profiles_and_are_removed_for_ods() -> Result<()> {
    use crate::{FileFormat, OdfVersion};
    let cells = concat!(
        "<c><f ca='1'>1+1</f><v>2</v></c>",
        "<c><f>1+2</f><v>3</v></c>",
        "<c><f ca='true' t='array' ref='C1:D1'>A1*2</f><v>4</v></c><c><v>4</v></c>",
    );
    for (class, other) in [(CLASSES[0], CLASSES[1]), (CLASSES[1], CLASSES[0])] {
        let parts = workbook(
            class,
            cells,
            "<calcPr calcCompleted='0' fullCalcOnLoad='1'/>",
        )?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let plan = pkg.plan_conversion(&before, FileFormat::Xlsx(other))?;
        let (out, doc) = Package::open(&plan.encode_confirmed()?)?;
        assert!(!completed(&out.parts)?);
        let next = doc.snapshot()?;
        for column in [0, 2, 3] {
            assert_eq!(
                next.calculation_state(at(&next, 0, column)),
                CalculationState::Stale
            );
            assert_eq!(
                next.model().formula_cache(at(&next, 0, column)),
                before.model().formula_cache(at(&before, 0, column))
            );
        }
        assert_eq!(
            next.calculation_state(at(&next, 0, 1)),
            CalculationState::FileCache
        );
        for version in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let plan = out.plan_conversion(&next, FileFormat::Ods(version))?;
            assert!(plan.requires_confirmation());
            let (_, doc) = Package::open(&plan.encode_confirmed()?)?;
            let after = doc.snapshot()?;
            for column in [0, 2, 3] {
                assert_eq!(after.model().formula_cache(at(&after, 0, column)), None);
                assert_eq!(after.confirmed_result(at(&after, 0, column)), None);
            }
            assert_eq!(
                after.model().formula_cache(at(&after, 0, 1)),
                Some(&Number(3.))
            );
            let Object::Table(table) = after.model().object(after.model().order()[0])? else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(table.formula(0, 0), Some("=1+1"));
            assert_eq!(table.formula_kind(0, 3), Some(&FormulaKind::Array));
        }
    }
    Ok(())
}

#[test]
fn malformed_boolean_markers_are_not_treated_as_a_completed_calculation() -> Result<()> {
    for class in CLASSES {
        let parts = workbook(class, "<c><f ca='2'>1</f></c>", "")?;
        assert_eq!(
            Package::open(&parts.encode()?).err(),
            Some(Error::InvalidXml)
        );
        let mut parts = workbook(class, "<c><f>1</f></c>", "")?;
        let body = parts.text(SHEET)?.replace(
            "<sheetData>",
            "<sheetCalcPr fullCalcOnLoad='2'/><sheetData>",
        );
        parts.set(SHEET, body)?;
        assert_eq!(
            Package::open(&parts.encode()?).err(),
            Some(Error::InvalidXml)
        );
    }
    Ok(())
}

#[test]
fn a_marker_in_a_later_sheet_does_not_expire_the_first_batch() -> Result<()> {
    for class in CLASSES {
        let ns = class.sheet();
        let input = opc::build(DocumentApp::Table, class, |builder| {
            builder.main(MAIN, format!(
                r#"<workbook xmlns="{ns}" xmlns:r="{}"><sheets><sheet name="Sheet1" sheetId="1" r:id="a"/><sheet name="Sheet2" sheetId="2" r:id="b"/></sheets><calcPr calcCompleted="0"/></workbook>"#,
                class.rel(),
            ))?;
            for (id, path, mark) in [
                ("a", SHEET, ""),
                ("b", "xl/worksheets/sheet2.xml", " ca='1'"),
            ] {
                builder.part(path, crate::sheet::WORKSHEET, format!(
                    r#"<worksheet xmlns="{ns}"><sheetData><row><c r="XFD1048576"><f{mark}>1+2</f><v>3</v></c></row></sheetData></worksheet>"#
                ))?;
                builder.rel(MAIN, id, "worksheet", path)?;
            }
            Ok(())
        })?;
        let bytes = input.encode()?;
        let (mut pkg, doc) = Package::open_first_bytes(&bytes, 1)?;
        let cell = |snap: &Snapshot, n: usize| CellAddress {
            table: snap.model().order()[n],
            row: crate::sheet::ROWS - 1,
            column: crate::sheet::COLUMNS - 1,
        };
        let first = doc.snapshot()?;
        assert_eq!(
            first.calculation_state(cell(&first, 0)),
            CalculationState::FileCache
        );
        let batch = pkg.prepare_load(1)?.ok_or(Error::Incomplete)?;
        pkg.publish_load(&doc, batch)?;
        let merged = doc.snapshot()?;
        let full = Package::open(&bytes)?.1.snapshot()?;
        for state in [&merged, &full] {
            assert_eq!(
                state.calculation_state(cell(state, 0)),
                CalculationState::FileCache
            );
            assert_eq!(
                state.calculation_state(cell(state, 1)),
                CalculationState::Stale
            );
        }
    }
    Ok(())
}

#[test]
fn an_unconfirmed_new_spill_preserves_the_formula_without_materializing_children() -> Result<()> {
    use crate::{OdfVersion, odf};
    for mut parts in [
        workbook(CLASSES[0], "<c><f>_xlfn.SEQUENCE(2)</f></c>", "")?,
        odf::blank(DocumentApp::Table, OdfVersion::V1_4)?,
    ] {
        let ods = parts.contains("mimetype");
        if ods {
            let xml = parts.text(odf::CONTENT)?.replace("<table:table-cell/>",
                r#"<table:table-cell xmlns:q="urn:oasis:names:tc:opendocument:xmlns:of:1.2" table:formula="q:=COM.MICROSOFT.SEQUENCE(2)"/>"#);
            parts.set(odf::CONTENT, xml)?;
        }
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let mut ticket = doc.begin_calculation(initial.version())?;
        let owner = at(&initial, 0, 0);
        let next = at(&initial, 1, 0);
        ticket.set_spill(eoc_model::CellRange {
            table: owner.table,
            first_row: 0,
            first_column: 0,
            row_count: 2,
            column_count: 1,
        })?;
        let current = doc.publish_calculation(ticket, [(owner, Number(1.)), (next, Number(2.))])?;
        let mut ticket = doc.begin_calculation(current.version())?;
        ticket.mark_pending([owner])?;
        let delayed = doc.publish_calculation(ticket, [])?;
        assert_eq!(delayed.result(next), Some(&Number(2.)));
        assert_eq!(delayed.confirmed_result(next), None);
        let result = Package::open(&pkg.encode(&delayed)?)?.1.snapshot()?;
        assert_eq!(result.model().formula_cache(at(&result, 0, 0)), None);
        assert_eq!(result.model().formula_cache(at(&result, 1, 0)), None);
        let Object::Table(table) = result.model().object(result.model().order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        assert!(table.formula(0, 0).is_some_and(|f| f.contains("SEQUENCE")));
        assert!(table.formula_region(1, 0).is_none());
        assert_eq!(
            result.calculation_state(at(&result, 0, 0)),
            if ods {
                CalculationState::Uncomputed
            } else {
                CalculationState::Stale
            }
        );
    }
    Ok(())
}

#[test]
fn shared_formula_members_have_independent_calculation_flags_even_with_a_gap() -> Result<()> {
    let cells = concat!(
        "<c><f t='shared' si='1' ref='A1:C1'>A2+1</f><v>1</v></c>",
        "<c><f>1+2</f><v>3</v></c>",
        "<c><f t='shared' si='1'/><v>1</v></c>",
    );
    for class in CLASSES {
        let input = workbook(class, cells, "")?;
        let (pkg, doc) = Package::open(&input.encode()?)?;
        let first = doc.snapshot()?;
        let mut ticket = doc.begin_calculation(first.version())?;
        ticket.mark_pending([at(&first, 0, 2)])?;
        let delayed = doc.publish_calculation(ticket, [])?;
        let (pkg, reopened) = Package::open(&pkg.encode(&delayed)?)?;
        assert_eq!(
            pkg.parts.text(SHEET)?,
            input
                .text(SHEET)?
                .replace("<f t='shared' si='1'/>", r#"<f ca="1" t='shared' si='1'/>"#)
        );
        let state = reopened.snapshot()?;
        for col in [0, 1] {
            assert_eq!(
                state.calculation_state(at(&state, 0, col)),
                CalculationState::FileCache
            );
        }
        assert_eq!(
            state.calculation_state(at(&state, 0, 2)),
            CalculationState::Stale
        );
        let Object::Table(grid) = state.model().object(state.model().order()[0])? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(grid.formula(0, 2), Some("=C2+1"));
        assert_eq!(grid.formula_kind(0, 1), Some(&FormulaKind::Ordinary));
        let next = publish(
            &reopened,
            [(0, Number(1.)), (1, Number(3.)), (2, Number(1.))],
            None,
        )?;
        let (saved, doc) = Package::open(&pkg.encode(&next)?)?;
        assert!(completed(&saved.parts)?);
        assert_eq!(doc.snapshot()?.model().stale_formula_cells().count(), 0);
    }
    Ok(())
}
