use eoc_model::{
    CalculatedValue, Capability, Cell, CellAddress, CellRange, Chart, ChartKind, DiagnosticKind,
    Document, EditTarget, Location, Model, ModelError, Object, ObjectId, Series, SeriesData,
    Snapshot, Table,
};

fn workbook(
    cached: bool,
    restriction: Option<DiagnosticKind>,
) -> Result<(Document, ObjectId, CellAddress), ModelError> {
    let mut grid = Table::new(3, 2).unwrap();
    for (row, column, text) in [
        (0, 1, "EOC"),
        (1, 0, "1"),
        (2, 0, "2"),
        (1, 1, "3"),
        (2, 1, "4"),
    ] {
        if cached || (row, column) != (2, 1) {
            grid.set(
                row,
                column,
                Cell {
                    text: text.into(),
                    ..Default::default()
                },
            )
            .unwrap();
        }
    }
    let mut model = Model::default();
    let table = model.insert(Object::Table(grid))?;
    let range = |first_row, first_column, row_count| CellRange {
        table,
        first_row,
        first_column,
        row_count,
        column_count: 1,
    };
    let formula = CellAddress {
        table,
        row: 2,
        column: 1,
    };
    model.record_formula_cache(
        range(2, 1, 1),
        cached.then_some(CalculatedValue::Number(4.)),
    )?;
    if let Some(kind) = restriction {
        model.report(kind, Location::Cells(range(0, 1, 1)))?;
    }
    let mut series = Series::new(String::new(), ChartKind::Column, range(1, 1, 2));
    series.categories = Some(range(1, 0, 2));
    series.name_cell = Some(CellAddress { row: 0, ..formula });
    let id = model.insert(Object::Chart(Chart::new("形式".into(), vec![series])))?;
    Ok((Document::new(model)?, id, formula))
}

fn confirm(
    doc: &Document,
    base: &Snapshot,
    formula: CellAddress,
    value: f64,
) -> Result<Snapshot, ModelError> {
    doc.publish_calculation(
        doc.begin_calculation(base.version())?,
        [(formula, CalculatedValue::Number(value))],
    )
}

fn renamed(base: &Snapshot, id: ObjectId) -> Result<Object, ModelError> {
    let Object::Chart(mut chart) = base.model().object(id)?.clone() else {
        return Err(ModelError::InvalidChart);
    };
    chart.title = "形势".into();
    Ok(Object::Chart(chart))
}

#[test]
fn a_formula_point_leaves_other_inputs_and_the_chart_editable() -> Result<(), ModelError> {
    let (doc, id, formula) = workbook(true, None)?;
    let first = confirm(&doc, &doc.snapshot()?, formula, 4.)?;
    let original = first.chart_data(id)?;
    assert_eq!(
        first.model().cell_capability(formula)?,
        Capability::Preserve
    );
    assert_eq!(first.model().capability(id)?, Capability::Editable);
    let mut current = first.clone();
    for (row, column, value, result) in [(1, 0, "5", 4.), (0, 1, "形式", 4.), (1, 1, "7", 8.)] {
        let cell = CellAddress {
            row,
            column,
            ..formula
        };
        assert_eq!(current.model().cell_capability(cell)?, Capability::Editable);
        let target = EditTarget::Cell(cell);
        let end = target.text(current.model())?.len();
        let changed = doc.edit(current.version(), |tx| {
            tx.replace_utf8(target, &[(0..end, value)])
        })?;
        assert_eq!(changed.changes().cells, eoc_model::CellSet::from([cell]));
        assert!(changed.changes().invalidated.contains(&id));
        assert_eq!(
            changed.chart_data(id),
            Err(ModelError::UnconfirmedCell(formula))
        );
        current = confirm(&doc, &changed, formula, result)?;
        assert!(current.changes().invalidated.contains(&id));
    }
    let data = current.chart_data(id)?;
    assert_eq!(
        data.series,
        [SeriesData {
            name: "形式".into(),
            categories: Some(vec![Some("5".into()), Some("2".into())]),
            values: vec![Some(7.), Some(8.)],
            outer: Vec::new(),
            category_numbers: None,
            value_format: None,
            category_format: None,
            hidden: Vec::new(),
            errors: Vec::new(),
        }]
    );
    let title = renamed(&current, id)?;
    let edited = doc.edit(current.version(), |tx| {
        tx.replace(id, title.clone())?;
        tx.duplicate(id).map(drop)
    })?;
    let copy = *edited.changes().inserted.first().unwrap();
    assert_eq!(edited.model().copy_source(copy), Some(id));
    for chart in [id, copy] {
        assert_eq!(edited.model().object(chart)?, &title);
        assert_eq!(edited.chart_data(chart)?.series, data.series);
    }
    assert_eq!(first.chart_data(id)?, original);
    Ok(())
}

#[test]
fn neither_typing_nor_a_merge_can_replace_an_uncached_formula() -> Result<(), ModelError> {
    let (doc, id, formula) = workbook(false, None)?;
    let base = confirm(&doc, &doc.snapshot()?, formula, 4.)?;
    let data = base.chart_data(id)?;
    let Object::Table(mut grid) = base.model().object(formula.table)?.clone() else {
        return Err(ModelError::InvalidCell(formula));
    };
    grid.set(
        2,
        0,
        Cell {
            text: "2".into(),
            column_span: 2,
            ..Default::default()
        },
    )
    .unwrap();
    for attempt in [
        doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Cell(formula), &[(0..0, "7")])
        }),
        doc.edit(base.version(), |tx| {
            tx.replace(id, renamed(&base, id)?)?;
            tx.replace(formula.table, Object::Table(grid))
        }),
    ] {
        assert_eq!(
            attempt.err(),
            Some(ModelError::Restricted {
                object: Some(formula.table),
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
            })
        );
    }
    let after = doc.snapshot()?;
    assert_eq!(after.version(), base.version());
    assert_eq!(after.chart_data(id)?, data);
    assert_eq!(after.model().object(id)?, base.model().object(id)?);
    assert!(!doc.can_undo(after.version())?);
    Ok(())
}

#[test]
fn a_separate_restriction_on_the_series_name_still_protects_the_chart() -> Result<(), ModelError> {
    for (reason, level) in [
        (DiagnosticKind::ProtectedRegion, Capability::ReadOnly),
        (DiagnosticKind::UnsupportedObject, Capability::Preserve),
    ] {
        let (doc, id, formula) = workbook(true, Some(reason))?;
        let base = doc.snapshot()?;
        assert_eq!(base.model().capability(id)?, level);
        let category = EditTarget::Cell(CellAddress {
            row: 1,
            column: 0,
            ..formula
        });
        let refused = Some(ModelError::Restricted {
            object: Some(formula.table),
            level,
            reason,
        });
        for attempt in [
            doc.edit(base.version(), |tx| tx.replace(id, renamed(&base, id)?)),
            doc.edit(base.version(), |tx| tx.duplicate(id).map(drop)),
            doc.edit(base.version(), |tx| {
                tx.replace_utf8(category, &[(0..1, "5")])
            }),
        ] {
            assert_eq!(attempt.err(), refused);
        }
        let after = doc.snapshot()?;
        assert_eq!(after.version(), base.version());
        assert_eq!(after.model().order(), base.model().order());
        assert_eq!(after.result(formula), None);
        assert_eq!(category.text(after.model())?, "1");
        assert!(!doc.is_modified()?);
        assert!(!doc.can_undo(base.version())?);
        let calculated = confirm(&doc, &base, formula, 4.);
        if reason == DiagnosticKind::ProtectedRegion {
            // A result is no edit. The locked name still keeps the chart from one.
            let calculated = calculated?;
            assert!(calculated.result(formula).is_some());
            let rename = doc.edit(calculated.version(), |tx| {
                tx.replace(id, renamed(&calculated, id)?)
            });
            assert_eq!(rename.err(), refused);
        } else {
            assert_eq!(calculated.err(), refused);
            assert_eq!(doc.snapshot()?.version(), base.version());
        }
    }
    Ok(())
}
