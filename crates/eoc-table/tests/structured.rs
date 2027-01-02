use eoc_model::{
    CalculatedValue as V, CellAddress, CellRange, CellValue as Data, Document, FilterColumn,
    FilterCondition, ModelError, ObjectId, Snapshot, StructuredTable, TableTotal, TotalFunction,
    Transaction,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{Axis, Resize, configure, merge, resize, set_value},
    eval::Context,
    formula,
    organize::{apply_filter, clear_filter},
    remap::{SortKey, sort_confirmed, sort_rows},
    structured,
    workbook::{add_sheet, define_name, new_workbook, protect_sheet, table},
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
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

fn edit(
    doc: &Document,
    f: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), f).unwrap()
}

fn sample() -> (Document, ObjectId, u32) {
    let doc = new_workbook().unwrap();
    let sheet = doc.snapshot().unwrap().model().order()[0];
    let initial = edit(&doc, |tx| {
        for (i, title) in ["Qty", "Price", "Amount"].into_iter().enumerate() {
            set_value(tx, at(sheet, 0, i as u32), Data::Text(title.into()))?;
        }
        for (r, q, p) in [(1, 2., 5.), (2, 3., 7.)] {
            set_value(tx, at(sheet, r, 0), Data::Number(q))?;
            set_value(tx, at(sheet, r, 1), Data::Number(p))?;
        }
        structured::create(tx, area(sheet, 0, 0, 3, 3), "Sales")?;
        Ok(())
    });
    let id = definition(&initial).id;
    (doc, sheet, id)
}

fn definition(s: &Snapshot) -> &StructuredTable {
    s.model().structured_table("sALes").unwrap().1
}

fn run(calc: &mut Calculator, doc: &Document) -> Snapshot {
    let report = calc
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            Command::Edit,
            Context {
                now: 45888.0,
                seed: 7,
                cell_limit: 16384,
            },
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty(), "{:?}", report.cycles);
    report.snapshot
}

fn put(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    row: u32,
    column: u32,
    source: &str,
) -> Result<(), ModelError> {
    set_value(tx, at(sheet, row, column), Data::Formula(source.into()))
}

/// Excel 16.0.20625 shows #SPILL! in every row for =[Qty]*Sales[Price] typed into a column of the table.
#[test]
fn whole_columns_typed_into_a_table_column_cannot_spill() {
    let (doc, sheet, id) = sample();
    edit(&doc, |tx| {
        let source = "=[Qty]*Sales[Price]";
        structured::set_calculated(tx, sheet, id, 3, Some(source.into()))
    });
    let state = run(&mut Calculator::default(), &doc);
    for row in [1, 2] {
        let result = state.confirmed_result(at(sheet, row, 2));
        assert_eq!(result, Some(&V::Error("#SPILL!".into())), "{row}");
    }
}

#[test]
fn implicit_and_explicit_current_rows_have_distinct_dependencies_from_full_columns() {
    let (doc, sheet, id) = sample();
    let before = edit(&doc, |tx| {
        let source = "=[@Qty]*Sales[@Price]";
        structured::set_calculated(tx, sheet, id, 3, Some(source.into()))?;
        structured::set_total(tx, sheet, id, 1, TableTotal::Label("Qty".into()))?;
        structured::set_total(tx, sheet, id, 3, TableTotal::Function(TotalFunction::Sum))?;
        let other = add_sheet(tx, "Sheet2")?;
        for (row, s) in [
            "=SUM(Sales[Amount])",
            "=SUM(Sales[[#Data],[Qty]:[Price]])",
            "=Sales[[#Headers],[Price]]",
            "=Sales[[#Totals],[Amount]]",
            "=SUM(Sales)",
            "=Sales[@Qty]",
            "=Sales[Unknown]",
            r#"=SUM(INDIRECT("Sales[Amount]"))"#,
        ]
        .into_iter()
        .enumerate()
        {
            put(tx, other, row as u32, 0, s)?;
        }
        Ok(())
    });
    let other = before.model().order()[1];
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc);
    assert_eq!(
        first.confirmed_result(at(sheet, 1, 2)),
        Some(&V::Number(10.))
    );
    assert_eq!(
        first.confirmed_result(at(sheet, 2, 2)),
        Some(&V::Number(21.))
    );
    assert_eq!(
        first.confirmed_result(at(sheet, 3, 2)),
        Some(&V::Number(31.))
    );
    for (row, n) in [(0, 31.), (1, 17.), (3, 31.), (4, 48.), (7, 31.)] {
        assert_eq!(
            first.confirmed_result(at(other, row, 0)),
            Some(&V::Number(n))
        );
    }
    assert_eq!(
        first.confirmed_result(at(other, 2, 0)),
        Some(&V::Text("Price".into()))
    );
    assert_eq!(
        first.confirmed_result(at(other, 5, 0)),
        Some(&V::Error("#VALUE!".into()))
    );
    assert_eq!(
        first.confirmed_result(at(other, 6, 0)),
        Some(&V::Error("#REF!".into()))
    );
    assert_eq!(
        calc.dependencies(at(other, 0, 0)),
        &[area(sheet, 1, 2, 2, 1)]
    );
    assert!(calc.dependents(at(sheet, 1, 0)).contains(&at(sheet, 1, 2)));
    assert!(!calc.dependents(at(sheet, 1, 0)).contains(&at(sheet, 2, 2)));
    let parsed = formula::parse("=Sales[[#All],[Qty]:[Price]]").unwrap();
    assert_eq!(
        parsed.references()[0].structured_range(first.model(), at(other, 2, 2)),
        Some(area(sheet, 0, 0, 4, 2))
    );
    edit(&doc, |tx| {
        structured::set_calculated(
            tx,
            sheet,
            id,
            3,
            Some("=[@Qty]*[[#This Row],[Price]]".into()),
        )?;
        set_value(tx, at(sheet, 2, 0), Data::Number(4.))
    });
    let next = run(&mut calc, &doc);
    assert_eq!(
        next.confirmed_result(at(other, 3, 0)),
        Some(&V::Number(38.))
    );
    assert_eq!(
        next.confirmed_result(at(other, 0, 0)),
        Some(&V::Number(38.))
    );
}

#[test]
fn typing_a_formula_populates_only_the_empty_column_and_expansion_preserves_exceptions() {
    let (doc, sheet, id) = sample();
    let initial = edit(&doc, |tx| {
        put(tx, sheet, 2, 2, "=A3*[@Price]")?;
        put(tx, sheet, 1, 6, "=SUM(Sales[Amount])")
    });
    assert_eq!(
        definition(&initial).columns[2].calculated.as_deref(),
        Some("=A2*[@Price]")
    );
    let mut calc = Calculator::default();
    assert_eq!(
        run(&mut calc, &doc).confirmed_result(at(sheet, 1, 6)),
        Some(&V::Number(31.))
    );
    let next = edit(&doc, |tx| {
        set_value(tx, at(sheet, 1, 2), Data::Number(17.))?;
        set_value(tx, at(sheet, 3, 0), Data::Number(4.))?;
        set_value(tx, at(sheet, 3, 1), Data::Number(8.))?;
        set_value(tx, at(sheet, 0, 3), Data::Text("Net".into()))?;
        put(tx, sheet, 1, 3, "=[@Amount]-1")
    });
    assert_eq!(definition(&next).id, id);
    assert_eq!(definition(&next).rows, 0..4);
    assert_eq!(definition(&next).column_range(), 0..4);
    let grid = table(next.model(), sheet).unwrap();
    assert_eq!(grid.formula(3, 2), Some("=A4*[@Price]"));
    assert_eq!(grid.value(1, 2), Data::Number(17.));
    let result = run(&mut calc, &doc);
    assert_eq!(
        result.confirmed_result(at(sheet, 1, 6)),
        Some(&V::Number(70.))
    );
    assert_eq!(
        result.confirmed_result(at(sheet, 3, 3)),
        Some(&V::Number(31.))
    );
    assert_eq!(
        calc.dependencies(at(sheet, 1, 6)),
        &[area(sheet, 1, 2, 3, 1)]
    );
    let undone = doc.undo(result.version()).unwrap();
    assert_eq!(definition(&undone), definition(&initial));
    let redone = doc.redo(undone.version()).unwrap();
    assert_eq!(definition(&redone), definition(&result));
    let cleared = edit(&doc, |tx| {
        structured::set_calculated(tx, sheet, id, 3, None)
    });
    let grid = table(cleared.model(), sheet).unwrap();
    assert_eq!(grid.value(1, 2), Data::Number(17.));
    assert_eq!(grid.value(2, 2), Data::Blank);
}

#[test]
fn rename_and_convert_to_range_rebind_formula_tokens_and_defined_names_only() {
    let (doc, sheet, id) = sample();
    let first = edit(&doc, |tx| {
        structured::set_calculated(tx, sheet, id, 3, Some("=[@Qty]*[@Price]".into()))?;
        define_name(tx, None, "SourceQty", "=Sales[Qty]")?;
        let other = add_sheet(tx, "Sheet2")?;
        put(tx, other, 0, 0, "=SUM(Sales[Qty])+SUM(SourceQty)")?;
        put(tx, other, 1, 0, r#"="Sales[Qty]""#)?;
        put(tx, other, 2, 0, "=SUM(Sales[[#Data],[Qty]:[Amount]])")
    });
    let other = first.model().order()[1];
    let next = edit(&doc, |tx| {
        structured::rename_column(tx, sheet, id, 1, "Q#[@]'")?;
        structured::rename(tx, sheet, id, "SalesNew")
    });
    let t = next.model().structured_table("SalesNew").unwrap().1;
    assert_eq!(t.id, id);
    assert_eq!(t.columns[0].id, 1);
    let source = table(next.model(), sheet).unwrap();
    assert_eq!(source.value(0, 0), Data::Text("Q#[@]'".into()));
    let target = table(next.model(), other).unwrap();
    assert_eq!(target.formula(1, 0), Some(r#"="Sales[Qty]""#));
    let formula = next
        .model()
        .defined_name(None, "SourceQty")
        .unwrap()
        .formula
        .as_str();
    assert!(formula.starts_with("=SalesNew[Q'#"));
    let mut calc = Calculator::default();
    let result = run(&mut calc, &doc);
    assert_eq!(
        result.confirmed_result(at(other, 0, 0)),
        Some(&V::Number(10.))
    );
    assert_eq!(
        result.confirmed_result(at(other, 2, 0)),
        Some(&V::Number(48.))
    );
    let detached = edit(&doc, |tx| structured::remove(tx, sheet, id));
    assert!(detached.model().structured_table("SalesNew").is_none());
    let grid = table(detached.model(), sheet).unwrap();
    assert_eq!(grid.formula(2, 2), Some("=$A$3*$B$3"));
    assert!(
        table(detached.model(), other)
            .unwrap()
            .formula(0, 0)
            .unwrap()
            .contains("!$A$2:$A$3")
    );
    assert_eq!(
        run(&mut calc, &doc).confirmed_result(at(other, 0, 0)),
        Some(&V::Number(10.))
    );
}

#[test]
fn subtotal_tracks_manual_and_filter_visibility_and_ignores_nested_subtotals() {
    let (doc, sheet, id) = sample();
    edit(&doc, |tx| {
        structured::set_total(tx, sheet, id, 1, TableTotal::Function(TotalFunction::Sum))?;
        structured::set_total(
            tx,
            sheet,
            id,
            2,
            TableTotal::Formula("=SUBTOTAL(9,[Price])".into()),
        )?;
        put(tx, sheet, 0, 5, "=SUBTOTAL(9,Sales[[#All],[Qty]])")?;
        put(tx, sheet, 1, 5, "=SUM(Sales[Qty])")
    });
    let mut calc = Calculator::default();
    let all = run(&mut calc, &doc);
    assert_eq!(all.confirmed_result(at(sheet, 3, 0)), Some(&V::Number(5.)));
    assert_eq!(all.confirmed_result(at(sheet, 0, 5)), Some(&V::Number(5.)));
    edit(&doc, |tx| {
        configure(tx, sheet, |grid| grid.rows.set_hidden(1..2, true))
    });
    let hidden = run(&mut calc, &doc);
    assert_eq!(
        hidden.confirmed_result(at(sheet, 3, 0)),
        Some(&V::Number(3.))
    );
    assert_eq!(
        hidden.confirmed_result(at(sheet, 3, 1)),
        Some(&V::Number(12.))
    );
    let only_first = FilterColumn {
        column: 0,
        condition: FilterCondition::Values {
            items: vec!["2".into()],
            blank: false,
        },
    };
    let filtered = apply_filter(
        &doc,
        &hidden,
        definition(&hidden).filter_range(sheet),
        vec![only_first],
    )
    .unwrap();
    assert!(table(filtered.model(), sheet).unwrap().is_filtered_out(2));
    let result = run(&mut calc, &doc);
    assert_eq!(
        result.confirmed_result(at(sheet, 3, 0)),
        Some(&V::Number(0.))
    );
    assert_eq!(
        result.confirmed_result(at(sheet, 3, 1)),
        Some(&V::Number(5.))
    );
    assert_eq!(
        result.confirmed_result(at(sheet, 0, 5)),
        Some(&V::Number(2.))
    );
    assert_eq!(
        result.confirmed_result(at(sheet, 1, 5)),
        Some(&V::Number(5.))
    );
    clear_filter(&doc, &result, sheet, Some(id)).unwrap();
    assert_eq!(
        run(&mut calc, &doc).confirmed_result(at(sheet, 3, 0)),
        Some(&V::Number(3.))
    );
}

#[test]
fn row_and_column_operations_preserve_ids_rebase_templates_and_invalidate_deleted_selectors() {
    let (doc, sheet, id) = sample();
    let initial = edit(&doc, |tx| {
        structured::set_calculated(tx, sheet, id, 3, Some("=A2*[@Price]".into()))?;
        structured::set_total(tx, sheet, id, 3, TableTotal::Function(TotalFunction::Sum))?;
        let other = add_sheet(tx, "Sheet2")?;
        define_name(tx, None, "Prices", "=Sales[Price]")?;
        put(tx, other, 0, 0, "=SUM(Sales[Price])")
    });
    let other = initial.model().order()[1];
    let inserted = edit(&doc, |tx| {
        resize(tx, sheet, Axis::Rows, 2, 1, Resize::Insert)?;
        set_value(tx, at(sheet, 2, 0), Data::Number(4.))?;
        set_value(tx, at(sheet, 2, 1), Data::Number(8.))?;
        resize(tx, sheet, Axis::Columns, 1, 1, Resize::Insert)?;
        resize(tx, sheet, Axis::Rows, 0, 2, Resize::Insert)
    });
    let t = definition(&inserted);
    assert_eq!(t.rows, 2..7);
    assert_eq!(t.column_range(), 0..4);
    assert_eq!(
        t.columns.iter().map(|c| c.id).collect::<Vec<_>>(),
        [1, 4, 2, 3]
    );
    assert_eq!(t.columns[1].name, "Column1");
    assert_eq!(t.columns[3].calculated.as_deref(), Some("=A4*[@Price]"));
    assert_eq!(
        table(inserted.model(), sheet).unwrap().formula(4, 3),
        Some("=A5*[@Price]")
    );
    let mut calc = Calculator::default();
    assert_eq!(
        run(&mut calc, &doc).confirmed_result(at(sheet, 6, 3)),
        Some(&V::Number(63.))
    );
    let removed = edit(&doc, |tx| {
        resize(tx, sheet, Axis::Columns, 2, 1, Resize::Delete)
    });
    let next = definition(&removed);
    assert_eq!(next.id, id);
    assert_eq!(next.columns[2].id, 3);
    assert_eq!(next.columns[2].calculated.as_deref(), Some("=A4*#REF!"));
    assert_eq!(
        removed
            .model()
            .defined_name(None, "Prices")
            .unwrap()
            .formula,
        "=#REF!"
    );
    assert_eq!(
        table(removed.model(), other).unwrap().formula(0, 0),
        Some("=SUM(#REF!)")
    );
    let undone = doc.undo(removed.version()).unwrap();
    assert_eq!(definition(&undone), t);
    let redone = doc.redo(undone.version()).unwrap();
    assert_eq!(definition(&redone), next);
}

#[test]
fn conflicting_names_overlaps_protection_and_occupied_totals_are_atomic() {
    let (doc, sheet, id) = sample();
    let s = doc.snapshot().unwrap();
    assert!(matches!(
        doc.edit(s.version(), |tx| structured::rename_column(
            tx, sheet, id, 2, "qty"
        )),
        Err(ModelError::NameConflict)
    ));
    assert!(matches!(
        doc.edit(s.version(), |tx| define_name(tx, None, "Sales", "=1")),
        Err(ModelError::NameConflict)
    ));
    assert!(
        doc.edit(s.version(), |tx| structured::rename(tx, sheet, id, "A1"))
            .is_err()
    );
    assert!(
        doc.edit(s.version(), |tx| {
            structured::create(tx, area(sheet, 0, 0, 2, 2), "Another")?;
            Ok(())
        })
        .is_err()
    );
    assert!(
        doc.edit(s.version(), |tx| merge(tx, area(sheet, 1, 2, 2, 1)))
            .is_err()
    );
    assert!(
        doc.edit(s.version(), |tx| resize(
            tx,
            sheet,
            Axis::Rows,
            0,
            1,
            Resize::Delete
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot().unwrap().version(), s.version());
    let occupied = edit(&doc, |tx| {
        set_value(tx, at(sheet, 4, 1), Data::Number(42.))?;
        set_value(tx, at(sheet, 3, 0), Data::Number(1.))
    });
    assert!(
        doc.edit(occupied.version(), |tx| structured::set_total(
            tx,
            sheet,
            id,
            1,
            TableTotal::Label("Qty".into())
        ))
        .is_err()
    );
    let after = doc.snapshot().unwrap();
    assert_eq!(after.version(), occupied.version());
    let grid = table(after.model(), sheet).unwrap();
    assert_eq!(grid.value(4, 0), Data::Blank);
    assert_eq!(grid.value(4, 1), Data::Number(42.));
    let locked = edit(&doc, |tx| protect_sheet(tx, sheet, true));
    assert!(
        doc.edit(locked.version(), |tx| structured::rename(
            tx, sheet, id, "SalesNew"
        ))
        .is_err()
    );
    assert!(
        doc.edit(locked.version(), |tx| structured::set_calculated(
            tx,
            sheet,
            id,
            3,
            Some("=1".into())
        ))
        .is_err()
    );
    assert!(
        doc.edit(locked.version(), |tx| structured::remove(tx, sheet, id))
            .is_err()
    );
    assert_eq!(doc.snapshot().unwrap().version(), locked.version());
}

fn values(column: u32, items: &[&str]) -> FilterColumn {
    FilterColumn {
        column,
        condition: FilterCondition::Values {
            items: items.iter().map(|s| (*s).to_owned()).collect(),
            blank: false,
        },
    }
}

#[test]
fn sorting_a_column_subset_projects_filter_runs_through_all_keys_and_keeps_manual_hiding() {
    let doc = new_workbook().unwrap();
    let sheet = doc.snapshot().unwrap().model().order()[0];
    let start = edit(&doc, |tx| {
        for (i, title) in ["Flag", "Key", "Seq", "N"].into_iter().enumerate() {
            set_value(tx, at(sheet, 1, 1 + i as u32), Data::Text(title.into()))?;
        }
        for (i, items) in [
            [0., 2., 3., 60.],
            [0., 1., 1., 50.],
            [1., 1., 2., 40.],
            [1., 2., 1., 30.],
            [0., 1., 2., 20.],
            [1., 1., 1., 10.],
        ]
        .into_iter()
        .enumerate()
        {
            for (j, n) in items.into_iter().enumerate() {
                set_value(tx, at(sheet, 2 + i as u32, 1 + j as u32), Data::Number(n))?;
            }
        }
        structured::create(tx, area(sheet, 1, 1, 7, 4), "Sales")?;
        configure(tx, sheet, |grid| grid.rows.set_hidden(5..6, true))
    });
    let filtered = apply_filter(
        &doc,
        &start,
        definition(&start).filter_range(sheet),
        vec![values(0, &["1"])],
    )
    .unwrap();
    assert_eq!(
        table(filtered.model(), sheet).unwrap().filters()[0].excluded,
        [2..4, 6..7]
    );
    let sorted = edit(&doc, |tx| {
        sort_rows(
            tx,
            area(sheet, 2, 1, 6, 3),
            &[
                SortKey {
                    column: 2,
                    descending: false,
                },
                SortKey {
                    column: 3,
                    descending: true,
                },
            ],
        )
    });
    let grid = table(sorted.model(), sheet).unwrap();
    assert_eq!(grid.filters()[0].excluded, [3..5, 6..7]);
    let rows = &grid.grid().unwrap().rows;
    assert!(rows.hidden().eq(std::iter::once(5..6)));
    assert!(rows.filtered().eq([3..5, 6..7]));
    for (i, original) in [4, 6, 3, 7, 2, 5].into_iter().enumerate() {
        let dest = 2 + i as u32;
        let before = table(filtered.model(), sheet).unwrap();
        for col in 1..4 {
            assert_eq!(grid.value(dest, col), before.value(original, col));
        }
        assert_eq!(grid.value(dest, 4), before.value(dest, 4));
        assert_eq!(
            grid.is_filtered_out(dest),
            grid.value(dest, 1) == Data::Number(0.)
        );
    }
    let undo = doc.undo(sorted.version()).unwrap();
    assert_eq!(
        table(undo.model(), sheet).unwrap(),
        table(filtered.model(), sheet).unwrap()
    );
    let redo = doc.redo(undo.version()).unwrap();
    assert_eq!(table(redo.model(), sheet).unwrap(), grid);
}

#[test]
fn confirmed_formula_sort_moves_filter_visibility_and_subtotal_but_not_a_hidden_index() {
    let (doc, sheet, id) = sample();
    let state = edit(&doc, |tx| {
        structured::set_calculated(tx, sheet, id, 3, Some("=[@Qty]*[@Price]".into()))?;
        set_value(tx, at(sheet, 3, 0), Data::Number(4.))?;
        set_value(tx, at(sheet, 3, 1), Data::Number(2.))?;
        structured::set_total(tx, sheet, id, 3, TableTotal::Function(TotalFunction::Sum))?;
        configure(tx, sheet, |grid| grid.rows.set_hidden(3..4, true))
    });
    let t = definition(&state);
    let filtered = apply_filter(
        &doc,
        &state,
        t.filter_range(sheet),
        vec![values(0, &["2", "4"])],
    )
    .unwrap();
    let keys = [SortKey {
        column: 2,
        descending: false,
    }];
    assert!(matches!(
        doc.edit(filtered.version(), |tx| sort_rows(
            tx,
            t.data_range(sheet),
            &keys
        )),
        Err(ModelError::UnconfirmedCell(_))
    ));
    let mut calc = Calculator::default();
    let confirmed = run(&mut calc, &doc);
    assert_eq!(
        confirmed.confirmed_result(at(sheet, 4, 2)),
        Some(&V::Number(10.))
    );
    let sorted = sort_confirmed(&doc, &confirmed, t.data_range(sheet), &keys).unwrap();
    let table_after = table(sorted.model(), sheet).unwrap();
    assert_eq!(table_after.value(1, 0), Data::Number(4.));
    assert_eq!(table_after.value(2, 0), Data::Number(2.));
    assert_eq!(table_after.value(3, 0), Data::Number(3.));
    assert!(!table_after.is_filtered_out(2));
    assert!(table_after.is_filtered_out(3));
    let recalculated = run(&mut calc, &doc);
    assert_eq!(
        recalculated.confirmed_result(at(sheet, 4, 2)),
        Some(&V::Number(18.))
    );
    let cleared = clear_filter(&doc, &recalculated, sheet, Some(id)).unwrap();
    let grid = table(cleared.model(), sheet).unwrap();
    assert!(grid.grid().unwrap().rows.is_hidden(3));
    assert!(!grid.is_filtered_out(3));
}

#[test]
fn a_partial_sort_cannot_move_only_some_predicates_or_part_of_the_filtered_rows() {
    let (doc, sheet, _) = sample();
    let first = edit(&doc, |tx| {
        set_value(tx, at(sheet, 1, 2), Data::Number(8.))?;
        set_value(tx, at(sheet, 2, 2), Data::Number(4.))
    });
    let filtered = apply_filter(
        &doc,
        &first,
        definition(&first).filter_range(sheet),
        vec![values(0, &["3"]), values(1, &["7"])],
    )
    .unwrap();
    let key = [SortKey {
        column: 0,
        descending: true,
    }];
    for range in [
        area(sheet, 1, 0, 2, 1),
        area(sheet, 1, 0, 1, 3),
        area(sheet, 0, 0, 3, 3),
        area(sheet, 1, 0, 3, 3),
    ] {
        assert!(
            matches!(doc.edit(filtered.version(),|tx|sort_rows(tx,range,&key)),
            Err(ModelError::InvalidRange(r)) if r==range)
        );
        assert_eq!(doc.snapshot().unwrap().version(), filtered.version());
    }
    let unrelated = edit(&doc, |tx| {
        sort_rows(
            tx,
            area(sheet, 1, 2, 2, 1),
            &[SortKey {
                column: 2,
                descending: false,
            }],
        )
    });
    let other = table(unrelated.model(), sheet).unwrap();
    assert_eq!(
        other.filters(),
        table(filtered.model(), sheet).unwrap().filters()
    );
    assert_eq!(other.value(1, 2), Data::Number(4.));
    assert!(other.is_filtered_out(1));
    let sorted = edit(&doc, |tx| sort_rows(tx, area(sheet, 1, 0, 2, 2), &key));
    let grid = table(sorted.model(), sheet).unwrap();
    assert_eq!(grid.value(1, 0), Data::Number(3.));
    assert!(!grid.is_filtered_out(1));
    assert!(grid.is_filtered_out(2));
}

#[test]
fn sorting_sparse_filter_ranges_handles_unoccupied_rows_as_runs() {
    use eoc_model::WORKSHEET_ROWS;
    let doc = new_workbook().unwrap();
    let sheet = doc.snapshot().unwrap().model().order()[0];
    let initial = edit(&doc, |tx| {
        set_value(tx, at(sheet, 0, 1), Data::Text("Flag".into()))?;
        set_value(tx, at(sheet, 0, 2), Data::Text("Key".into()))?;
        for (row, flag, key) in [(2, 1., 30.), (6, 0., 10.), (WORKSHEET_ROWS - 1, 1., 20.)] {
            set_value(tx, at(sheet, row, 1), Data::Number(flag))?;
            set_value(tx, at(sheet, row, 2), Data::Number(key))?;
        }
        Ok(())
    });
    let first = apply_filter(
        &doc,
        &initial,
        area(sheet, 0, 1, WORKSHEET_ROWS, 2),
        vec![values(0, &["1"])],
    )
    .unwrap();
    let old = table(first.model(), sheet).unwrap();
    assert_eq!(old.filters()[0].excluded, [1..2, 3..WORKSHEET_ROWS - 1]);
    let sorted = edit(&doc, |tx| {
        sort_rows(
            tx,
            area(sheet, 1, 1, WORKSHEET_ROWS - 1, 2),
            &[SortKey {
                column: 2,
                descending: false,
            }],
        )
    });
    let next = table(sorted.model(), sheet).unwrap();
    assert_eq!(next.filters()[0].excluded, [1..2, 4..WORKSHEET_ROWS]);
    assert!(next.allocated_blocks() <= old.allocated_blocks());
    assert_eq!(next.value(2, 2), Data::Number(20.));
    assert_eq!(next.value(WORKSHEET_ROWS - 1, 2), Data::Blank);
}
