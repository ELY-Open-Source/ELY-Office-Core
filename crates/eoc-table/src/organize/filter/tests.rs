use eoc_model::{FilterCriterion, Object};

use super::*;
use crate::workbook::new_workbook;

const ROWS: u32 = 4_000;

fn criterion(operator: FilterOperator, value: &str) -> FilterCriterion {
    FilterCriterion {
        operator,
        value: value.into(),
    }
}

fn conditions() -> Vec<FilterCondition> {
    use FilterOperator::*;
    let values = |items: &[&str], blank| FilterCondition::Values {
        items: items.iter().map(|&s| s.to_owned()).collect(),
        blank,
    };
    let custom = |first, second, and| FilterCondition::Custom { first, second, and };
    vec![
        values(&["k1", "3", "TRUE"], false),
        values(&["K2", "0", "#n/a"], true),
        custom(criterion(Equal, "k*"), None, false),
        custom(criterion(NotEqual, "K3"), None, false),
        custom(
            criterion(Greater, "2"),
            Some(criterion(LessOrEqual, "5")),
            true,
        ),
        custom(criterion(Less, "1"), Some(criterion(Equal, "K?")), false),
        custom(criterion(NotEqual, ""), None, false),
        custom(criterion(GreaterOrEqual, "inf"), None, false),
    ]
}

#[test]
fn filtered_rows_match_a_test_of_every_cell_and_each_text_is_matched_once() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let before = doc
        .edit(start.version(), |tx| {
            let mut sheet = table(tx.model(), id)?.clone();
            for row in 1..=ROWS {
                // Whole blocks stay empty between the filled ones.
                if row / 128 % 5 == 3 {
                    continue;
                }
                let mixed = match row * 7 % 11 {
                    0 => CellValue::Blank,
                    1 => CellValue::Boolean(row % 2 == 0),
                    2 => CellValue::Error("#N/A".into()),
                    3..6 => CellValue::Number(f64::from(row % 7)),
                    _ => CellValue::Text(format!("K{}", row % 5)),
                };
                sheet.set_value(row, 0, mixed).map_err(error)?;
                let number = CellValue::Number(f64::from(row % 7));
                sheet.set_value(row, 1, number).map_err(error)?;
                let text = CellValue::Text(format!("K{}", row % 13));
                sheet.set_value(row, 2, text).map_err(error)?;
            }
            tx.replace(id, Object::Table(sheet))
        })
        .unwrap();
    let sheet = table(before.model(), id).unwrap();
    for first in conditions() {
        for second in conditions() {
            for (a, b) in [(0, 1), (2, 0)] {
                let criteria: Vec<_> = [(a, &first), (b, &second)]
                    .map(|(column, condition)| FilterColumn {
                        column,
                        condition: condition.clone(),
                    })
                    .into();
                let mut filter = AutoFilter {
                    table_id: None,
                    rows: 0..ROWS + 1,
                    columns: 0..3,
                    criteria,
                    excluded: Vec::new(),
                };
                let mut expected = Vec::new();
                for row in 1..=ROWS {
                    let pass = filter
                        .criteria
                        .iter()
                        .all(|c| accepts(&sheet.value(row, c.column), &c.condition));
                    if !pass {
                        push(&mut expected, row..row + 1);
                    }
                }
                evaluate(&before, id, &mut filter).unwrap();
                assert_eq!(filter.excluded, expected, "{first:?} {second:?}");
            }
        }
    }
    let filter = AutoFilter {
        table_id: None,
        rows: 0..ROWS + 1,
        columns: 0..3,
        criteria: vec![FilterColumn {
            column: 2,
            condition: conditions().remove(0),
        }],
        excluded: Vec::new(),
    };
    let (_, tested) = rows::excluded(&before, id, sheet, &filter).unwrap();
    assert_eq!(tested, 13);
}

#[test]
fn a_filter_finds_a_long_text_and_an_empty_one_means_empty_cells() {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let long = "x".repeat(300);
    let before = doc
        .edit(start.version(), |tx| {
            let mut sheet = table(tx.model(), id)?.clone();
            for (row, text) in ["Flag", "North", "", &long].into_iter().enumerate() {
                let value = CellValue::Text(text.into());
                sheet.set_value(row as u32, 0, value).map_err(error)?;
            }
            tx.replace(id, Object::Table(sheet))
        })
        .unwrap();
    let range = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 5,
        column_count: 1,
    };
    let apply = |base: &Snapshot, condition| {
        let column = FilterColumn {
            column: 0,
            condition,
        };
        apply_filter(&doc, base, range, vec![column])
    };
    let listed = |text: &str| FilterCondition::Values {
        items: vec![text.into()],
        blank: false,
    };
    let after = apply(&before, listed(&long)).unwrap();
    let filter = &table(after.model(), id).unwrap().filters()[0];
    assert_eq!(filter.excluded, [1..3, 4..5]);
    let before = doc.undo(after.version()).unwrap();
    let after = apply(&before, listed("")).unwrap();
    let filter = &table(after.model(), id).unwrap().filters()[0];
    let blank = FilterCondition::Values {
        items: Vec::new(),
        blank: true,
    };
    assert_eq!(filter.criteria[0].condition, blank);
    assert_eq!(filter.excluded, [1..2, 3..4]);
}
