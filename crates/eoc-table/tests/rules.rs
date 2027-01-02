use eoc_model::{
    CalculatedValue as V, CellAddress, CellRange, CellValue as Data, Condition, ConditionalRule,
    ConditionalStyle, Format, ModelError, ObjectId, RuleLook, RuleOperator as Op, RulePrompt,
    RuleSettings, ScaleStop, ScaleValue, SheetRule, ValidationKind as Kind, ValidationRule,
    ValidationSeverity, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{self, set_value},
    eval::{Context, EvalError},
    rules::{self, Evaluator, RuleError},
    workbook::{self, new_workbook, table},
};

const CONTEXT: Context = Context {
    now: 45888.75,
    seed: 7,
    cell_limit: 32,
};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, first_row: u32, first_column: u32, row_count: u32) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column,
        row_count,
        column_count: 1,
    }
}

fn validation(range: CellRange, kind: Kind, op: Op, text: &[&str]) -> SheetRule {
    SheetRule::validation(
        range,
        ValidationRule {
            kind,
            operator: op,
            allow_blank: false,
            ..Default::default()
        },
        text.iter().map(|s| (*s).to_owned()).collect(),
    )
}

fn conditional(
    range: CellRange,
    priority: u32,
    condition: Condition,
    style: ConditionalStyle,
    text: &[&str],
) -> SheetRule {
    SheetRule::conditional(
        range,
        ConditionalRule {
            condition,
            priority,
            style,
            stop_if_true: false,
        },
        text.iter().map(|s| (*s).to_owned()).collect(),
    )
}

#[test]
fn inline_list_and_prompts_distinguish_stops_from_explicitly_accepted_warnings()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let point = cell(id, 1, 0);
    let mut options = ValidationRule {
        kind: Kind::List,
        input: RulePrompt {
            title: "EOC".into(),
            text: "形式".into(),
        },
        error: RulePrompt {
            title: "EOC".into(),
            text: "形势".into(),
        },
        ..Default::default()
    };
    let list = |v| SheetRule::validation(area(id, 0, 0, 2), v, vec![r#"="EOC,2,形式""#.into()]);
    let start = doc.edit(empty.version(), |tx| {
        rules::insert(tx, list(options.clone()))?;
        Ok(())
    })?;
    let invalid = Data::Text("形势".into());
    let info = rules::validate(&start, point, &invalid, &CONTEXT)?;
    assert_eq!(
        info.items,
        [
            V::Text("EOC".into()),
            V::Text("2".into()),
            V::Text("形式".into())
        ]
    );
    assert!(!info.valid && info.show_dropdown);
    assert_eq!(info.input, Some(options.input.clone()));
    assert_eq!(info.error, Some(options.error.clone()));
    assert_eq!(info.severity, Some(ValidationSeverity::Stop));
    for value in [Data::Text("eoc".into()), Data::Number(2.), Data::Blank] {
        let result = rules::validate(&start, point, &value, &CONTEXT)?;
        assert!(result.valid && result.error.is_none());
    }
    assert!(
        matches!(rules::enter(&doc,&start,point,invalid.clone(),&CONTEXT,true),
        Err(RuleError::InvalidInput(e)) if *e==info)
    );
    assert_eq!(doc.snapshot()?.version(), start.version());
    options.severity = ValidationSeverity::Warning;
    options.show_input = false;
    options.show_dropdown = false;
    let warning = doc.edit(start.version(), |tx| {
        rules::replace(tx, id, 0, list(options))
    })?;
    assert!(
        matches!(rules::enter(&doc,&warning,point,invalid.clone(),&CONTEXT,false),
        Err(RuleError::InvalidInput(e)) if e.severity==Some(ValidationSeverity::Warning) && !e.show_dropdown && e.input.is_none())
    );
    let accepted = rules::enter(&doc, &warning, point, invalid.clone(), &CONTEXT, true)?;
    assert_eq!(table(accepted.model(), id)?.value(1, 0), invalid);
    assert!(matches!(
        rules::enter(&doc, &warning, point, Data::Number(2.), &CONTEXT, false),
        Err(RuleError::Model(_))
    ));
    let undo = doc.undo(accepted.version())?;
    assert_eq!(table(undo.model(), id)?.value(1, 0), Data::Blank);
    let redo = doc.redo(undo.version())?;
    assert_eq!(table(redo.model(), id)?.value(1, 0), invalid);
    let locked = doc.edit(redo.version(), |tx| workbook::protect_sheet(tx, id, true))?;
    assert!(matches!(
        rules::enter(&doc, &locked, point, Data::Number(2.), &CONTEXT, false),
        Err(RuleError::Model(_))
    ));
    assert_eq!(doc.snapshot()?.version(), locked.version());
    Ok(())
}

#[test]
fn limits_types_and_inclusive_edges_use_typed_values() -> Result<(), RuleError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let cases = [
        (
            Kind::Whole,
            Op::Between,
            vec!["=1", "=3"],
            Data::Number(3.),
            Data::Number(1.5),
        ),
        (
            Kind::Decimal,
            Op::NotBetween,
            vec!["=-1", "=0"],
            Data::Number(0.5),
            Data::Number(-1.),
        ),
        (
            Kind::TextLength,
            Op::Equal,
            vec!["=2"],
            Data::Text("形式".into()),
            Data::Text("EOC".into()),
        ),
        (
            Kind::Time,
            Op::GreaterThan,
            vec!["=0.25"],
            Data::Number(0.75),
            Data::Number(2.),
        ),
        (
            Kind::Date,
            Op::LessThanOrEqual,
            vec!["=45888"],
            Data::Number(45888.),
            Data::Number(45889.),
        ),
        (
            Kind::Decimal,
            Op::NotEqual,
            vec!["=2"],
            Data::Number(2.5),
            Data::Number(2.),
        ),
    ];
    let state = doc.edit(start.version(), |tx| {
        for (j, (kind, op, formulas, ..)) in cases.iter().enumerate() {
            rules::insert(
                tx,
                validation(area(id, 0, j as u32, 1), *kind, *op, formulas),
            )?;
        }
        Ok(())
    })?;
    for (j, (_, _, _, good, bad)) in cases.iter().enumerate() {
        let at = cell(id, 0, j as u32);
        assert!(rules::validate(&state, at, good, &CONTEXT)?.valid);
        assert!(!rules::validate(&state, at, bad, &CONTEXT)?.valid);
        assert!(!rules::validate(&state, at, &Data::Blank, &CONTEXT)?.valid);
    }
    Ok(())
}

#[test]
fn custom_formula_sees_candidate_not_old_data_and_rebases_on_relocation_and_insert()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let start = doc.edit(empty.version(), |tx| {
        set_value(tx, cell(id, 2, 0), Data::Number(7.))?;
        set_value(tx, cell(id, 2, 1), Data::Number(8.))?;
        rules::insert(
            tx,
            validation(area(id, 1, 1, 2), Kind::Custom, Op::Between, &["=B2>$A2"]),
        )?;
        Ok(())
    })?;
    assert!(!rules::validate(&start, cell(id, 2, 1), &Data::Number(6.), &CONTEXT)?.valid);
    assert!(
        rules::validate(
            &start,
            cell(id, 2, 1),
            &Data::Formula("=4+4".into()),
            &CONTEXT
        )?
        .valid
    );
    let moved = doc.edit(start.version(), |tx| {
        rules::relocate(tx, id, 0, area(id, 2, 2, 2))?;
        edit::resize(tx, id, edit::Axis::Rows, 1, 1, edit::Resize::Insert)
    })?;
    let changed = &table(moved.model(), id)?.annotations().rules[0];
    assert_eq!(changed.formulas, ["=C4>$A4"]);
    assert_eq!(changed.range, area(id, 3, 2, 2));
    assert!(!rules::validate(&moved, cell(id, 3, 2), &Data::Number(7.), &CONTEXT)?.valid);
    assert_eq!(
        rules::validate(&moved, cell(id, 3, 1), &Data::Number(7.), &CONTEXT)?.rule,
        None
    );
    assert!(matches!(
        doc.edit(moved.version(), |tx| {
            set_value(tx, cell(id, 0, 0), Data::Number(2.))?;
            rules::insert(
                tx,
                validation(area(id, 4, 2, 1), Kind::Any, Op::Between, &[]),
            )?;
            Ok(())
        }),
        Err(ModelError::InvalidRange(_))
    ));
    assert_eq!(doc.snapshot()?.version(), moved.version());
    assert_eq!(table(doc.snapshot()?.model(), id)?.value(0, 0), Data::Blank);
    let removed = doc.edit(moved.version(), |tx| rules::remove(tx, id, 0))?;
    assert!(table(removed.model(), id)?.annotations().rules.is_empty());
    Ok(())
}

#[test]
fn named_lists_do_not_guess_formula_results_and_range_limits_are_checked() -> Result<(), RuleError>
{
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let start = doc.edit(empty.version(), |tx| {
        let source = workbook::add_sheet(tx, "S2")?;
        set_value(tx, cell(source, 0, 0), Data::Number(3.))?;
        set_value(tx, cell(source, 1, 0), Data::Formula("=A1*2".into()))?;
        set_value(tx, cell(source, 2, 0), Data::Boolean(true))?;
        workbook::define_name(tx, None, "Tax", "=S2!$A$1:$A$3")?;
        rules::insert(
            tx,
            validation(area(id, 0, 0, 3), Kind::List, Op::Between, &["=Tax"]),
        )?;
        rules::insert(
            tx,
            validation(area(id, 0, 1, 1), Kind::List, Op::Between, &["=S2!$A:$A"]),
        )?;
        Ok(())
    })?;
    let at = cell(id, 1, 0);
    let data = Data::Number(6.);
    assert!(matches!(
        rules::validate(&start, at, &data, &CONTEXT),
        Err(RuleError::Eval(EvalError::Pending(_)))
    ));
    assert_eq!(
        rules::validate(&start, cell(id, 0, 1), &data, &CONTEXT),
        Err(RuleError::Limit)
    );
    let calc = Calculator::default()
        .calculate(&doc, start.version(), Command::Full, CONTEXT)
        .unwrap()
        .snapshot;
    let actual = rules::validate(&calc, at, &data, &CONTEXT)?;
    assert!(actual.valid && actual.show_dropdown);
    assert_eq!(
        actual.items,
        [V::Number(3.), V::Number(6.), V::Boolean(true)]
    );
    let source = calc.model().order()[1];
    let changed = doc.edit(calc.version(), |tx| {
        set_value(tx, cell(source, 0, 0), Data::Number(2.))
    })?;
    assert!(matches!(
        rules::validate(&changed, at, &data, &CONTEXT),
        Err(RuleError::Eval(EvalError::Pending(_)))
    ));
    Ok(())
}

#[test]
fn priority_stop_and_font_overlay_use_the_current_row_and_keep_base_data_intact()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let range = area(id, 0, 1, 3);
    let start = doc.edit(empty.version(), |tx| {
        for row in 0..3 {
            set_value(tx, cell(id, row, 1), Data::Number(row.into()))?;
        }
        set_value(tx, cell(id, 2, 0), Data::Number(1.))?;
        let low = ConditionalStyle {
            font: Format {
                bold: Some(false),
                italic: Some(true),
                ..Default::default()
            },
            fill: Some([1, 2, 3].into()),
            ..ConditionalStyle::default()
        };
        let high = ConditionalStyle {
            font: Format {
                bold: Some(true),
                ..Default::default()
            },
            fill: Some([4, 5, 6].into()),
            ..ConditionalStyle::default()
        };
        rules::insert(
            tx,
            conditional(
                range,
                3,
                Condition::CellIs(Op::GreaterThanOrEqual),
                low,
                &["=0"],
            ),
        )?;
        rules::insert(
            tx,
            conditional(range, 2, Condition::CellIs(Op::GreaterThan), high, &["=0"]),
        )?;
        rules::insert(
            tx,
            SheetRule::conditional(
                range,
                ConditionalRule {
                    condition: Condition::Expression,
                    priority: 1,
                    stop_if_true: true,
                    style: ConditionalStyle {
                        fill: Some([7, 8, 9].into()),
                        ..Default::default()
                    },
                },
                vec!["=$A1>0".into()],
            ),
        )?;
        Ok(())
    })?;
    let mut eval = Evaluator::new(&start, &CONTEXT);
    let first = eval.style(cell(id, 0, 1))?;
    assert_eq!(first.fill_rgb(), Some([1, 2, 3]));
    assert_eq!(first.font.bold, Some(false));
    let second = eval.style(cell(id, 1, 1))?;
    assert_eq!(second.fill_rgb(), Some([4, 5, 6]));
    assert_eq!(
        (second.font.bold, second.font.italic),
        (Some(true), Some(true))
    );
    let third = eval.style(cell(id, 2, 1))?;
    assert_eq!(third.fill_rgb(), Some([7, 8, 9]));
    assert_eq!(third.font, Format::default());
    assert_eq!(table(start.model(), id)?.value(2, 1), Data::Number(2.));
    Ok(())
}

#[test]
fn sparse_color_scale_distinguishes_percent_and_percentile_and_recomputes_after_edits()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let range = CellRange {
        column_count: WORKSHEET_COLUMNS,
        ..area(id, 0, 0, WORKSHEET_ROWS)
    };
    let last = cell(id, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
    let mid = cell(id, 1, 2);
    let rule = |threshold| {
        conditional(
            range,
            1,
            Condition::ColorScale(vec![
                ScaleStop {
                    value: ScaleValue::Minimum,
                    color: [0, 0, 0].into(),
                },
                ScaleStop {
                    value: threshold,
                    color: [100, 0, 0].into(),
                },
                ScaleStop {
                    value: ScaleValue::Maximum,
                    color: [100, 100, 100].into(),
                },
            ]),
            ConditionalStyle::default(),
            &[],
        )
    };
    let start = doc.edit(empty.version(), |tx| {
        set_value(tx, cell(id, 0, 0), Data::Number(0.))?;
        set_value(tx, mid, Data::Number(10.))?;
        set_value(tx, last, Data::Number(100.))?;
        set_value(tx, cell(id, 1, 1), Data::Text("EOC".into()))?;
        rules::insert(tx, rule(ScaleValue::Percent(50)))?;
        Ok(())
    })?;
    let mut eval = Evaluator::new(&start, &CONTEXT);
    assert_eq!(eval.style(mid)?.fill_rgb(), Some([20, 0, 0]));
    assert_eq!(eval.style(last)?.fill_rgb(), Some([100, 100, 100]));
    assert_eq!(eval.style(cell(id, 1, 1))?, RuleLook::default());
    let changed = doc.edit(start.version(), |tx| {
        rules::replace(tx, id, 0, rule(ScaleValue::Percentile(50)))
    })?;
    assert_eq!(
        rules::style(&changed, mid, &CONTEXT)?.fill_rgb(),
        Some([100, 0, 0])
    );
    assert_eq!(eval.style(mid)?.fill_rgb(), Some([20, 0, 0]));
    let mut invalid = rule(ScaleValue::Formula);
    assert!(matches!(
        doc.edit(changed.version(), |tx| rules::replace(
            tx,
            id,
            0,
            invalid.clone()
        )),
        Err(ModelError::InvalidRange(_))
    ));
    invalid.formulas.push("=$A$1+20".into());
    let custom = doc.edit(changed.version(), |tx| rules::replace(tx, id, 0, invalid))?;
    assert_eq!(
        rules::style(&custom, mid, &CONTEXT)?.fill_rgb(),
        Some([50, 0, 0])
    );
    let duplicate = rule(ScaleValue::Percent(30));
    assert!(
        doc.edit(custom.version(), |tx| rules::insert(tx, duplicate)
            .map(|_| ()))
            .is_err()
    );
    let mut bad = rule(ScaleValue::Percent(101));
    assert!(!bad.valid_settings());
    bad.settings = RuleSettings::default();
    assert!(
        doc.edit(custom.version(), |tx| rules::replace(tx, id, 0, bad))
            .is_err()
    );
    Ok(())
}

#[test]
fn grid_uses_the_same_conditional_font_and_interpolated_background_as_rule_queries()
-> Result<(), RuleError> {
    use eoc_render::{DeviceRect, EMU_PER_LOGICAL_PX};
    use eoc_table::grid::GridView;
    use eoc_text::{Fonts, TextStyle};
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let state = doc.edit(empty.version(), |tx| {
        for row in 0..3 {
            set_value(tx, cell(id, row, 0), Data::Text("EOC".into()))?;
            set_value(tx, cell(id, row, 1), Data::Number(row.into()))?;
        }
        let font = Format {
            bold: Some(true),
            color_rgb: Some([220, 0, 0]),
            ..Default::default()
        };
        rules::insert(
            tx,
            conditional(
                area(id, 0, 0, 3),
                1,
                Condition::Expression,
                ConditionalStyle {
                    font,
                    fill: Some([230, 240, 250].into()),
                    ..ConditionalStyle::default()
                },
                &["=$B1=1"],
            ),
        )?;
        rules::insert(
            tx,
            conditional(
                area(id, 0, 1, 3),
                2,
                Condition::ColorScale(vec![
                    ScaleStop {
                        value: ScaleValue::Minimum,
                        color: [20, 60, 100].into(),
                    },
                    ScaleStop {
                        value: ScaleValue::Maximum,
                        color: [100, 140, 180].into(),
                    },
                ]),
                ConditionalStyle::default(),
                &[],
            ),
        )?;
        Ok(())
    })?;
    let mut view = GridView::new(128, 60, 1., 1.).unwrap();
    view.calculation = CONTEXT;
    let frame = view.layout(&state, id).unwrap();
    assert_eq!(frame.visible().len(), 6);
    for visible in frame.visible() {
        let expected = rules::style(&state, visible.address, &CONTEXT)?;
        assert_eq!(
            visible.conditional.as_deref().cloned().unwrap_or_default(),
            expected
        );
    }
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    let default = TextStyle {
        families: vec!["EOC-Latn".into()],
        size_emu: 12 * EMU_PER_LOGICAL_PX,
        ..Default::default()
    };
    let rect = DeviceRect {
        x: 0,
        y: 0,
        width: 128,
        height: 60,
    };
    let tile = frame
        .paint(&mut fonts, &default, rect, 128 * 60 * 4)
        .unwrap();
    let pixels = tile.pixels().as_chunks::<4>().0;
    for (row, rgb) in [[20, 60, 100], [60, 100, 140], [100, 140, 180]]
        .into_iter()
        .enumerate()
    {
        let [r, g, b] = rgb;
        let start = 128 * 20 * row;
        assert_eq!(pixels[start + 66], [r, g, b, 255]);
        assert_eq!(
            pixels[start + 60],
            if row == 1 {
                [230, 240, 250, 255]
            } else {
                [255; 4]
            }
        );
        let red = pixels[start..start + 128 * 20]
            .as_chunks::<128>()
            .0
            .iter()
            .flat_map(|line| &line[..63])
            .filter(|p| p[0] > 150 && p[1] < 100 && p[2] < 100)
            .count();
        assert_eq!(red > 4, row == 1);
    }
    Ok(())
}

#[test]
fn trial_follows_transitive_dependencies_without_publishing_them_or_accepting_cycles()
-> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let a = cell(id, 0, 0);
    let b = cell(id, 0, 1);
    let c = cell(id, 0, 2);
    let loaded = doc.edit(empty.version(), |tx| {
        set_value(tx, a, Data::Number(1.))?;
        set_value(tx, b, Data::Formula("=A1*2".into()))?;
        set_value(tx, cell(id, 1, 1), Data::Number(3.))?;
        set_value(tx, c, Data::Formula("=SUM(B1:B2)".into()))?;
        rules::insert(
            tx,
            validation(area(id, 0, 0, 1), Kind::Custom, Op::Between, &["=C1<=10"]),
        )?;
        Ok(())
    })?;
    assert!(
        matches!(rules::validate(&loaded,a,&Data::Number(3.),&CONTEXT),Err(RuleError::Eval(EvalError::Pending(at))) if at==c)
    );
    let current = Calculator::default()
        .calculate(&doc, loaded.version(), Command::Full, CONTEXT)
        .unwrap()
        .snapshot;
    assert_eq!(current.confirmed_result(c), Some(&V::Number(5.)));
    assert!(rules::validate(&current, a, &Data::Number(3.), &CONTEXT)?.valid);
    assert!(!rules::validate(&current, a, &Data::Number(4.), &CONTEXT)?.valid);
    assert!(matches!(
        rules::enter(&doc, &current, a, Data::Number(4.), &CONTEXT, true),
        Err(RuleError::InvalidInput(_))
    ));
    assert!(matches!(
        rules::enter(
            &doc,
            &current,
            a,
            Data::Formula("=B1".into()),
            &CONTEXT,
            true
        ),
        Err(RuleError::Model(ModelError::InvalidFormula))
    ));
    let retained = doc.snapshot()?;
    assert_eq!(retained.version(), current.version());
    assert_eq!(retained.confirmed_result(b), Some(&V::Number(2.)));
    assert_eq!(retained.confirmed_result(c), Some(&V::Number(5.)));
    assert_eq!(table(retained.model(), id)?.value(0, 0), Data::Number(1.));
    let accepted = rules::enter(&doc, &current, a, Data::Number(3.), &CONTEXT, false)?;
    assert_eq!(accepted.confirmed_result(b), None);
    assert_eq!(accepted.confirmed_result(c), None);
    Ok(())
}

#[test]
fn trial_checks_reference_edges_and_rejects_a_changed_spill_shape() -> Result<(), RuleError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let a = cell(id, 0, 0);
    let input = doc.edit(empty.version(), |tx| {
        set_value(tx, a, Data::Number(2.))?;
        set_value(tx, cell(id, 0, 1), Data::Formula("=SEQUENCE(A1)".into()))?;
        rules::insert(
            tx,
            validation(area(id, 0, 0, 1), Kind::Custom, Op::Between, &["=B2>0"]),
        )?;
        rules::insert(
            tx,
            validation(
                area(id, 0, 2, 2),
                Kind::Custom,
                Op::Between,
                &["=$A1048576>0"],
            ),
        )?;
        Ok(())
    })?;
    let current = Calculator::default()
        .calculate(&doc, input.version(), Command::Full, CONTEXT)
        .unwrap()
        .snapshot;
    assert_eq!(
        current.confirmed_result(cell(id, 1, 1)),
        Some(&V::Number(2.))
    );
    assert!(rules::validate(&current, a, &Data::Number(2.), &CONTEXT)?.valid);
    assert!(matches!(
        rules::validate(&current, a, &Data::Number(3.), &CONTEXT),
        Err(RuleError::Model(ModelError::InvalidFormula))
    ));
    assert_eq!(
        rules::validate(&current, cell(id, 1, 2), &Data::Number(1.), &CONTEXT),
        Err(RuleError::Formula("#REF!".into()))
    );
    assert_eq!(
        doc.edit(current.version(), |tx| rules::relocate(
            tx,
            id,
            1,
            area(id, 1, 2, 2)
        ))
        .err(),
        Some(ModelError::InvalidFormula)
    );
    assert_eq!(doc.snapshot()?.version(), current.version());
    Ok(())
}
