use eoc_model::{
    CalculatedValue, Cell, CellAddress, CellRange, CellValue, Chart, ChartKind, Document,
    ErrorAmount, ErrorBars, ErrorSides, ErrorSource, Model, ModelError, Object, ObjectId, Scalar,
    Series, SeriesData, Table, Trendline,
};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn range(table: ObjectId, first_column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column,
        row_count: 3,
        column_count: 1,
    }
}

fn grid(values: &[(u32, u32, &str)]) -> Object {
    let mut table = Table::new(4, 5).unwrap();
    for &(row, col, text) in values {
        table
            .set(
                row,
                col,
                Cell {
                    text: text.into(),
                    ..Cell::default()
                },
            )
            .unwrap();
    }
    Object::Table(table)
}

fn bound(data: ObjectId, labels: ObjectId) -> Chart {
    let mut item = Series::new("0".into(), ChartKind::Column, range(data, 1));
    item.categories = Some(range(labels, 0));
    item.name_cell = Some(cell(labels, 0, 0));
    Chart::new("季度营收趋势".into(), vec![item])
}

#[test]
fn cached_text_and_points_are_for_exactly_one_version_including_undo_and_redo()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let data = m.insert(grid(&[(1, 1, "1"), (3, 1, "-7.2e2")]))?;
    let labels = m.insert(grid(&[(0, 0, "A"), (1, 0, "1"), (2, 0, "2")]))?;
    let id = m.insert(Object::Chart(bound(data, labels)))?;
    let doc = Document::new(m)?;
    let initial = doc.snapshot()?;
    let data_before = initial.chart_data(id)?;
    assert_eq!(data_before.version, initial.version());
    assert_eq!(
        data_before.series,
        [SeriesData {
            name: "A".into(),
            values: vec![Some(1.), None, Some(-720.)],
            categories: Some(vec![Some("1".into()), Some("2".into()), None]),
            outer: Vec::new(),
            category_numbers: None,
            value_format: None,
            category_format: None,
            hidden: Vec::new(),
            errors: Vec::new(),
        }]
    );
    let change = doc.edit(initial.version(), |tx| {
        tx.replace(labels, grid(&[(0, 0, "B"), (1, 0, "1"), (2, 0, "2")]))
    })?;
    assert!(change.changes().invalidated.contains(&id));
    assert_eq!(change.chart_data(id)?.series[0].name, "B");
    let next = doc.edit(change.version(), |tx| {
        tx.replace(labels, grid(&[(0, 0, "B"), (2, 0, "3")]))
    })?;
    assert!(next.changes().invalidated.contains(&id));
    assert_eq!(
        next.chart_data(id)?.series[0].categories,
        Some(vec![None, Some("3".into()), None])
    );
    let last = doc.edit(next.version(), |tx| tx.replace(data, grid(&[(2, 1, "0")])))?;
    assert_eq!(
        last.chart_data(id)?.series[0].values,
        [None, Some(0.), None]
    );
    assert_eq!(initial.chart_data(id)?, data_before);
    let undone = doc.undo(last.version())?;
    assert_eq!(undone.chart_data(id)?.series, next.chart_data(id)?.series);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.chart_data(id)?.series, last.chart_data(id)?.series);
    assert_eq!(redone.chart_data(id)?.version, redone.version());
    assert_ne!(redone.version(), last.version());
    Ok(())
}

#[test]
fn calculated_values_expire_even_when_an_input_outside_the_chart_was_edited()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let source = m.insert(grid(&[(1, 1, "=D1+1"), (0, 3, "3")]))?;
    let addr = cell(source, 1, 1);
    let id = m.insert(Object::Chart(bound(source, source)))?;
    let doc = Document::new(m)?;
    let base = doc.snapshot()?;
    assert_eq!(base.chart_data(id), Err(ModelError::UnconfirmedCell(addr)));
    let updates = [(addr, CalculatedValue::Number(4.))];
    let a = doc.publish_calculation(doc.begin_calculation(base.version())?, updates.clone())?;
    assert_eq!(a.chart_data(id)?.series[0].values, [Some(4.), None, None]);
    let b = doc.edit(a.version(), |tx| {
        tx.replace(source, grid(&[(1, 1, "=D1+1"), (0, 3, "3.0")]))
    })?;
    assert!(b.changes().invalidated.contains(&id));
    assert_eq!(b.result(addr), Some(&CalculatedValue::Number(4.)));
    assert_eq!(b.chart_data(id), Err(ModelError::UnconfirmedCell(addr)));
    let c = doc.publish_calculation(doc.begin_calculation(b.version())?, updates)?;
    assert!(c.changes().invalidated.contains(&id));
    assert_eq!(c.chart_data(id)?.series, a.chart_data(id)?.series);
    let d = doc.publish_calculation(
        doc.begin_calculation(c.version())?,
        [(addr, CalculatedValue::Error("#N/A".into()))],
    )?;
    // Excel leaves this error out like a blank cell.
    assert_eq!(d.chart_data(id)?.series[0].values, [None, None, None]);
    assert_eq!(a.chart_data(id)?.series[0].values[0], Some(4.));
    Ok(())
}

#[test]
fn cached_or_empty_formula_outputs_feed_charts_only_after_confirmation() -> Result<(), ModelError> {
    use eoc_model::{DiagnosticKind, Location};
    for cache in [None, Some(CalculatedValue::Number(2.))] {
        for restricted in [false, true] {
            let mut model = Model::default();
            let data = model.insert(grid(&[(1, 1, "2")]))?;
            let at = cell(data, 1, 1);
            let area = CellRange {
                row_count: 1,
                ..range(data, 1)
            };
            model.record_formula_cache(area, cache.clone())?;
            if restricted {
                model.report(DiagnosticKind::ProtectedRegion, Location::Cells(area))?;
            }
            let chart = model.insert(Object::Chart(bound(data, data)))?;
            let doc = Document::new(model)?;
            let base = doc.snapshot()?;
            assert_eq!(base.chart_data(chart), Err(ModelError::UnconfirmedCell(at)));
            // The lock of a sheet keeps neither the formula nor the chart from a new result.
            let calculated = doc.publish_calculation(
                doc.begin_calculation(base.version())?,
                [(at, CalculatedValue::Number(3.))],
            )?;
            assert!(calculated.changes().invalidated.contains(&chart));
            assert_eq!(
                calculated.chart_data(chart)?.series[0].values,
                [Some(3.), None, None]
            );
            assert!(matches!(
                doc.edit(calculated.version(), |tx| tx
                    .replace(data, grid(&[(1, 1, "4")]))),
                Err(ModelError::Restricted { .. })
            ));
        }
    }
    Ok(())
}

#[test]
fn one_invalid_pair_does_not_leave_earlier_bindings_or_change_history() -> Result<(), ModelError> {
    let mut m = Model::default();
    let a = m.insert(grid(&[]))?;
    let b = m.insert(grid(&[]))?;
    let id = m.insert(Object::Chart(bound(a, a)))?;
    let doc = Document::new(m)?;
    let start = doc.snapshot()?;
    let mut invalid = bound(b, b);
    // Two columns with other rows than the values are neither levels nor one line of names.
    let bad_range = CellRange {
        row_count: 2,
        column_count: 2,
        ..range(a, 0)
    };
    invalid.series[0].categories = Some(bad_range);
    assert_eq!(
        doc.edit(start.version(), |tx| tx.replace(id, Object::Chart(invalid)))
            .err(),
        Some(ModelError::InvalidRange(bad_range))
    );
    for bad in [Trendline::MovingAverage(1), Trendline::Polynomial(7)] {
        let mut changed = bound(b, a);
        changed.series[0].trendline = Some(bad);
        assert_eq!(
            doc.edit(start.version(), |tx| tx.replace(id, Object::Chart(changed)))
                .err(),
            Some(ModelError::InvalidChart)
        );
    }
    let same = doc.snapshot()?;
    assert_eq!(same.version(), start.version());
    assert_eq!(same.model().dependents(b)?.count(), 0);
    let next = doc.edit(same.version(), |tx| {
        tx.replace(id, Object::Chart(bound(b, b)))
    })?;
    assert_eq!(next.model().dependents(a)?.count(), 0);
    assert_eq!(next.model().dependents(b)?.collect::<Vec<_>>(), [id]);
    let outside = doc.edit(next.version(), |tx| tx.replace(a, grid(&[(1, 1, "1")])))?;
    assert!(!outside.changes().invalidated.contains(&id));
    Ok(())
}

#[test]
fn scatter_x_and_y_use_finite_numbers_and_horizontal_ranges_in_source_order()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let grid_id = m.insert(grid(&[(0, 0, "9"), (0, 2, "-2"), (1, 1, "4")]))?;
    let mut series = Series::new("基础系列".into(), ChartKind::Scatter, range(grid_id, 1));
    series.categories = Some(CellRange {
        table: grid_id,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 3,
    });
    let chart = m.insert(Object::Chart(Chart::new(String::new(), vec![series])))?;
    let doc = Document::new(m)?;
    let data = doc.snapshot()?.chart_data(chart)?;
    assert_eq!(
        data.series[0].categories,
        Some(vec![Some("9".into()), None, Some("-2".into())])
    );
    assert_eq!(
        data.series[0].category_numbers,
        Some(vec![Some(9.), None, Some(-2.)])
    );
    // What is no number is a text. It counts the points as a place, and is zero as a value.
    for (r, c, value) in [(0, 0, "NaN"), (0, 2, "1e9999"), (1, 1, "#REF!")] {
        let snapshot = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.replace(grid_id, grid(&[(r, c, value)]))
        })?;
        let data = snapshot.chart_data(chart)?;
        let [series] = &data.series[..] else {
            unreachable!()
        };
        assert_eq!(series.category_numbers.is_none(), r == 0);
        let text = (r == 1).then_some(0.);
        assert_eq!(series.values, [text, None, None]);
    }
    Ok(())
}

#[test]
fn large_sparse_sources_fail_before_allocating_and_empty_charts_remain_editable()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let table = m.insert(Object::Table(Table::new(u32::MAX, 1).unwrap()))?;
    let id = m.insert(Object::Chart(Chart::new(String::new(), vec![])))?;
    let doc = Document::new(m)?;
    let base = doc.snapshot()?;
    assert_eq!(base.chart_data(id), Err(ModelError::InvalidChart));
    let points = CellRange {
        first_row: 0,
        row_count: u32::MAX,
        ..range(table, 0)
    };
    let series = Series::new(String::new(), ChartKind::Line, points);
    let full = doc.edit(base.version(), |tx| {
        tx.replace(id, Object::Chart(Chart::new(String::new(), vec![series])))
    })?;
    assert_eq!(full.chart_data(id), Err(ModelError::ResourceLimit));
    Ok(())
}

#[test]
fn amounts_of_error_bars_come_from_shown_cells_and_lists() -> Result<(), ModelError> {
    let mut m = Model::default();
    let values = m.insert(grid(&[(1, 1, "4"), (2, 1, "5"), (3, 1, "6")]))?;
    let source = [
        (1, 1, "2"),
        (3, 1, "text"),
        (1, 2, "7"),
        (2, 2, "-8"),
        (3, 2, "9"),
    ];
    let Object::Table(mut cells) = grid(&source) else {
        unreachable!()
    };
    let amounts = m.insert(Object::Table(cells.clone()))?;
    let bars = |plus, minus| ErrorBars {
        across: false,
        sides: ErrorSides::Both,
        amount: ErrorAmount::Own { plus, minus },
        capped: true,
        line: None,
    };
    let chart = |bars| {
        let mut chart = bound(values, values);
        chart.series[0].look.errors = vec![bars];
        Object::Chart(chart)
    };
    let from = |column| Some(ErrorSource::Cells(range(amounts, column)));
    let id = m.insert(chart(bars(from(1), from(2))))?;
    let doc = Document::new(m)?;
    let base = doc.snapshot()?;
    let read = |state: &eoc_model::Snapshot| -> Result<_, ModelError> {
        Ok(state.chart_data(id)?.series[0].errors.clone())
    };
    // Excel draws nothing for a blank cell and takes a text as zero.
    let all = [
        vec![Some(2.), None, Some(0.)],
        vec![Some(7.), Some(-8.), Some(9.)],
    ];
    assert_eq!(read(&base)?, [all]);

    // A hidden row leaves no place among the amounts.
    cells.grid_mut().rows.set_hidden(2..3, true).unwrap();
    let hidden = doc.edit(base.version(), |tx| {
        tx.replace(amounts, Object::Table(cells.clone()))
    })?;
    assert!(hidden.changes().invalidated.contains(&id));
    assert_eq!(
        read(&hidden)?,
        [[vec![Some(2.), Some(0.)], vec![Some(7.), Some(9.)]]]
    );

    let list = Some(ErrorSource::List(vec![Some(Scalar::new(3.)?), None]));
    let listed = doc.edit(hidden.version(), |tx| {
        tx.replace(id, chart(bars(list, None)))
    })?;
    assert_eq!(read(&listed)?, [[vec![Some(3.), None], vec![]]]);

    let outside = CellRange {
        first_row: 2,
        ..range(amounts, 1)
    };
    let wide = CellRange {
        column_count: 2,
        ..range(amounts, 1)
    };
    for (bad, error) in [
        (outside, ModelError::InvalidRange(outside)),
        (wide, ModelError::InvalidChart),
    ] {
        let bad = chart(bars(Some(ErrorSource::Cells(bad)), None));
        let refused = doc.edit(listed.version(), |tx| tx.replace(id, bad));
        assert_eq!(refused.err(), Some(error));
    }
    Ok(())
}

/// Excel 16.0.20625 for five cells of a column and of a line, as values, places and names.
#[test]
fn texts_truth_values_and_errors_are_plotted_as_in_excel() -> Result<(), ModelError> {
    use CellValue::{Boolean, Error, Number, Text};
    let both = |value: CellValue, kind: ChartKind| -> Result<[SeriesData; 2], ModelError> {
        let mut table = Table::new(3, 2).unwrap();
        for (row, number) in [(0, 2.), (2, 8.)] {
            for column in 0..2 {
                table.set_value(row, column, Number(number)).unwrap();
            }
        }
        let stored = match value {
            Boolean(on) => Cell {
                text: if on { "1" } else { "0" }.into(),
                ..Cell::default()
            },
            _ => Cell {
                text: match &value {
                    Text(text) | Error(text) => text.clone(),
                    _ => String::new(),
                },
                ..Cell::default()
            },
        };
        for column in 0..2 {
            table
                .set_typed(1, column, stored.clone(), value.clone())
                .unwrap();
        }
        let mut m = Model::default();
        let data = m.insert(Object::Table(table))?;
        let area = |first_column| CellRange {
            table: data,
            first_row: 0,
            first_column,
            row_count: 3,
            column_count: 1,
        };
        let mut series = Series::new(String::new(), kind, area(1));
        series.categories = Some(area(0));
        series.name_cell = Some(cell(data, 1, 0));
        let chart = Chart::new(String::new(), vec![series]);
        let id = m.insert(Object::Chart(chart.clone()))?;
        let state = Document::new(m)?.snapshot()?;
        let (own, above) = (state.chart_data(id)?, state.chart_points(&chart)?);
        Ok([own, above].map(|mut data| data.series.remove(0)))
    };
    // Only the table of a chart that is an object holds its numbers as text.
    let [own, above] = both(Text("99".into()), ChartKind::Scatter)?;
    assert_eq!((own.values[1], above.values[1]), (Some(99.), Some(0.)));
    assert_eq!(
        own.category_numbers,
        Some(vec![Some(2.), Some(99.), Some(8.)])
    );
    assert_eq!(above.category_numbers, None);
    let read = |value, kind| -> Result<SeriesData, ModelError> {
        let [own, above] = both(value, kind)?;
        assert_eq!(own, above);
        Ok(above)
    };
    for (value, shown, plotted, place) in [
        (Text("text".into()), "text", Some(0.), None),
        (Boolean(true), "TRUE", Some(1.), Some(Some(1.))),
        (Boolean(false), "FALSE", Some(0.), Some(Some(0.))),
        (Error("#N/A".into()), "#N/A", None, Some(None)),
        (Error("#DIV/0!".into()), "#DIV/0!", Some(0.), Some(Some(0.))),
    ] {
        let column = read(value.clone(), ChartKind::Column)?;
        assert_eq!(column.values, [Some(2.), plotted, Some(8.)], "{value:?}");
        assert_eq!(column.name, shown);
        assert_eq!(column.categories.unwrap()[1].as_deref(), Some(shown));
        let numbers = matches!(value, Error(_)).then(|| vec![Some(2.), None, Some(8.)]);
        assert_eq!(column.category_numbers, numbers, "{value:?}");
        let scatter = read(value.clone(), ChartKind::Scatter)?;
        let places = place.map(|place| vec![Some(2.), place, Some(8.)]);
        assert_eq!(scatter.category_numbers, places, "{value:?}");
    }
    Ok(())
}
