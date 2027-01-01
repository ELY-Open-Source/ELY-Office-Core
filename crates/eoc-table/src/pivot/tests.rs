use eoc_model::{CalculatedValue, CellRange, CellValue, PivotField, PivotFunction, PivotMeasure};

use super::*;
use crate::edit::set_value;
use crate::workbook::new_workbook;

#[test]
fn a_further_change_shares_the_edit_and_the_undo_step_or_stops_both() {
    let doc = new_workbook().unwrap();
    let blank = doc.snapshot().unwrap();
    let id = blank.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let filled = doc
        .edit(blank.version(), |tx| {
            set_value(tx, at(0, 0), CellValue::Text("K".into()))?;
            set_value(tx, at(0, 1), CellValue::Text("N".into()))?;
            set_value(tx, at(1, 0), CellValue::Text("A".into()))?;
            set_value(tx, at(1, 1), CellValue::Number(4.))
        })
        .unwrap();
    let source = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 2,
    };
    let mut layout = PivotLayout::new("Pivot", source, at(0, 4));
    layout.rows.push(PivotField::new(0));
    layout
        .values
        .push(PivotMeasure::new(1, PivotFunction::Sum, "N"));
    let start = create(&doc, &filled, layout.clone()).unwrap();
    let shown = |s: &Snapshot, row, column| table(s.model(), id).unwrap().value(row, column);

    let mut counted = layout.clone();
    counted.values[0].function = PivotFunction::Count;
    let refuse: Also<'_> = Box::new(|tx| {
        set_value(tx, at(9, 9), CellValue::Number(1.))?;
        Err(ModelError::ReadOnly)
    });
    let failed = update_with(&doc, &start, vec![counted.clone()], Some(refuse));
    assert!(matches!(failed, Err(Error::Model(ModelError::ReadOnly))));
    assert_eq!(doc.snapshot().unwrap().version(), start.version());

    let note: Also<'_> = Box::new(|tx| {
        // The report already shows its new value here.
        let count = table(tx.model(), id)?.value(1, 5);
        set_value(tx, at(9, 9), count)
    });
    let next = update_with(&doc, &start, vec![counted.clone()], Some(note)).unwrap();
    assert_eq!(shown(&next, 9, 9), CellValue::Number(1.));
    let back = doc.undo(next.version()).unwrap();
    assert_eq!(shown(&back, 9, 9), CellValue::Blank);
    assert_eq!(shown(&back, 1, 5), CellValue::Number(4.));

    // Nothing changes in the report, yet the other change is made.
    let mark: Also<'_> = Box::new(|tx| set_value(tx, at(9, 9), CellValue::Number(2.)));
    let marked = update_with(&doc, &back, vec![layout], Some(mark)).unwrap();
    assert_eq!(shown(&marked, 9, 9), CellValue::Number(2.));
}

#[test]
fn other_filters_keep_records_by_label_where_a_group_has_labels() {
    use eoc_model::{PivotCache, PivotGroup, PivotItem, PivotPeriod, PivotTexts};
    let item = |value: CalculatedValue| PivotItem::try_from(value).unwrap();
    let text = |s: &str| item(CalculatedValue::Text(s.into()));
    // 15 March, 7 April and 30 April 2023.
    let data = [(45_000., "A"), (45_023., "B"), (45_046., "A")];
    let cache = PivotCache::from_fn(vec!["Date".into(), "K".into()], 3, |row, column| {
        Ok::<_, eoc_model::TableError>(match column {
            0 => CalculatedValue::Number(data[row].0),
            _ => CalculatedValue::Text(data[row].1.into()),
        })
    })
    .unwrap();
    let id = new_workbook().unwrap().snapshot().unwrap().model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let source = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 4,
        column_count: 2,
    };
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut month = PivotField::new(0);
    month.group = Some(PivotGroup::Date {
        period: PivotPeriod::Month,
        excel1904: false,
    });
    month.texts = Some(PivotTexts {
        name: Some("Months".into()),
        words: months.map(str::to_owned).to_vec(),
        pattern: "m/d/yyyy".into(),
        days: 1,
        ..PivotTexts::default()
    });
    month.include = Some(vec![text("Apr")]);
    let mut kind = PivotField::new(1);
    kind.include = Some(vec![text("A")]);
    let mut layout = PivotLayout::new("P", source, at(0, 4));
    layout.filters = vec![month.clone(), kind];
    let kept = |skip: fn(&PivotField) -> bool| -> Vec<bool> {
        let keep = Keep::new(&layout, &cache, skip).unwrap();
        (0..3)
            .map(|row| keep.passes(cache.record(row).unwrap()))
            .collect()
    };
    assert_eq!(kept(|_| false), [false, false, true]);
    assert_eq!(
        kept(|field| field.name() == Some("Months")),
        [true, false, true]
    );
    assert_eq!(kept(|field| field.field == 1), [false, true, true]);
    let keys = Keys::new(&month, &cache).unwrap();
    let key = |row| keys.key(&cache.record(row).unwrap()[0]).unwrap();
    assert_eq!([key(0), key(1)], [text("Mar"), text("Apr")]);
}
