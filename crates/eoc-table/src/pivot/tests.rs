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
fn a_report_keeps_its_source_while_its_slicer_also_controls_others() {
    use crate::slicers::{connect, insert_for_pivot};
    use eoc_model::CellPoint;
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
            for (row, (key, number)) in (0..).zip([("K", None), ("A", Some(4.)), ("B", Some(5.))]) {
                set_value(tx, at(row, 0), CellValue::Text(key.into()))?;
                let value = number.map_or(CellValue::Text("N".into()), CellValue::Number);
                set_value(tx, at(row, 1), value)?;
            }
            Ok(())
        })
        .unwrap();
    let source = |row_count| CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count,
        column_count: 2,
    };
    let layout = |name: &str, column| {
        let mut layout = PivotLayout::new(name, source(3), at(0, column));
        layout.rows.push(PivotField::new(0));
        let value = PivotMeasure::new(1, PivotFunction::Sum, "Sum");
        layout.values.push(value);
        layout
    };
    let one = create(&doc, &filled, layout("One", 4)).unwrap();
    let two = create(&doc, &one, layout("Two", 8)).unwrap();
    let point = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    let corners = [point(0, 12), point(8, 14)];
    let single = insert_for_pivot(&doc, &two, (id, corners), at(0, 4), "K").unwrap();
    let mut shorter = get(&single, at(0, 4)).unwrap().layout.clone();
    shorter.source = source(2);
    let alone = update_with(&doc, &single, vec![shorter.clone()], None).unwrap();
    let back = doc.undo(alone.version()).unwrap();

    let both = connect(&doc, &back, (id, 0), &[at(0, 4), at(0, 8)]).unwrap();
    let refused = update_with(&doc, &both, vec![shorter], None);
    assert_eq!(
        refused.err(),
        Some(Error::Model(ModelError::InvalidCell(at(0, 4))))
    );
    assert_eq!(doc.snapshot().unwrap().version(), both.version());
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

#[test]
fn groups_of_numbers_have_labels_unless_a_cell_is_empty() {
    use eoc_model::{PivotGroup, PivotReport};
    for (gap, labelled) in [(false, true), (true, false)] {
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
                for row in 1..=3 {
                    if !gap || row != 2 {
                        set_value(tx, at(row, 0), CellValue::Number(f64::from(row * 4)))?;
                    }
                    set_value(tx, at(row, 1), CellValue::Number(1.))?;
                }
                Ok(())
            })
            .unwrap();
        let source = CellRange {
            table: id,
            first_row: 0,
            first_column: 0,
            row_count: 4,
            column_count: 2,
        };
        let mut layout = PivotLayout::new("Pivot", source, at(0, 4));
        layout.rows.push(PivotField::new(0));
        layout.rows[0].group = Some(PivotGroup::numbers(0., 20., 5.).unwrap());
        let value = PivotMeasure::new(1, PivotFunction::Sum, "Sum");
        layout.values.push(value);
        layout.report = Some(PivotReport::default());
        let state = create(&doc, &filled, layout).unwrap();
        let sheet = table(state.model(), id).unwrap();
        assert_eq!(sheet.pivots()[0].layout.rows[0].labelled(), labelled);
        let first = if labelled {
            CellValue::Text("0-4".into())
        } else {
            CellValue::Number(0.)
        };
        assert_eq!(sheet.value(1, 4), first);
    }
}
