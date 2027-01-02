use std::ops::Range;

use eoc_model::{
    CellRange, Condition, ConditionalRule, ConditionalStyle, Model, Object, ObjectId, RuleSettings,
    ScaleStop, ScaleValue, SheetRule, Table, ValidationKind, ValidationRule,
};

use super::verify;
use crate::odf::sheet::{COLUMNS, ROWS};
use crate::{Error, Result};

fn sheets() -> Result<(ObjectId, ObjectId)> {
    let mut model = Model::default();
    let source = model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
    let target = model.insert(Object::Table(Table::new(ROWS, COLUMNS)?))?;
    Ok((source, target))
}

fn area(table: ObjectId, rows: Range<u32>, columns: Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        row_count: rows.end - rows.start,
        first_column: columns.start,
        column_count: columns.end - columns.start,
    }
}

fn validation(range: CellRange, formula: &str) -> SheetRule {
    SheetRule::validation(
        range,
        ValidationRule {
            kind: ValidationKind::Custom,
            ..Default::default()
        },
        vec![formula.into()],
    )
}

fn expression(range: CellRange, priority: u32, stop_if_true: bool, formula: &str) -> SheetRule {
    SheetRule::conditional(
        range,
        ConditionalRule {
            priority,
            stop_if_true,
            condition: Condition::Expression,
            style: ConditionalStyle {
                fill: Some([12, 34, 56].into()),
                ..Default::default()
            },
        },
        vec![formula.into()],
    )
}

fn scale(range: CellRange, priority: u32) -> SheetRule {
    SheetRule::conditional(
        range,
        ConditionalRule {
            priority,
            stop_if_true: true,
            condition: Condition::ColorScale(vec![
                ScaleStop {
                    value: ScaleValue::Minimum,
                    color: [0, 0, 0].into(),
                },
                ScaleStop {
                    value: ScaleValue::Maximum,
                    color: [255, 255, 255].into(),
                },
            ]),
            style: ConditionalStyle::default(),
        },
        Vec::new(),
    )
}

#[test]
fn repeated_rows_and_columns_can_split_and_rejoin_with_mixed_references() -> Result<()> {
    let (a, b) = sheets()?;
    let whole = [validation(area(a, 1..8, 1..7), "=A2+$A2+B$1+$C$3>0")];
    let split = [
        validation(area(b, 4..8, 2..7), "=B5+$A5+C$1+$C$3>0"),
        validation(area(b, 1..4, 4..7), "=D2+$A2+E$1+$C$3>0"),
        validation(area(b, 4..8, 1..2), "=A5+$A5+B$1+$C$3>0"),
        validation(area(b, 1..4, 1..4), "=A2+$A2+B$1+$C$3>0"),
    ];
    for open in [true, false] {
        assert_eq!(verify(&whole, &split, open), Ok(()));
        assert_eq!(verify(&split, &whole, open), Ok(()));
        for drift in [
            "=B4+$A5+C$1+$C$3>0",
            "=A5+$A5+C$1+$C$3>0",
            "=B5+$B5+C$1+$C$3>0",
            "=B5+$A5+C$2+$C$3>0",
            "=B5+$A5+C$1+$C$4>0",
        ] {
            let mut changed = split.clone();
            changed[0].formulas[0] = drift.into();
            assert_eq!(verify(&whole, &changed, open), Err(Error::Unrepresentable));
            assert_eq!(verify(&changed, &whole, open), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}

#[test]
fn only_open_formula_allows_a_normalized_sheet_qualifier() -> Result<()> {
    let (a, b) = sheets()?;
    let before = [validation(area(a, 0..4, 1..3), "='Sheet1'!A1")];
    let after = [
        validation(area(b, 0..2, 1..3), "=Sheet1!A1"),
        validation(area(b, 2..4, 1..3), "=Sheet1!A3"),
    ];
    assert_eq!(verify(&before, &after, true), Ok(()));
    assert_eq!(verify(&before, &after, false), Err(Error::Unrepresentable));
    let mut wrong = after;
    wrong[1].formulas[0] = "=Sheet2!A3".into();
    assert_eq!(verify(&before, &wrong, true), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn missing_or_duplicated_bands_are_detected_in_either_direction() -> Result<()> {
    let (a, b) = sheets()?;
    let original = [validation(area(a, 1..8, 1..7), "=$A$1>0")];
    let rule = |rows, columns| validation(area(b, rows, columns), "=$A$1>0");
    assert_eq!(verify(&[], &[], true), Ok(()));
    assert_eq!(verify(&original, &[], true), Err(Error::Unrepresentable));
    for changed in [
        [rule(1..4, 1..7), rule(5..8, 1..7)],
        [rule(1..8, 1..4), rule(1..8, 5..7)],
        [rule(1..5, 1..7), rule(4..8, 1..7)],
        [rule(1..8, 1..4), rule(1..8, 3..7)],
        [rule(1..8, 1..7), rule(1..8, 1..7)],
        [rule(1..8, 1..7), rule(8..9, 1..7)],
    ] {
        assert_eq!(
            verify(&original, &changed, true),
            Err(Error::Unrepresentable)
        );
        assert_eq!(
            verify(&changed, &original, true),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn priority_renumbering_must_preserve_the_order_at_every_overlap() -> Result<()> {
    let (a, b) = sheets()?;
    let upper = |id, priority| expression(area(id, 0..6, 0..3), priority, true, "=$A$1>0");
    let lower = |id, priority, col| expression(area(id, 3..8, col..7), priority, true, "=$B$1<2");
    let expected = [upper(a, 2), lower(a, 7, 2)];
    let reordered = [lower(b, 7, 2), upper(b, 2)];
    assert_eq!(verify(&expected, &reordered, false), Ok(()));
    let renumbered = [lower(b, 50, 2), upper(b, 5)];
    assert_eq!(verify(&expected, &renumbered, true), Ok(()));
    assert_eq!(
        verify(&expected, &renumbered, false),
        Err(Error::Unrepresentable)
    );
    let reversed = [upper(b, 8), lower(b, 7, 2)];
    assert_eq!(
        verify(&expected, &reversed, true),
        Err(Error::Unrepresentable)
    );
    let disjoint = [upper(a, 2), lower(a, 7, 3)];
    let swapped = [upper(b, 8), lower(b, 7, 3)];
    assert_eq!(verify(&disjoint, &swapped, true), Ok(()));
    Ok(())
}

#[test]
fn stop_if_true_can_only_change_on_the_last_condition_in_each_open_document_band() -> Result<()> {
    let (a, b) = sheets()?;
    let region = |id| area(id, 1..6, 1..5);
    let lower = |id, stop| expression(area(id, 1..6, 3..5), 6, stop, "=D2<10");
    let expected = [
        validation(region(a), "=B2>1"),
        expression(region(a), 2, false, "=B2>0"),
        lower(a, false),
    ];
    let mut actual = [
        lower(b, true),
        expression(area(b, 1..6, 1..3), 2, true, "=B2>0"),
        expression(area(b, 1..6, 3..5), 2, false, "=D2>0"),
        validation(region(b), "=B2>1"),
    ];
    assert_eq!(verify(&expected, &actual, true), Ok(()));
    assert_eq!(
        verify(&expected, &actual, false),
        Err(Error::Unrepresentable)
    );
    actual[2] = expression(area(b, 1..6, 3..5), 2, true, "=D2>0");
    assert_eq!(
        verify(&expected, &actual, true),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn color_scales_must_retain_one_domain_and_the_original_stops() -> Result<()> {
    let (a, b) = sheets()?;
    let expected = [scale(area(a, 1..8, 1..7), 2)];
    let mut whole = [scale(area(b, 1..8, 1..7), 7)];
    assert_eq!(verify(&expected, &whole, true), Ok(()));
    for split in [
        [scale(area(b, 1..4, 1..7), 1), scale(area(b, 4..8, 1..7), 2)],
        [scale(area(b, 1..8, 1..3), 1), scale(area(b, 1..8, 3..7), 2)],
    ] {
        assert_eq!(verify(&expected, &split, true), Err(Error::Unrepresentable));
        assert_eq!(verify(&split, &expected, true), Err(Error::Unrepresentable));
    }
    let RuleSettings::Conditional(settings) = &mut whole[0].settings else {
        unreachable!()
    };
    let Condition::ColorScale(stops) = &mut settings.condition else {
        unreachable!()
    };
    stops[1].value = ScaleValue::Percentile(90);
    assert_eq!(verify(&expected, &whole, true), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn sparse_full_sheet_keeps_the_single_far_corner_and_does_not_expand_the_interior() -> Result<()> {
    let (a, b) = sheets()?;
    let all = [validation(area(a, 0..ROWS, 0..COLUMNS), "=A1>0")];
    let r = ROWS - 1;
    let c = COLUMNS - 1;
    let parts = [
        validation(area(b, 0..r, 0..c), "=A1>0"),
        validation(area(b, 0..r, c..COLUMNS), "=XFD1>0"),
        validation(area(b, r..ROWS, 0..c), "=A1048576>0"),
        validation(area(b, r..ROWS, c..COLUMNS), "=XFD1048576>0"),
    ];
    assert_eq!(verify(&all, &parts, true), Ok(()));
    assert_eq!(verify(&parts, &all, true), Ok(()));
    assert_eq!(verify(&all, &parts[..3], true), Err(Error::Unrepresentable));
    Ok(())
}
