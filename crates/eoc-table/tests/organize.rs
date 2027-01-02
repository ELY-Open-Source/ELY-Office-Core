use eoc_model::{
    CellAddress, CellRange, CellValue as V, Document, FilterColumn, FilterCondition,
    FilterCriterion, FilterOperator, Format, ModelError, Object, ObjectId, Snapshot, Style, Table,
    Transaction, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{Axis, Resize, configure, merge, resize, set_number_format, set_value},
    eval::Context,
    organize::*,
    workbook::{add_sheet, new_workbook, protect_sheet, table},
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

fn book() -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let first = doc.snapshot().unwrap().model().order()[0];
    (doc, first)
}

fn edit(
    doc: &Document,
    f: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), f).unwrap()
}

fn data(s: &Snapshot, id: ObjectId) -> &Table {
    table(s.model(), id).unwrap()
}

fn run(doc: &Document) -> Snapshot {
    let report = Calculator::default()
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
    report.snapshot
}

fn values(column: u32, items: &[&str], blank: bool) -> FilterColumn {
    FilterColumn {
        column,
        condition: FilterCondition::Values {
            items: items.iter().map(|s| (*s).to_string()).collect(),
            blank,
        },
    }
}

fn criterion(operator: FilterOperator, v: &str) -> FilterCriterion {
    FilterCriterion {
        operator,
        value: v.into(),
    }
}

#[test]
fn two_filters_use_the_header_origin_case_folding_wildcards_and_intersection() {
    let (doc, id) = book();
    let range = area(id, 3, 4, 8, 2);
    let start = edit(&doc, |tx| {
        for (i, (s, v)) in [
            ("A*", 3.),
            ("A*", 4.),
            ("a*", 9.),
            ("AB", 5.),
            ("A?", 6.),
            ("B", 7.),
        ]
        .into_iter()
        .enumerate()
        {
            set_value(tx, at(id, i as u32 + 4, 4), V::Text(s.into()))?;
            set_value(tx, at(id, i as u32 + 4, 5), V::Number(v))?;
        }
        configure(tx, id, |g| g.rows.set_hidden(5..6, true))
    });
    use FilterOperator::*;
    let rules = vec![
        FilterColumn {
            column: 1,
            condition: FilterCondition::Custom {
                first: criterion(GreaterOrEqual, "4"),
                second: Some(criterion(Less, "9")),
                and: true,
            },
        },
        FilterColumn {
            column: 0,
            condition: FilterCondition::Custom {
                first: criterion(Equal, "a~*"),
                second: Some(criterion(Equal, "*~?")),
                and: false,
            },
        },
    ];
    let view = apply_filter(&doc, &start, range, rules).unwrap();
    let sheet = data(&view, id);
    assert_eq!(sheet.filters()[0].excluded, [4..5, 6..8, 9..11]);
    assert!(!sheet.is_filtered_out(5));
    assert!(sheet.grid().unwrap().rows.is_hidden(5));
    assert_eq!(
        sheet
            .grid()
            .unwrap()
            .rows
            .including_filters()
            .hidden()
            .collect::<Vec<_>>(),
        [4..8, 9..11]
    );
    let all = clear_filter(&doc, &view, id, None).unwrap();
    let rows = &data(&all, id).grid().unwrap().rows;
    assert_eq!(
        rows.hidden().collect::<Vec<_>>(),
        std::iter::once(5..6).collect::<Vec<_>>()
    );
    assert!(!rows.is_hidden(4));
    assert_eq!(data(&doc.undo(all.version()).unwrap(), id), sheet);
}

#[test]
fn sparse_filter_uses_confirmed_formula_results_and_respects_spills_and_blank_cells() {
    let (doc, id) = book();
    let start = edit(&doc, |tx| {
        set_value(tx, at(id, 1, 0), V::Formula("=SEQUENCE(3)".into()))?;
        set_value(tx, at(id, 4, 0), V::Text("".into()))?;
        set_value(tx, at(id, 5, 0), V::Number(0.))?;
        set_value(tx, at(id, WORKSHEET_ROWS - 1, 0), V::Text("EOC".into()))
    });
    let range = area(id, 0, 0, WORKSHEET_ROWS, 1);
    let rules = || vec![values(0, &["2.0", "eoc"], true)];
    assert!(matches!(
        apply_filter(&doc, &start, range, rules()),
        Err(ModelError::UnconfirmedCell(_))
    ));
    assert_eq!(doc.snapshot().unwrap().version(), start.version());
    let calculated = run(&doc);
    let s = apply_filter(&doc, &calculated, range, rules()).unwrap();
    // Excel 16.0.20625 counts the empty text in row 4 as an empty cell.
    assert_eq!(data(&s, id).filters()[0].excluded, [1..2, 3..4, 5..6]);
    edit(&doc, |tx| {
        set_value(tx, at(id, WORKSHEET_ROWS - 1, 0), V::Text("x".into()))
    });
    let s = run(&doc);
    assert!(!data(&s, id).is_filtered_out(WORKSHEET_ROWS - 1));
    let reapplied = reapply_filters(&doc, &s, id).unwrap();
    assert_eq!(
        data(&reapplied, id).filters()[0].excluded,
        [1..2, 3..4, 5..6, WORKSHEET_ROWS - 1..WORKSHEET_ROWS]
    );
}

/// bench/office answers of Excel 16.0.20625 for an empty cell, an empty text from a formula and as
/// input, a space, a zero and a text in the rows 2 to 8.
#[test]
fn empty_texts_and_spaces_are_filtered_like_empty_cells() {
    let (doc, id) = book();
    edit(&doc, |tx| {
        for (row, value) in [
            V::Blank,
            V::Formula("=\"\"".into()),
            V::Text(String::new()),
            V::Formula("=IF(1,\"\",1)".into()),
            V::Text(" ".into()),
            V::Number(0.),
            V::Text("x".into()),
        ]
        .into_iter()
        .enumerate()
        {
            set_value(tx, at(id, 21 + row as u32, 9), value)?;
        }
        Ok(())
    });
    let mut start = run(&doc);
    let not_blank = FilterColumn {
        column: 0,
        condition: FilterCondition::Custom {
            first: criterion(FilterOperator::NotEqual, " "),
            second: None,
            and: false,
        },
    };
    for (rule, hidden) in [
        (values(0, &[], true), 26..28),
        (not_blank, 21..26),
        (values(0, &["x"], true), 26..27),
        (values(0, &["x", "0"], false), 21..26),
    ] {
        let state = apply_filter(&doc, &start, area(id, 20, 9, 8, 1), vec![rule.clone()]).unwrap();
        assert_eq!(data(&state, id).filters()[0].excluded, [hidden], "{rule:?}");
        doc.undo(state.version()).unwrap();
        start = run(&doc);
    }
}

#[test]
fn filter_remaps_hidden_runs_and_relative_columns_and_rejects_duplicate_criteria() {
    let (doc, id) = book();
    let start = edit(&doc, |tx| set_value(tx, at(id, 4, 3), V::Boolean(false)));
    let range = area(id, 2, 2, 5, 3);
    let rule = values(1, &["FALSE"], false);
    assert!(apply_filter(&doc, &start, range, vec![rule.clone(), rule.clone()]).is_err());
    assert!(apply_filter(&doc, &start, range, vec![values(3, &["0"], false)]).is_err());
    apply_filter(&doc, &start, range, vec![rule]).unwrap();
    let moved = edit(&doc, |tx| {
        resize(tx, id, Axis::Rows, 0, 2, Resize::Insert)?;
        resize(tx, id, Axis::Columns, 3, 2, Resize::Insert)
    });
    let f = &data(&moved, id).filters()[0];
    assert_eq!((f.rows.clone(), f.columns.clone()), (4..9, 2..7));
    assert_eq!(f.criteria[0].column, 3);
    assert_eq!(f.excluded, [5..6, 7..9]);
    let joined = edit(&doc, |tx| resize(tx, id, Axis::Rows, 6, 1, Resize::Delete));
    let runs = &data(&joined, id).filters()[0].excluded;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0], 5..8);
    let dropped = edit(&doc, |tx| {
        resize(tx, id, Axis::Columns, 5, 1, Resize::Delete)
    });
    let f = &data(&dropped, id).filters()[0];
    assert!(f.excluded.is_empty() && f.criteria.is_empty());
    assert!(!data(&dropped, id).is_filtered_out(5));
}

#[test]
fn remove_duplicates_compacts_only_selected_columns_keeps_first_and_undoes_once() {
    let (doc, id) = book();
    let start = edit(&doc, |tx| {
        for (r, key) in [
            V::Text("EOC".into()),
            V::Text("EOC".into()),
            V::Text("eoc".into()),
            V::Number(0.),
            V::Number(-0.),
            V::Blank,
            V::Text("".into()),
            V::Boolean(false),
            V::Text("0".into()),
        ]
        .into_iter()
        .enumerate()
        {
            let r = r as u32;
            set_value(tx, at(id, r, 1), key)?;
            set_value(tx, at(id, r, 2), V::Number(r.into()))?;
            set_value(tx, at(id, r, 3), V::Number(r.into()))?;
        }
        Ok(())
    });
    let range = area(id, 0, 1, 9, 2);
    for cols in [&[][..], &[1, 1], &[3]] {
        assert!(remove_duplicates(&doc, &start, range, cols, true, 18).is_err());
    }
    assert!(matches!(
        remove_duplicates(&doc, &start, range, &[1], true, 17),
        Err(ModelError::ResourceLimit)
    ));
    let (next, n) = remove_duplicates(&doc, &start, range, &[1], true, 18).unwrap();
    assert_eq!(n, 2);
    let t = data(&next, id);
    for (r, old) in [0, 1, 3, 5, 6, 7, 8].into_iter().enumerate() {
        assert_eq!(t.value(r as u32, 2), V::Number(f64::from(old)));
    }
    for r in 0..9 {
        assert_eq!(t.value(r, 3), V::Number(r.into()));
        if r >= 7 {
            assert_eq!((t.value(r, 1), t.value(r, 2)), (V::Blank, V::Blank));
        }
    }
    assert_eq!(
        data(&doc.undo(next.version()).unwrap(), id),
        data(&start, id)
    );
}

#[test]
fn find_and_replace_map_case_expansions_to_utf8_and_keep_whole_cell_types() {
    let (doc, id) = book();
    let start = edit(&doc, |tx| {
        set_value(tx, at(id, 4, 1), V::Text("形势ßSs形式".into()))?;
        set_value(tx, at(id, 5, 1), V::Number(12.))?;
        set_value(tx, at(id, 6, 1), V::Formula("=B6+12".into()))
    });
    let range = area(id, 0, 0, WORKSHEET_ROWS, WORKSHEET_COLUMNS);
    let query = Find {
        text: "ss",
        search_in: SearchIn::Formulas,
        whole_cell: false,
        case_sensitive: false,
    };
    assert_eq!(find(&start, range, query, 1).unwrap(), [at(id, 4, 1)]);
    assert!(
        find(
            &start,
            range,
            Find {
                case_sensitive: true,
                ..query
            },
            1
        )
        .unwrap()
        .is_empty()
    );
    assert!(matches!(
        replace_all(&doc, &start, range, query, "A", 1),
        Err(ModelError::ResourceLimit)
    ));
    let (s, n) = replace_all(&doc, &start, range, query, "A", 2).unwrap();
    assert_eq!(
        (n, data(&s, id).value(4, 1)),
        (2, V::Text("形势AA形式".into()))
    );
    let query = Find {
        text: "12",
        whole_cell: true,
        ..query
    };
    let (s, n) = replace_all(&doc, &s, range, query, "18", 1).unwrap();
    assert_eq!((n, data(&s, id).value(5, 1)), (1, V::Number(18.)));
    let (s, n) = replace_all(
        &doc,
        &s,
        range,
        Find {
            whole_cell: false,
            ..query
        },
        "2",
        2,
    )
    .unwrap();
    assert_eq!(
        (n, data(&s, id).value(6, 1)),
        (1, V::Formula("=B6+2".into()))
    );
    let calculated = run(&doc);
    let query = Find {
        text: "20",
        search_in: SearchIn::Values,
        ..query
    };
    assert_eq!(find(&calculated, range, query, 1).unwrap(), [at(id, 6, 1)]);
    assert!(matches!(
        replace_all(&doc, &calculated, range, query, "", 1),
        Err(ModelError::InvalidCell(_))
    ));
    assert_eq!(doc.snapshot().unwrap().version(), calculated.version());
}

fn paste(mode: Paste) -> PasteOptions {
    PasteOptions {
        paste: mode,
        transpose: false,
        skip_blanks: false,
    }
}

#[test]
fn paste_transposes_overlapping_data_and_preserves_empty_text_while_skipping_blanks() {
    let (doc, id) = book();
    let start = edit(&doc, |tx| {
        set_value(tx, at(id, 0, 0), V::Text("".into()))?;
        set_value(tx, at(id, 0, 1), V::Text("01".into()))?;
        set_value(tx, at(id, 0, 2), V::Number(19.))?;
        set_value(tx, at(id, 1, 1), V::Boolean(true))?;
        set_value(tx, at(id, 2, 2), V::Text("EOC".into()))?;
        set_number_format(tx, at(id, 0, 2), Some("0.00".into()))
    });
    let options = PasteOptions {
        paste: Paste::ValuesAndNumberFormats,
        transpose: true,
        skip_blanks: true,
    };
    let target = at(id, 0, 1);
    let range = area(id, 0, 0, 2, 3);
    assert!(matches!(
        paste_special(&doc, &start, range, target, options, 5),
        Err(ModelError::ResourceLimit)
    ));
    let result = paste_special(&doc, &start, range, target, options, 6).unwrap();
    let sheet = data(&result, id);
    assert_eq!(sheet.value(0, 1), V::Text("".into()));
    assert_eq!(sheet.value(0, 2), V::Number(19.));
    assert_eq!(sheet.value(1, 1), V::Text("01".into()));
    assert_eq!(sheet.value(1, 2), V::Boolean(true));
    assert_eq!(sheet.value(2, 1), V::Number(19.));
    assert_eq!(sheet.number_format(2, 1), Some("0.00"));
    assert_eq!(sheet.value(2, 2), V::Text("EOC".into()));
    assert_eq!(
        data(&doc.undo(result.version()).unwrap(), id),
        data(&start, id)
    );
}

#[test]
fn special_paste_shifts_relative_formula_only_or_uses_confirmed_values_and_number_formats() {
    let (doc, id) = book();
    let s = edit(&doc, |tx| {
        set_value(tx, at(id, 0, 0), V::Number(3.))?;
        set_value(tx, at(id, 1, 1), V::Formula("=$A1+A$1".into()))?;
        set_number_format(tx, at(id, 1, 1), Some("0%".into()))?;
        let other = add_sheet(tx, "S2")?;
        set_number_format(tx, at(other, 3, 4), Some("0.00".into()))
    });
    let other = s.model().order()[1];
    let range = area(id, 1, 1, 1, 1);
    let dest = at(other, 3, 4);
    assert!(matches!(
        paste_special(&doc, &s, range, dest, paste(Paste::Values), 1),
        Err(ModelError::UnconfirmedCell(_))
    ));
    let copied = paste_special(&doc, &s, range, dest, paste(Paste::Formulas), 1).unwrap();
    let out = data(&copied, other);
    assert_eq!(out.formula(3, 4), Some("=$A3+D$1"));
    assert_eq!(out.number_format(3, 4), Some("0.00"));
    let styled = paste_special(
        &doc,
        &copied,
        range,
        dest,
        paste(Paste::FormulasAndNumberFormats),
        1,
    )
    .unwrap();
    assert_eq!(data(&styled, other).number_format(3, 4), Some("0%"));
    let calculated = run(&doc);
    let changed = paste_special(&doc, &calculated, range, dest, paste(Paste::Values), 1).unwrap();
    assert_eq!(data(&changed, other).value(3, 4), V::Number(6.));
    assert_eq!(data(&changed, other).number_format(3, 4), Some("0%"));
}

#[test]
fn copy_formats_or_widths_leaves_target_values_and_other_tracks_untouched() {
    let (doc, id) = book();
    let s = edit(&doc, |tx| {
        configure(tx, id, |g| {
            g.columns.set_size(0..1, Some(123456))?;
            g.rows.set_size(0..1, Some(222222))?;
            g.set_wrap(0..1, 0..1, true)?;
            g.set_locked(0..1, 0..1, false)
        })?;
        set_value(tx, at(id, 1, 2), V::Number(9.))?;
        set_number_format(tx, at(id, 0, 0), Some("#,##0".into()))
    });
    let range = area(id, 0, 0, 1, 1);
    let dst = at(id, 1, 2);
    let copied = paste_special(&doc, &s, range, dst, paste(Paste::Formats), 1).unwrap();
    let sheet = data(&copied, id);
    assert_eq!(sheet.number_format(1, 2), Some("#,##0"));
    assert_eq!(sheet.value(1, 2), V::Number(9.));
    let grid = sheet.grid().unwrap();
    assert!(grid.is_wrapped(1, 2) && !grid.is_locked(1, 2));
    assert!(grid.columns.size(2).is_none());
    let width = paste_special(&doc, &copied, range, dst, paste(Paste::ColumnWidths), 1).unwrap();
    let grid = data(&width, id).grid().unwrap();
    assert_eq!(grid.columns.size(2), Some(123456));
    assert!(grid.rows.size(1).is_none());
    assert_eq!(data(&width, id).value(1, 2), V::Number(9.));
}

#[test]
fn split_quotes_multiline_text_and_empty_fields_without_inference_or_implicit_overwrite() {
    let (doc, id) = book();
    let s = edit(&doc, |tx| {
        set_value(
            tx,
            at(id, 0, 0),
            V::Text("000123,\"A,\"\"B\"\"\",=2+2,".into()),
        )?;
        set_value(
            tx,
            at(id, 1, 0),
            V::Text("\"形势\r\n形式\",9876543210123456789".into()),
        )?;
        set_value(tx, at(id, 1, 1), V::Number(33.))
    });
    let options = SplitOptions {
        delimiter: ',',
        quote: Some('"'),
        overwrite: false,
    };
    let range = area(id, 0, 0, 2, 1);
    let target = at(id, 0, 0);
    assert!(
        matches!(split_columns(&doc,&s,range,target,options,6),Err(ModelError::InvalidCell(c)) if c==at(id,1,1))
    );
    let options = SplitOptions {
        overwrite: true,
        ..options
    };
    assert!(matches!(
        split_columns(&doc, &s, range, target, options, 5),
        Err(ModelError::ResourceLimit)
    ));
    assert!(
        split_columns(
            &doc,
            &s,
            range,
            at(id, 0, WORKSHEET_COLUMNS - 1),
            options,
            6
        )
        .is_err()
    );
    assert_eq!(doc.snapshot().unwrap().version(), s.version());
    let result = split_columns(&doc, &s, range, target, options, 6).unwrap();
    let sheet = data(&result, id);
    for (j, expected) in ["000123", "A,\"B\"", "=2+2", ""].into_iter().enumerate() {
        assert_eq!(sheet.value(0, j as u32), V::Text(expected.into()));
    }
    assert_eq!(sheet.value(1, 0), V::Text("形势\r\n形式".into()));
    assert_eq!(sheet.value(1, 1), V::Text("9876543210123456789".into()));
    assert_eq!(data(&doc.undo(result.version()).unwrap(), id), data(&s, id));
}

#[test]
fn invalid_split_merged_target_and_protection_never_apply_a_partial_edit() {
    let (doc, id) = book();
    let start = edit(&doc, |tx| {
        set_value(tx, at(id, 0, 0), V::Text("A,B".into()))?;
        set_value(tx, at(id, 1, 0), V::Text("A,\"B".into()))?;
        merge(tx, area(id, 5, 2, 2, 1))?;
        configure(tx, id, |g| g.set_locked(0..1, 0..1, false))
    });
    let range = area(id, 0, 0, 2, 1);
    let split = SplitOptions {
        delimiter: ',',
        quote: Some('"'),
        overwrite: true,
    };
    assert!(split_columns(&doc, &start, range, at(id, 0, 0), split, 10).is_err());
    for r in [4, 5, 6] {
        assert!(paste_special(&doc, &start, range, at(id, r, 2), paste(Paste::Values), 2).is_err());
    }
    assert_eq!(doc.snapshot().unwrap().version(), start.version());
    let locked = edit(&doc, |tx| protect_sheet(tx, id, true));
    let q = Find {
        text: "A",
        case_sensitive: true,
        whole_cell: false,
        search_in: SearchIn::Values,
    };
    assert!(replace_all(&doc, &locked, range, q, "X", 2).is_err());
    assert!(paste_special(&doc, &locked, range, at(id, 0, 0), paste(Paste::Values), 2).is_err());
    let current = doc.snapshot().unwrap();
    assert_eq!(current.version(), locked.version());
    assert_eq!(data(&current, id).value(0, 0), V::Text("A,B".into()));
}

#[test]
fn removing_a_duplicate_moves_totals_only_once_and_compacts_the_table_filter() {
    use eoc_model::{TableTotal, TotalFunction};
    use eoc_table::structured;
    let (doc, id) = book();
    let before = edit(&doc, |tx| {
        for (row, s) in ["K", "A", "A", "B", "C"].into_iter().enumerate() {
            set_value(tx, at(id, row as u32, 0), V::Text(s.into()))?;
        }
        set_value(tx, at(id, 0, 1), V::Text("N".into()))?;
        for row in 1..5 {
            set_value(tx, at(id, row, 1), V::Number(row.into()))?;
        }
        set_value(tx, at(id, 6, 1), V::Number(42.))?;
        let t = structured::create(tx, area(id, 0, 0, 5, 2), "Sales")?;
        structured::set_total(tx, id, t, 1, TableTotal::Label("A".into()))?;
        structured::set_total(tx, id, t, 2, TableTotal::Function(TotalFunction::Sum))?;
        structured::set_totals(tx, id, t, true)
    });
    let filtered = apply_filter(
        &doc,
        &before,
        area(id, 0, 0, 5, 2),
        vec![values(0, &["A", "C"], false)],
    )
    .unwrap();
    assert!(remove_duplicates(&doc, &filtered, area(id, 0, 0, 5, 1), &[0], true, 10).is_err());
    assert_eq!(data(&filtered, id).filters()[0].excluded[0], 3..4);
    let (s, removed) =
        remove_duplicates(&doc, &filtered, area(id, 0, 0, 6, 2), &[0], true, 12).unwrap();
    assert_eq!(removed, 1);
    let sheet = data(&s, id);
    let t = &sheet.structured_tables()[0];
    assert_eq!(t.rows, 0..5);
    assert!(t.totals);
    assert_eq!(sheet.value(2, 0), V::Text("B".into()));
    assert_eq!(sheet.value(3, 0), V::Text("C".into()));
    assert_eq!(sheet.value(4, 0), V::Text("A".into()));
    assert_eq!(sheet.formula(4, 1), Some("=SUBTOTAL(109,[N])"));
    assert_eq!(sheet.filters()[0].rows, 0..4);
    assert_eq!(sheet.filters()[0].excluded[0], 2..3);
    assert_eq!(sheet.value(5, 1), V::Blank);
    assert_eq!(sheet.value(6, 1), V::Number(42.));
    let ready = run(&doc);
    assert_eq!(
        ready.confirmed_result(at(id, 4, 1)),
        Some(&eoc_model::CalculatedValue::Number(5.))
    );
    assert_eq!(
        data(&doc.undo(ready.version()).unwrap(), id),
        data(&filtered, id)
    );
}

#[test]
fn foreign_cells_keep_complete_formulas_results_merges_and_their_look() {
    let (from, a) = book();
    let start = edit(&from, |tx| {
        let parent = tx.insert_style(Style {
            parent: None,
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        })?;
        let style = tx.insert_style(Style {
            parent: Some(parent),
            format: Format {
                italic: Some(true),
                ..Format::default()
            },
        })?;
        set_value(tx, at(a, 0, 0), V::Number(2.))?;
        set_value(tx, at(a, 0, 1), V::Formula("=A1*3".into()))?;
        set_value(tx, at(a, 1, 0), V::Formula("=A1+Z9".into()))?;
        set_value(tx, at(a, 2, 0), V::Text("wide".into()))?;
        merge(tx, area(a, 2, 0, 1, 3))?;
        let mut sheet = table(tx.model(), a)?.clone();
        let mut cell = sheet.cell(0, 0).unwrap().clone();
        cell.style = Some(style);
        sheet.set_typed(0, 0, cell, V::Number(2.)).unwrap();
        tx.replace(a, Object::Table(sheet))
    });
    let (to, b) = book();
    let range = area(a, 0, 0, 3, 2);
    let version = to.snapshot().unwrap().version();
    let paste = |expected, source: &Snapshot, row, cells| {
        let copied = CopiedCells {
            source,
            range,
            address: None,
            above: Arriving::default(),
        };
        let limits = PasteLimits { cells, links: true };
        paste_cells(&to, expected, copied, area(b, row, 2, 1, 1), limits)
    };
    assert_eq!(
        paste(version, &start, 4, 5).err(),
        Some(ModelError::ResourceLimit)
    );
    assert_eq!(to.snapshot().unwrap().version(), version);

    let pasted = paste(version, &start, 4, 16).ok().unwrap();
    assert_eq!(pasted.area, area(b, 4, 2, 3, 2));
    let next = pasted.snapshot;
    let sheet = data(&next, b);
    assert_eq!(sheet.value(4, 2), V::Number(2.));
    assert_eq!(sheet.value(4, 3), V::Formula("=C5*3".into()));
    assert_eq!(sheet.value(5, 2), V::Formula("=C5+AB13".into()));
    let wide = sheet.cell(6, 2).unwrap();
    assert_eq!((wide.row_span, wide.column_span), (1, 2));
    let style = sheet.cell(4, 2).unwrap().style.unwrap();
    let look = next.model().resolve_style(style).unwrap();
    assert_eq!((look.bold, look.italic), (Some(true), Some(true)));
    assert_eq!(next.model().style(style).unwrap().parent, None);

    // A second paste finds the same style again.
    let count = next.model().style_ids().count();
    let again = paste(next.version(), &start, 10, 16).ok().unwrap().snapshot;
    assert_eq!(again.model().style_ids().count(), count);
    let undone = to.undo(again.version()).unwrap();
    assert_eq!(data(&undone, b).value(10, 2), V::Blank);
}
