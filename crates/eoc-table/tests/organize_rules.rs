use eoc_model::{
    CalculatedValue as V, CellAddress, CellRange, CellValue as Data, Condition, ConditionalRule,
    ConditionalStyle, Format, ModelError, ObjectId, RuleLook, RulePrompt, RuleSettings, ScaleStop,
    ScaleValue, SheetRule, Snapshot, ValidationKind, ValidationRule, ValidationSeverity,
};
use eoc_table::{
    edit::{configure, set_number_format, set_value},
    eval::Context,
    organize::{
        Find, Paste, PasteOptions, SearchIn, SplitOptions, paste_special, replace_all,
        split_columns,
    },
    remap::{SortKey, copy_range, move_range, sort_rows},
    rules::{self, RuleError},
    workbook::{new_workbook, table},
};

const CONTEXT: Context = Context {
    now: 45888.75,
    seed: 7,
    cell_limit: 128,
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

fn list(range: CellRange, source: &str) -> SheetRule {
    SheetRule::validation(
        range,
        ValidationRule {
            kind: ValidationKind::List,
            allow_blank: false,
            input: RulePrompt {
                title: "EOC".into(),
                text: "形式".into(),
            },
            error: RulePrompt {
                title: "EOC".into(),
                text: "形势".into(),
            },
            severity: ValidationSeverity::Warning,
            ..Default::default()
        },
        vec![source.into()],
    )
}

fn high(range: CellRange, source: &str) -> SheetRule {
    SheetRule::conditional(
        range,
        ConditionalRule {
            priority: 1,
            stop_if_true: true,
            condition: Condition::Expression,
            style: ConditionalStyle {
                fill: Some([1, 2, 3].into()),
                font: Format {
                    bold: Some(true),
                    ..Default::default()
                },
                ..ConditionalStyle::default()
            },
        },
        vec![source.into()],
    )
}

fn scale(range: CellRange) -> SheetRule {
    SheetRule::conditional(
        range,
        ConditionalRule {
            priority: 2,
            stop_if_true: false,
            style: ConditionalStyle::default(),
            condition: Condition::ColorScale(vec![
                ScaleStop {
                    value: ScaleValue::Minimum,
                    color: [0, 0, 0].into(),
                },
                ScaleStop {
                    value: ScaleValue::Maximum,
                    color: [100, 100, 100].into(),
                },
            ]),
        },
        vec![],
    )
}

fn dropdown(s: &Snapshot, address: CellAddress, items: &[V]) -> Result<(), RuleError> {
    let result = rules::validate(s, address, &Data::Number(99.), &CONTEXT)?;
    assert!(!result.valid && result.show_dropdown);
    assert_eq!(result.items, items);
    assert_eq!(
        result.input,
        Some(RulePrompt {
            title: "EOC".into(),
            text: "形式".into()
        })
    );
    assert_eq!(
        result.error,
        Some(RulePrompt {
            title: "EOC".into(),
            text: "形势".into()
        })
    );
    assert_eq!(result.severity, Some(ValidationSeverity::Warning));
    Ok(())
}

fn color(s: &Snapshot, address: CellAddress, rgb: [u8; 3]) -> Result<(), RuleError> {
    let current = rules::style(s, address, &CONTEXT)?;
    assert_eq!(current.fill_rgb(), Some(rgb));
    assert_eq!(current.font.bold, (rgb == [1, 2, 3]).then_some(true));
    Ok(())
}

#[test]
fn full_copy_then_move_rebinds_each_row_list_and_gives_the_copied_scale_its_own_ends()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let source = area(id, 1, 1, 3, 3);
    let start = doc.edit(empty.version(), |tx| {
        for row in 1..4 {
            for (column, value) in [(1, row), (2, row), (3, row + 1)] {
                set_value(tx, at(id, row, column), Data::Number(value.into()))?;
            }
        }
        set_number_format(tx, at(id, 2, 1), Some("0.00".into()))?;
        configure(tx, id, |grid| {
            grid.set_wrap(2..3, 1..2, true)?;
            grid.set_locked(2..3, 1..2, false)
        })?;
        rules::insert(tx, list(area(id, 1, 1, 3, 1), "=C2:D2"))?;
        rules::insert(tx, high(area(id, 1, 1, 3, 1), "=C2>3"))?;
        rules::insert(tx, scale(area(id, 1, 1, 3, 1)))?;
        rules::insert(tx, list(area(id, 4, 6, 3, 1), r#"="EOC""#))?;
        Ok(())
    })?;
    dropdown(&start, at(id, 5, 6), &[V::Text("EOC".into())])?;
    let copied = doc.edit(start.version(), |tx| {
        copy_range(tx, source, at(id, 4, 6))?;
        set_value(tx, at(id, 5, 7), Data::Number(5.))?;
        set_value(tx, at(id, 6, 6), Data::Number(5.))
    })?;
    for (s, row, column) in [(&start, 2, 1), (&copied, 2, 1), (&copied, 5, 6)] {
        let t = table(s.model(), id)?;
        assert_eq!(t.number_format(row, column), Some("0.00"));
        let grid = t.grid().unwrap();
        assert!(grid.is_wrapped(row, column));
        assert!(!grid.is_locked(row, column));
    }
    dropdown(&copied, at(id, 5, 6), &[V::Number(5.), V::Number(3.)])?;
    dropdown(&copied, at(id, 2, 1), &[V::Number(2.), V::Number(3.)])?;
    color(&start, at(id, 2, 1), [50; 3])?;
    color(&copied, at(id, 2, 1), [50; 3])?;
    color(&copied, at(id, 5, 6), [1, 2, 3])?;
    let moved = doc.edit(copied.version(), |tx| {
        move_range(tx, area(id, 4, 6, 3, 3), at(id, 7, 10))
    })?;
    let t = table(moved.model(), id)?;
    assert_eq!(t.number_format(8, 10), Some("0.00"));
    assert_eq!(t.number_format(5, 6), None);
    assert_eq!(
        rules::validate(&moved, at(id, 5, 6), &Data::Number(1.), &CONTEXT)?.rule,
        None
    );
    dropdown(&moved, at(id, 8, 10), &[V::Number(5.), V::Number(3.)])?;
    color(&moved, at(id, 8, 10), [1, 2, 3])?;
    color(&moved, at(id, 2, 1), [50; 3])?;
    let restored = doc.undo(moved.version())?;
    assert_eq!(table(restored.model(), id)?, table(copied.model(), id)?);
    Ok(())
}

fn query(text: &str) -> Find<'_> {
    Find {
        text,
        search_in: SearchIn::Values,
        whole_cell: true,
        case_sensitive: true,
    }
}

#[test]
fn split_and_replace_keep_destination_rules_and_requery_the_changed_dropdown_source()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let before = doc.edit(empty.version(), |tx| {
        for (row, word) in [(1, "形式"), (2, "形势")] {
            set_value(
                tx,
                at(id, row, 0),
                Data::Text(format!(r#""{word}",0{row}"#)),
            )?;
            set_value(tx, at(id, row, 3), Data::Text(word.into()))?;
        }
        set_value(tx, at(id, 2, 2), Data::Text("EOC".into()))?;
        set_number_format(tx, at(id, 1, 2), Some("0.000".into()))?;
        configure(tx, id, |g| g.set_wrap(1..3, 1..2, true))?;
        rules::insert(tx, list(area(id, 1, 1, 2, 1), "=$D$2:$D$3"))?;
        rules::insert(tx, high(area(id, 1, 1, 2, 1), r#"=B2="形式""#))?;
        for (row, n) in [(1, 2.), (2, 5.), (3, 8.)] {
            set_value(tx, at(id, row, 4), Data::Number(n))?;
        }
        rules::insert(tx, scale(area(id, 1, 4, 3, 1)))?;
        Ok(())
    })?;
    let source = area(id, 1, 0, 2, 1);
    let target = at(id, 1, 1);
    let options = SplitOptions {
        delimiter: ',',
        quote: Some('"'),
        overwrite: false,
    };
    assert!(
        matches!(split_columns(&doc,&before,source,target,options,16),
        Err(ModelError::InvalidCell(p)) if p==at(id,2,2))
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    assert_eq!(table(doc.snapshot()?.model(), id)?.value(1, 1), Data::Blank);
    let split = split_columns(
        &doc,
        &before,
        source,
        target,
        SplitOptions {
            overwrite: true,
            ..options
        },
        16,
    )?;
    let t = table(split.model(), id)?;
    assert_eq!(t.value(1, 1), Data::Text("形式".into()));
    assert_eq!(t.value(1, 2), Data::Text("01".into()));
    assert_eq!(t.value(2, 2), Data::Text("02".into()));
    dropdown(
        &split,
        target,
        &[V::Text("形式".into()), V::Text("形势".into())],
    )?;
    assert!(rules::validate(&split, target, &t.value(1, 1), &CONTEXT)?.valid);
    color(&split, target, [1, 2, 3])?;
    color(&split, at(id, 2, 4), [50; 3])?;
    let (choices, n) = replace_all(&doc, &split, area(id, 1, 3, 2, 1), query("形式"), "EOC", 8)?;
    assert_eq!(n, 1);
    dropdown(
        &choices,
        target,
        &[V::Text("EOC".into()), V::Text("形势".into())],
    )?;
    assert!(!rules::validate(&choices, target, &t.value(1, 1), &CONTEXT)?.valid);
    let (words, n) = replace_all(
        &doc,
        &choices,
        area(id, 1, 1, 2, 1),
        query("形式"),
        "形势",
        8,
    )?;
    assert_eq!(n, 1);
    assert_eq!(rules::style(&words, target, &CONTEXT)?, RuleLook::default());
    let (numbers, n) = replace_all(&doc, &words, area(id, 1, 4, 3, 1), query("2"), "4", 8)?;
    assert_eq!(n, 1);
    assert_eq!(table(numbers.model(), id)?.value(1, 4), Data::Number(4.));
    color(&numbers, at(id, 2, 4), [25; 3])?;
    for s in [&split, &choices, &words, &numbers] {
        let data = table(s.model(), id)?;
        assert_eq!(data.annotations(), table(before.model(), id)?.annotations());
        assert_eq!(data.number_format(1, 2), Some("0.000"));
        assert!(data.grid().unwrap().is_wrapped(1, 1));
    }
    Ok(())
}

#[test]
fn special_paste_keeps_destination_validation_and_only_transfers_requested_formats()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let target = at(id, 1, 1);
    let range = area(id, 0, 0, 1, 1);
    let start = doc.edit(empty.version(), |tx| {
        set_value(tx, at(id, 0, 0), Data::Number(3.))?;
        set_value(tx, target, Data::Number(1.))?;
        set_number_format(tx, target, Some("0.00".into()))?;
        set_number_format(tx, at(id, 0, 0), Some("0.0%".into()))?;
        configure(tx, id, |grid| grid.set_wrap(0..1, 0..1, true))?;
        rules::insert(tx, list(range, r#"="3,4""#))?;
        rules::insert(tx, list(area(id, 1, 1, 1, 1), r#"="1,3""#))?;
        rules::insert(tx, high(area(id, 1, 1, 1, 1), "=B2>2"))?;
        Ok(())
    })?;
    let put = |snapshot: &Snapshot, paste| {
        paste_special(
            &doc,
            snapshot,
            range,
            target,
            PasteOptions {
                paste,
                skip_blanks: false,
                transpose: false,
            },
            4,
        )
    };
    let values = put(&start, Paste::Values)?;
    let formats = put(&values, Paste::Formats)?;
    let numbers = put(&doc.undo(formats.version())?, Paste::ValuesAndNumberFormats)?;
    let before = table(start.model(), id)?.annotations();
    for (snapshot, code, wrap) in [
        (&values, "0.00", false),
        (&formats, "0.0%", true),
        (&numbers, "0.0%", false),
    ] {
        let data = table(snapshot.model(), id)?;
        // The copied cell has no conditional format, and that is a format too.
        let rules = if wrap {
            &before.rules[..2]
        } else {
            &before.rules
        };
        assert_eq!(data.annotations().rules, rules);
        assert_eq!(data.number_format(1, 1), Some(code));
        assert_eq!(data.value(1, 1), Data::Number(3.));
        assert_eq!(data.grid().unwrap().is_wrapped(1, 1), wrap);
        dropdown(
            snapshot,
            target,
            &[V::Text("1".into()), V::Text("3".into())],
        )?;
        let current = rules::style(snapshot, target, &CONTEXT)?;
        assert_eq!(current.fill_rgb(), (!wrap).then_some([1, 2, 3]));
    }
    Ok(())
}

#[test]
fn stable_sort_moves_row_rules_and_direct_formats_but_preserves_whole_column_priority()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let range = area(id, 1, 0, 4, 6);
    let column = area(id, 1, 1, 4, 1);
    let start = doc.edit(empty.version(), |tx| {
        for (r, key, n, word) in [
            (1, 2., 3., "EOC"),
            (2, 1., 2., "形式"),
            (3, 1., 5., "形势"),
            (4, 2., 3., "形势"),
        ] {
            set_value(tx, at(id, r, 0), Data::Number(key))?;
            set_value(tx, at(id, r, 1), Data::Number(n))?;
            set_value(tx, at(id, r, 2), Data::Text(word.into()))?;
        }
        set_value(tx, at(id, 3, 4), Data::Text("形势".into()))?;
        set_value(tx, at(id, 3, 5), Data::Text("形式".into()))?;
        set_number_format(tx, at(id, 3, 1), Some("0.00".into()))?;
        configure(tx, id, |grid| grid.set_wrap(3..4, 2..3, true))?;
        rules::insert(tx, scale(column))?;
        rules::insert(tx, high(column, "=B2>=4"))?;
        rules::insert(tx, list(area(id, 3, 2, 1, 1), "=E4:F4"))?;
        Ok(())
    })?;
    let state = doc.edit(start.version(), |tx| {
        sort_rows(
            tx,
            range,
            &[
                SortKey {
                    column: 0,
                    descending: false,
                },
                SortKey {
                    column: 1,
                    descending: true,
                },
            ],
        )
    })?;
    let data = table(state.model(), id)?;
    assert_eq!(data.value(1, 2), Data::Text("形势".into()));
    assert_eq!(data.value(3, 2), Data::Text("EOC".into()));
    assert_eq!(data.value(4, 2), Data::Text("形势".into()));
    assert_eq!(data.number_format(1, 1), Some("0.00"));
    assert_eq!(data.number_format(3, 1), None);
    assert!(data.grid().unwrap().is_wrapped(1, 2));
    assert!(!data.grid().unwrap().is_wrapped(3, 2));
    let applied = &data.annotations().rules;
    assert_eq!(
        &applied[..2],
        &table(start.model(), id)?.annotations().rules[..2]
    );
    assert!(
        matches!(&applied[1].settings,RuleSettings::Conditional(s) if s.priority==1 && s.stop_if_true)
    );
    assert_eq!(applied[2], list(area(id, 1, 2, 1, 1), "=E2:F2"));
    dropdown(
        &state,
        at(id, 1, 2),
        &[V::Text("形势".into()), V::Text("形式".into())],
    )?;
    assert_eq!(
        rules::validate(&state, at(id, 3, 2), &Data::Blank, &CONTEXT)?.rule,
        None
    );
    color(&state, at(id, 1, 1), [1, 2, 3])?;
    color(&state, at(id, 2, 1), [0; 3])?;
    color(&state, at(id, 3, 1), [33; 3])?;
    let restored = doc.undo(state.version())?;
    assert_eq!(table(restored.model(), id)?, table(start.model(), id)?);
    let repeated = doc.redo(restored.version())?;
    assert_eq!(table(repeated.model(), id)?, data);
    Ok(())
}
