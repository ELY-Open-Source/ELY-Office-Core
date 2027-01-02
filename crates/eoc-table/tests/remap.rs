use eoc_model::{
    CalculatedValue, CellAddress, CellFill, CellRange, CellValue, Chart, ChartKind, ErrorAmount,
    ErrorBars, ErrorSides, ErrorSource, ModelError, Object, ObjectId, RuleKind, Series,
    SheetAnnotations, SheetRule, Sparkline, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{edit::*, remap::*, workbook::*};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(
    table: ObjectId,
    first_row: u32,
    first_column: u32,
    row_count: u32,
    column_count: u32,
) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column,
        row_count,
        column_count,
    }
}

fn rule(kind: RuleKind, range: CellRange, formula: &str) -> SheetRule {
    SheetRule {
        origin: None,
        kind,
        range,
        formulas: vec![formula.into()],
        settings: Default::default(),
    }
}

fn spark(anchor: CellAddress, source: CellRange) -> Sparkline {
    Sparkline {
        origin: None,
        anchor,
        source,
        absolute: [false; 4],
        look: None,
    }
}

#[test]
fn row_and_column_edits_update_all_dependent_objects_in_one_history_step() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let a = empty.model().order()[0];
    let before = doc.edit(empty.version(), |tx| {
        let b = add_sheet(tx, "S2")?;
        let values = area(a, 1, 1, 3, 1);
        set_value(tx, cell(a, 0, 1), CellValue::Text("EOC".into()))?;
        for row in 1..4 {
            set_value(tx, cell(a, row, 0), CellValue::Text(row.to_string()))?;
            set_value(tx, cell(a, row, 1), CellValue::Number(row.into()))?;
        }
        merge(tx, area(a, 1, 4, 2, 2))?;
        set_value(
            tx,
            cell(a, 3, 2),
            CellValue::Formula("=SUM(B4:$B$2)".into()),
        )?;
        set_value(
            tx,
            cell(b, 0, 0),
            CellValue::Formula("=SUM(Sheet1!$B$2:B4)+Sheet1!B3+SUM(Sheet1!B:B)".into()),
        )?;
        define_name(tx, None, "Tax", "=Sheet1!$B$2:$B$4")?;
        set_annotations(
            tx,
            a,
            SheetAnnotations {
                rules: vec![rule(RuleKind::Validation, values, "=A2>0")],
                sparklines: vec![spark(cell(a, 4, 2), values)],
            },
        )?;
        set_annotations(
            tx,
            b,
            SheetAnnotations {
                rules: vec![rule(
                    RuleKind::ConditionalFormat,
                    area(b, 1, 0, 3, 1),
                    "=Sheet1!$B3>0",
                )],
                sparklines: vec![spark(cell(b, 0, 1), values)],
            },
        )?;
        let mut series = Series::new(String::new(), ChartKind::Column, values);
        series.categories = Some(area(a, 1, 0, 3, 1));
        series.name_cell = Some(cell(a, 0, 1));
        series.look.errors = vec![ErrorBars {
            across: false,
            sides: ErrorSides::Both,
            amount: ErrorAmount::Own {
                plus: Some(ErrorSource::Cells(values)),
                minus: Some(ErrorSource::Cells(area(a, 1, 0, 3, 1))),
            },
            capped: true,
            line: None,
        }];
        tx.insert(Object::Chart(Chart::new(String::new(), vec![series])))?;
        Ok(())
    })?;
    let b = before.model().order()[1];
    let chart = before.model().order()[2];
    let moved = doc.edit(before.version(), |tx| {
        resize(tx, a, Axis::Rows, 2, 1, Resize::Insert)?;
        resize(tx, a, Axis::Columns, 1, 1, Resize::Insert)
    })?;
    let values = area(a, 1, 2, 4, 1);
    let m = moved.model();
    let t = table(m, a)?;
    assert_eq!(t.formula(4, 3), Some("=SUM(C5:$C$2)"));
    assert_eq!(t.cell(1, 5).unwrap().row_span, 3);
    assert_eq!(
        t.annotations().rules,
        [rule(RuleKind::Validation, values, "=A2>0")]
    );
    assert_eq!(t.annotations().sparklines, [spark(cell(a, 5, 3), values)]);
    let other = table(m, b)?;
    assert_eq!(
        other.formula(0, 0),
        Some("=SUM(Sheet1!$C$2:C5)+Sheet1!C4+SUM(Sheet1!C:C)")
    );
    assert_eq!(other.annotations().rules[0].formulas, ["=Sheet1!$C4>0"]);
    assert_eq!(
        other.annotations().sparklines,
        [spark(cell(b, 0, 1), values)]
    );
    assert_eq!(
        m.defined_name(None, "Tax").unwrap().formula,
        "=Sheet1!$C$2:$C$5"
    );
    let Object::Chart(object) = m.object(chart)? else {
        unreachable!()
    };
    assert_eq!(object.series[0].values, Some(values));
    assert_eq!(object.series[0].categories, Some(area(a, 1, 0, 4, 1)));
    assert_eq!(object.series[0].name_cell, Some(cell(a, 0, 2)));
    assert!(
        object.series[0]
            .error_ranges()
            .eq([values, area(a, 1, 0, 4, 1)])
    );
    assert_eq!(
        moved.chart_data(chart)?.series[0].values,
        [Some(1.), None, Some(2.), Some(3.)]
    );
    assert!(matches!(doc.edit(moved.version(), |tx| {
        set_value(tx, cell(b, 3, 0), CellValue::Boolean(false))?;
        resize(tx, a, Axis::Rows, 1, 4, Resize::Delete)
    }), Err(ModelError::InvalidRange(r)) if r == values));
    assert_eq!(doc.snapshot()?.version(), moved.version());
    assert_eq!(table(doc.snapshot()?.model(), b)?, other);
    let undone = doc.undo(moved.version())?;
    for id in [a, b, chart] {
        assert_eq!(undone.model().object(id)?, before.model().object(id)?);
    }
    let redone = doc.redo(undone.version())?;
    for id in [a, b, chart] {
        assert_eq!(redone.model().object(id)?, m.object(id)?);
    }
    let shrunk = doc.edit(redone.version(), |tx| {
        resize(tx, a, Axis::Rows, 1, 2, Resize::Delete)
    })?;
    let t = table(shrunk.model(), a)?;
    assert_eq!(
        t.annotations().rules,
        [rule(RuleKind::Validation, area(a, 1, 2, 2, 1), "=A2>0")]
    );
    assert_eq!(
        shrunk.chart_data(chart)?.series[0].values,
        [Some(2.), Some(3.)]
    );
    Ok(())
}

#[test]
fn cross_sheet_moves_preserve_inputs_and_copy_shifts_only_relative_coordinates()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let base = doc.snapshot()?;
    let a = base.model().order()[0];
    let input = area(a, 1, 1, 2, 3);
    let before = doc.edit(base.version(), |tx| {
        let b = add_sheet(tx, "S 2")?;
        set_value(tx, cell(a, 0, 0), CellValue::Number(7.))?;
        set_value(tx, cell(a, 1, 1), CellValue::Number(1.))?;
        set_value(tx, cell(a, 1, 2), CellValue::Formula("=$B2+B$2+A1".into()))?;
        set_value(tx, cell(a, 0, 3), CellValue::Formula("=B2".into()))?;
        set_value(tx, cell(b, 0, 0), CellValue::Formula("=Sheet1!$B2".into()))?;
        set_value(tx, cell(b, 4, 4), CellValue::Number(10.))?;
        define_name(tx, None, "Tax", "=Sheet1!B2:B3")?;
        merge(tx, area(a, 2, 2, 1, 2))?;
        configure(tx, a, |grid| grid.set_wrap(1..3, 1..4, true))?;
        set_annotations(
            tx,
            a,
            SheetAnnotations {
                rules: vec![rule(RuleKind::Validation, input, "=$B2>A1")],
                sparklines: vec![spark(cell(a, 1, 3), area(a, 1, 1, 2, 1))],
            },
        )
    })?;
    let b = before.model().order()[1];
    let dest = cell(b, 3, 4);
    let copied = doc.edit(before.version(), |tx| copy_range(tx, input, dest))?;
    let second = table(copied.model(), b)?;
    assert_eq!(second.formula(3, 5), Some("=$B4+E$2+D3"));
    assert_eq!(second.formula(0, 0), Some("=Sheet1!$B2"));
    assert_eq!(second.value(4, 4), CellValue::Blank);
    assert_eq!(second.annotations().rules[0].formulas, ["=$B4>D3"]);
    assert_eq!(
        second.annotations().sparklines,
        [spark(cell(b, 3, 6), area(b, 3, 4, 2, 1))]
    );
    assert_eq!(table(copied.model(), a)?, table(before.model(), a)?);
    let moved = doc.edit(copied.version(), |tx| move_range(tx, input, dest))?;
    let first = table(moved.model(), a)?;
    let second = table(moved.model(), b)?;
    assert_eq!(first.value(1, 1), CellValue::Blank);
    assert!(first.annotations().is_empty());
    assert!(!first.grid().unwrap().is_wrapped(1, 1));
    assert_eq!(first.formula(0, 3), Some("='S 2'!E4"));
    assert_eq!(second.formula(0, 0), Some("='S 2'!$E4"));
    assert_eq!(second.formula(3, 5), Some("=$E4+E$4+Sheet1!A1"));
    assert_eq!(second.cell(4, 5).unwrap().column_span, 2);
    assert!(second.grid().unwrap().is_wrapped(4, 6));
    assert_eq!(second.annotations().rules[0].formulas, ["=$B4>D3"]);
    assert_eq!(
        second.annotations().sparklines,
        [spark(cell(b, 3, 6), area(b, 3, 4, 2, 1))]
    );
    assert_eq!(
        moved.model().defined_name(None, "Tax").unwrap().formula,
        "='S 2'!E4:E5"
    );
    // A part of a merged cell stays where it is.
    assert!(matches!(
        doc.edit(moved.version(), |tx| move_range(
            tx,
            area(b, 4, 5, 1, 1),
            cell(a, 0, 1)
        )),
        Err(ModelError::InvalidRange(_))
    ));
    assert_eq!(doc.snapshot()?.version(), moved.version());
    // The edge of a range goes to another sheet, and the range goes on without it, as in Excel.
    let parted = doc.edit(moved.version(), |tx| {
        move_range(tx, area(b, 3, 4, 1, 1), cell(a, 0, 1))
    })?;
    let name = parted.model().defined_name(None, "Tax").unwrap();
    assert_eq!(name.formula, "='S 2'!E5:E5");
    assert_eq!(table(parted.model(), a)?.formula(0, 3), Some("=Sheet1!B1"));
    Ok(())
}

#[test]
fn multiple_keys_move_relative_formulas_merges_formats_and_sparkline_rows() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let a = start.model().order()[0];
    let region = area(a, 1, 0, 4, 6);
    let before = doc.edit(start.version(), |tx| {
        for (row, first, second) in [(1, 2., 1.), (2, 1., 2.), (3, 1., 4.), (4, 1., 2.)] {
            set_value(tx, cell(a, row, 0), CellValue::Number(first))?;
            set_value(tx, cell(a, row, 1), CellValue::Number(second))?;
            set_value(
                tx,
                cell(a, row, 2),
                CellValue::Formula(format!("=$A{}+B$1+{row}", row + 1)),
            )?;
        }
        merge(tx, area(a, 3, 3, 1, 2))?;
        configure(tx, a, |grid| grid.set_wrap(3..4, 0..2, true))?;
        set_number_format(tx, cell(a, 3, 0), Some("0.00".into()))?;
        set_annotations(
            tx,
            a,
            SheetAnnotations {
                rules: vec![
                    rule(RuleKind::ConditionalFormat, region, "=$A2>0"),
                    rule(RuleKind::Validation, area(a, 3, 1, 1, 1), "=A4>0"),
                ],
                sparklines: vec![spark(cell(a, 3, 5), area(a, 3, 0, 1, 2))],
            },
        )?;
        set_value(tx, cell(a, 0, 7), CellValue::Formula("=B4".into()))?;
        let s = Series::new(String::new(), ChartKind::Line, area(a, 1, 1, 4, 1));
        tx.insert(Object::Chart(Chart::new(String::new(), vec![s])))?;
        Ok(())
    })?;
    let keys = [
        SortKey {
            column: 0,
            descending: false,
        },
        SortKey {
            column: 1,
            descending: true,
        },
    ];
    let sorted = doc.edit(before.version(), |tx| sort_rows(tx, region, &keys))?;
    let t = table(sorted.model(), a)?;
    assert_eq!(t.formula(0, 7), Some("=B4"));
    for (row, old) in [(1, 3), (2, 2), (3, 4), (4, 1)] {
        assert_eq!(
            t.formula(row, 2).unwrap(),
            format!("=$A{}+B$1+{old}", row + 1)
        );
    }
    assert_eq!(t.cell(1, 3).unwrap().column_span, 2);
    assert_eq!(t.number_format(1, 0), Some("0.00"));
    assert_eq!(t.number_format(3, 0), None);
    assert!(t.grid().unwrap().is_wrapped(1, 1));
    assert!(!t.grid().unwrap().is_wrapped(3, 1));
    assert_eq!(
        t.annotations().rules[0],
        table(before.model(), a)?.annotations().rules[0]
    );
    assert_eq!(
        t.annotations().rules[1],
        rule(RuleKind::Validation, area(a, 1, 1, 1, 1), "=A2>0")
    );
    assert_eq!(
        t.annotations().sparklines,
        [spark(cell(a, 1, 5), area(a, 1, 0, 1, 2))]
    );
    let data = sorted.chart_data(sorted.model().order()[1])?;
    assert_eq!(
        data.series[0].values,
        [Some(4.), Some(2.), Some(2.), Some(1.)]
    );
    assert!(
        doc.edit(sorted.version(), |tx| permute_rows(
            tx,
            region,
            &[1, 2, 1, 4]
        ))
        .is_err()
    );
    assert!(
        doc.edit(sorted.version(), |tx| sort_rows(tx, region, &[keys[0]; 2]))
            .is_err()
    );
    let restored = doc.edit(sorted.version(), |tx| {
        permute_rows(tx, region, &[4, 2, 1, 3])
    })?;
    assert_eq!(table(restored.model(), a)?, table(before.model(), a)?);
    Ok(())
}

#[test]
fn formula_keys_require_current_results_and_blank_rows_do_not_allocate_a_matrix()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let last = cell(a, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
    let region = area(a, 0, 0, WORKSHEET_ROWS, WORKSHEET_COLUMNS);
    let before = doc.edit(initial.version(), |tx| {
        set_value(tx, cell(a, 0, 0), CellValue::Text("EOC".into()))?;
        set_value(tx, last, CellValue::Formula("=1+2".into()))?;
        configure(tx, a, |g| g.set_wrap(0..WORKSHEET_ROWS, 0..1, true))
    })?;
    let keys = [SortKey {
        column: last.column,
        descending: true,
    }];
    assert!(
        matches!(sort_confirmed(&doc, &before, region, &keys), Err(ModelError::UnconfirmedCell(at)) if at == last)
    );
    let token = doc.begin_calculation(before.version())?;
    let ready = doc.publish_calculation(token, [(last, CalculatedValue::Number(3.))])?;
    let sorted = sort_confirmed(&doc, &ready, region, &keys)?;
    let t = table(sorted.model(), a)?;
    assert_eq!(t.formula(0, last.column), Some("=1+2"));
    assert_eq!(t.value(1, 0), CellValue::Text("EOC".into()));
    assert_eq!(t.cells().count(), 2);
    assert!(t.allocated_blocks() <= 2);
    assert!(t.grid().unwrap().is_wrapped(last.row, 0));
    assert!(sort_confirmed(&doc, &ready, region, &keys).is_err());
    let copied = doc.edit(sorted.version(), |tx| {
        copy_range(
            tx,
            area(a, 0, 0, WORKSHEET_ROWS, 1),
            cell(a, 0, last.column),
        )
    })?;
    let t = table(copied.model(), a)?;
    assert_eq!(t.value(0, last.column), CellValue::Blank);
    assert_eq!(t.value(1, last.column), CellValue::Text("EOC".into()));
    assert_eq!(t.cells().count(), 2);
    assert!(t.grid().unwrap().is_wrapped(last.row, last.column));
    Ok(())
}

#[test]
fn sheet_copy_rebinds_its_own_sources_and_moving_a_3d_endpoint_across_the_other_contracts_it()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let a = start.model().order()[0];
    let before = doc.edit(start.version(), |tx| {
        let first = add_sheet(tx, "S1")?;
        add_sheet(tx, "S2")?;
        add_sheet(tx, "S3")?;
        set_value(
            tx,
            cell(a, 0, 0),
            CellValue::Formula("=SUM(S1:S3!A1,S3:S1!B1)".into()),
        )?;
        define_name(tx, Some(first), "Tax", "=S1!$A$1")?;
        set_value(tx, cell(first, 0, 0), CellValue::Formula("=S1!B2".into()))?;
        set_annotations(
            tx,
            first,
            SheetAnnotations {
                rules: vec![rule(
                    RuleKind::Validation,
                    area(first, 0, 0, 2, 1),
                    "=S1!C1",
                )],
                sparklines: vec![spark(cell(first, 0, 1), area(first, 0, 0, 2, 1))],
            },
        )?;
        copy_sheet(tx, first, "S4")?;
        Ok(())
    })?;
    let first = before.model().order()[1];
    let copy = before.model().order()[4];
    let cloned = table(before.model(), copy)?;
    assert_eq!(cloned.formula(0, 0), Some("='S4'!B2"));
    assert_eq!(
        before
            .model()
            .defined_name(Some(copy), "Tax")
            .unwrap()
            .formula,
        "='S4'!$A$1"
    );
    assert_eq!(
        cloned.annotations().rules,
        [rule(
            RuleKind::Validation,
            area(copy, 0, 0, 2, 1),
            "='S4'!C1"
        )]
    );
    assert_eq!(
        cloned.annotations().sparklines,
        [spark(cell(copy, 0, 1), area(copy, 0, 0, 2, 1))]
    );
    // Excel leaves the reference over several sheets as it is.
    let over = |state: &eoc_model::Snapshot| {
        let sheet = table(state.model(), a).unwrap();
        sheet.formula(0, 0).map(str::to_owned)
    };
    let grown = doc.edit(before.version(), |tx| {
        resize(tx, first, Axis::Rows, 0, 1, Resize::Insert)
    })?;
    assert!(over(&before).is_some());
    assert_eq!(over(&grown), over(&before));
    let before = doc.undo(grown.version())?;
    let crossed = doc.edit(before.version(), |tx| {
        move_sheet(tx, first, 3)?;
        rename_sheet(tx, first, "O'Brien")?;
        set_annotations(
            tx,
            a,
            SheetAnnotations {
                rules: vec![rule(
                    RuleKind::ConditionalFormat,
                    area(a, 0, 0, 1, 1),
                    "='O''Brien'!A1>0",
                )],
                sparklines: vec![spark(cell(a, 0, 1), area(first, 0, 0, 2, 1))],
            },
        )
    })?;
    assert_eq!(
        table(crossed.model(), a)?.formula(0, 0),
        Some("=SUM('S2:S3'!A1,'S3:S2'!B1)")
    );
    assert_eq!(
        table(crossed.model(), first)?.annotations().rules[0].formulas,
        ["='O''Brien'!C1"]
    );
    let bound = removal(&crossed, first)?;
    assert!(
        bound
            .impacts()
            .contains(&SheetImpact::Rule { sheet: a, index: 0 })
    );
    assert!(
        bound
            .impacts()
            .contains(&SheetImpact::Sparkline(cell(a, 0, 1)))
    );
    assert!(matches!(bound.confirm(&doc), Err(ModelError::SheetInUse(id)) if id == first));
    assert!(
        doc.edit(crossed.version(), |tx| {
            tx.remove(first)?;
            Ok(())
        })
        .is_err()
    );
    let detached = doc.edit(crossed.version(), |tx| {
        let mut annotations = table(tx.model(), a)?.annotations().clone();
        annotations.sparklines.clear();
        set_annotations(tx, a, annotations)
    })?;
    let after = removal(&detached, first)?.confirm(&doc)?;
    assert_eq!(
        table(after.model(), a)?.annotations().rules[0].formulas,
        ["=#REF!>0"]
    );
    assert_eq!(table(after.model(), copy)?, cloned);
    Ok(())
}

#[test]
fn sparkline_copy_obeys_mixed_anchors_but_insert_and_cut_follow_the_source()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let snapshot = doc.snapshot()?;
    let id = snapshot.model().order()[0];
    let mut original = spark(cell(id, 2, 4), area(id, 2, 0, 1, 3));
    original.absolute = [false, true, false, false];
    let copied = doc.edit(snapshot.version(), |tx| {
        set_annotations(
            tx,
            id,
            SheetAnnotations {
                rules: vec![],
                sparklines: vec![original.clone()],
            },
        )?;
        copy_range(tx, area(id, 2, 4, 1, 1), cell(id, 4, 5))
    })?;
    let current = table(copied.model(), id)?.annotations();
    assert_eq!(
        current.sparklines[1],
        Sparkline {
            anchor: cell(id, 4, 5),
            source: area(id, 4, 0, 1, 4),
            ..original.clone()
        }
    );
    let moved = doc.edit(copied.version(), |tx| {
        resize(tx, id, Axis::Columns, 0, 2, Resize::Insert)?;
        move_range(tx, area(id, 2, 2, 1, 3), cell(id, 7, 1))?;
        resize(tx, id, Axis::Columns, 2, 1, Resize::Delete)
    })?;
    let changed = &table(moved.model(), id)?.annotations().sparklines;
    assert_eq!(
        changed[0],
        Sparkline {
            anchor: cell(id, 2, 5),
            source: area(id, 7, 1, 1, 2),
            ..original.clone()
        }
    );
    assert_eq!(
        changed[1],
        Sparkline {
            anchor: cell(id, 4, 6),
            source: area(id, 4, 2, 1, 3),
            ..original.clone()
        }
    );
    Ok(())
}

// Asked of Excel 16.0.20625 with rows, columns and cells of the first, the middle and the last sheet.
#[test]
fn references_over_several_sheets_stay_as_they_are_when_one_sheet_changes() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let first = empty.model().order()[0];
    let over = "=SUM(Sheet1:S3!E1)+SUM(Sheet1:S3!$E$2:$F$6)";
    let before = doc.edit(empty.version(), |tx| {
        add_sheet(tx, "S2")?;
        let last = add_sheet(tx, "S3")?;
        for sheet in [first, last] {
            set_value(tx, cell(sheet, 19, 9), CellValue::Formula(over.into()))?;
        }
        define_name(tx, None, "Three", "=SUM(Sheet1:S3!$E$2:$E$6)")
    })?;
    let sheets = before.model().order().to_vec();
    for &id in &sheets {
        for (axis, at, op) in [
            (Axis::Columns, 1, Resize::Insert),
            (Axis::Columns, 4, Resize::Delete),
            (Axis::Rows, 0, Resize::Insert),
            (Axis::Rows, 2, Resize::Delete),
        ] {
            let after = doc.edit(doc.snapshot()?.version(), |tx| {
                resize(tx, id, axis, at, 1, op)
            })?;
            let found: Vec<_> = sheets
                .iter()
                .flat_map(|&sheet| {
                    let table = table(after.model(), sheet).unwrap();
                    table
                        .cells()
                        .filter_map(|((row, column), _)| table.formula(row, column))
                })
                .collect();
            assert_eq!(found, [over, over]);
            let name = after.model().defined_names().next().unwrap();
            assert_eq!(name.formula, "=SUM(Sheet1:S3!$E$2:$E$6)");
        }
    }
    Ok(())
}

#[test]
fn a_deleted_reference_keeps_the_name_of_its_sheet_as_in_excel() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let a = empty.model().order()[0];
    let before = doc.edit(empty.version(), |tx| {
        let b = add_sheet(tx, "S2")?;
        for (sheet, formula) in [(b, "=Sheet1!B2"), (a, "=B2+Sheet1!$B$2:$C$2")] {
            set_value(tx, cell(sheet, 5, 0), CellValue::Formula(formula.into()))?;
        }
        define_name(tx, None, "Qty", "=Sheet1!$B$2:$C$2")
    })?;
    let b = before.model().order()[1];
    let after = doc.edit(before.version(), |tx| {
        resize(tx, a, Axis::Rows, 1, 1, Resize::Delete)
    })?;
    assert_eq!(
        table(after.model(), b)?.formula(5, 0),
        Some("=Sheet1!#REF!")
    );
    assert_eq!(
        table(after.model(), a)?.formula(4, 0),
        Some("=#REF!+Sheet1!#REF!")
    );
    // Excel reads a name that holds only the error as =#REF!#REF!.
    let name = after.model().defined_name(None, "Qty").unwrap();
    assert_eq!(name.formula, format!("=Sheet1!{}", "#REF!"));
    Ok(())
}

/// Excel 16.0.20625 made the same copies. A part with the value stays merged, any other part takes only
/// the format.
#[test]
fn a_copied_part_of_a_merged_area_is_merged_when_it_has_the_value() -> Result<(), ModelError> {
    type Case<'a> = ([u32; 4], &'a [(u32, u32, &'a str, [u32; 2])], usize);
    let cases: [Case<'_>; 9] = [
        ([1, 1, 3, 3], &[(9, 7, "=G13+1", [3, 3])], 9),
        (
            [0, 0, 2, 2],
            &[(9, 7, "a", [1, 1]), (10, 8, "=H14+1", [1, 1])],
            1,
        ),
        ([1, 1, 3, 1], &[(9, 7, "=G13+1", [3, 1])], 3),
        ([1, 1, 1, 3], &[(9, 7, "=G13+1", [1, 3])], 3),
        ([1, 1, 3, 2], &[(9, 7, "=G13+1", [3, 2])], 6),
        ([2, 2, 4, 3], &[(11, 7, "=G9*2", [1, 1])], 4),
        ([2, 2, 1, 1], &[], 1),
        ([1, 3, 3, 1], &[], 3),
        (
            [1, 0, 4, 3],
            &[
                (9, 8, "=H13+1", [3, 2]),
                (12, 7, "7", [1, 1]),
                (12, 9, "=I10*2", [1, 1]),
            ],
            6,
        ),
    ];
    for to_other in [false, true] {
        let doc = new_workbook()?;
        let empty = doc.snapshot()?;
        let id = empty.model().order()[0];
        let start = doc.edit(empty.version(), |tx| {
            add_sheet(tx, "Other")?;
            set_value(tx, cell(id, 0, 0), CellValue::Text("a".into()))?;
            set_value(tx, cell(id, 1, 1), CellValue::Formula("=A5+1".into()))?;
            set_value(tx, cell(id, 4, 0), CellValue::Number(7.))?;
            set_value(tx, cell(id, 4, 2), CellValue::Formula("=B2*2".into()))?;
            update_look(tx, area(id, 1, 1, 3, 3), |look| {
                look.fill = Some(CellFill::Solid([255, 0, 0]));
            })?;
            merge(tx, area(id, 1, 1, 3, 3))
        })?;
        let place = start.model().order()[usize::from(to_other)];
        let mut base = start;
        for ([row, column, rows, columns], wanted, filled) in cases {
            let after = doc.edit(base.version(), |tx| {
                let source = area(id, row, column, rows, columns);
                copy_range(tx, source, cell(place, 9, 7)).map(drop)
            })?;
            let shown = table(after.model(), place)?;
            let mut found = Vec::new();
            let mut fills = 0;
            for r in 8..16 {
                for c in 6..13 {
                    let look = shown.grid().and_then(|grid| grid.look(r, c));
                    fills += usize::from(look.is_some_and(|look| look.fill.is_some()));
                    let text = match shown.value(r, c) {
                        CellValue::Blank => continue,
                        CellValue::Formula(text) | CellValue::Text(text) => text,
                        CellValue::Number(number) => number.to_string(),
                        other => panic!("{other:?}"),
                    };
                    let own = shown.cell(r, c).unwrap();
                    found.push((r, c, text, [own.row_span, own.column_span]));
                }
            }
            let parts = shown.merged_cells().filter(|((row, _), _)| *row >= 8);
            let spans = found.iter().filter(|(.., span)| *span != [1, 1]);
            assert_eq!(parts.count(), spans.count());
            let name = format!("{row} {column} {rows} {columns} {to_other}");
            let wanted: Vec<_> = wanted
                .iter()
                .map(|(r, c, text, span)| (*r, *c, (*text).to_owned(), *span))
                .collect();
            assert_eq!((found, fills), (wanted, filled), "{name}");
            base = doc.undo(after.version())?;
        }
    }
    Ok(())
}
