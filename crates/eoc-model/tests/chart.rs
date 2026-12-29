use eoc_model::{
    Cell, CellRange, Chart, ChartKind, Equation, Model, ModelError, Object, ObjectId, Relation,
    Series, Table,
};

fn table(values: [[u32; 2]; 2]) -> Object {
    let mut table = Table::new(2, 2).unwrap();
    for (row, pair) in (0..2).zip(values) {
        for (column, value) in (0..2).zip(pair) {
            let cell = Cell {
                text: value.to_string(),
                ..Cell::default()
            };
            table.set(row, column, cell).unwrap();
        }
    }
    Object::Table(table)
}

fn column(table: ObjectId, first_column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column,
        row_count: 2,
        column_count: 1,
    }
}

fn chart(first: CellRange, second: CellRange) -> Object {
    Object::Chart(Chart {
        title: "x+y".into(),
        series: vec![
            Series {
                name: "x".into(),
                kind: ChartKind::Column,
                values: first,
            },
            Series {
                name: "y".into(),
                kind: ChartKind::Line,
                values: second,
            },
        ],
    })
}

#[test]
fn series_keep_their_order_and_share_one_reverse_link_per_chart() -> Result<(), ModelError> {
    let mut model = Model::default();
    let data = table([[2, 12], [3, 18]]);
    let source = model.insert(data.clone())?;
    let alternate = model.insert(table([[5, 7], [6, 8]]))?;
    let (a, b) = (column(source, 0), column(source, 1));
    let first = model.insert(chart(b, a))?;
    let second = model.insert(chart(a, b))?;
    assert_eq!(
        model.object(first)?.relations().collect::<Vec<_>>(),
        [
            Relation::Series {
                index: 0,
                values: b
            },
            Relation::Series {
                index: 1,
                values: a
            },
        ]
    );
    assert_eq!(
        model.dependents(source)?.collect::<Vec<_>>(),
        [first, second]
    );

    let new_b = column(alternate, 1);
    model.replace(first, chart(new_b, a))?;
    assert_eq!(model.object(first)?, &chart(new_b, a));
    assert_eq!(model.object(second)?, &chart(a, b));
    assert_eq!(model.object(source)?, &data);
    assert_eq!(
        model.dependents(source)?.collect::<Vec<_>>(),
        [first, second]
    );
    assert_eq!(model.dependents(alternate)?.collect::<Vec<_>>(), [first]);

    model.replace(first, chart(new_b, column(alternate, 0)))?;
    assert_eq!(model.dependents(source)?.collect::<Vec<_>>(), [second]);
    assert_eq!(model.dependents(alternate)?.collect::<Vec<_>>(), [first]);
    assert_eq!(
        model.remove(source),
        Err(ModelError::ObjectInUse {
            target: source,
            source: second,
        })
    );
    assert_eq!(model.order(), [source, alternate, first, second]);
    assert_eq!(model.object(source)?, &data);
    assert_eq!(model.remove(second)?, chart(a, b));
    assert_eq!(model.dependents(source)?.next(), None);
    assert_eq!(model.remove(source)?, data);
    assert_eq!(model.object(first)?, &chart(new_b, column(alternate, 0)));
    Ok(())
}

#[test]
fn shrinking_or_retyping_a_source_checks_every_series_before_replacement() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let data = table([[1, 10], [2, 20]]);
    let source = model.insert(data.clone())?;
    let (a, b) = (column(source, 0), column(source, 1));
    let id = model.insert(chart(a, b))?;
    for (replacement, error) in [
        (
            Object::Table(Table::new(2, 1).unwrap()),
            ModelError::InvalidRange(b),
        ),
        (
            Object::Table(Table::new(1, 2).unwrap()),
            ModelError::InvalidRange(a),
        ),
        (
            Object::Equation(Equation::Atom("x".into())),
            ModelError::WrongTarget(Relation::Series {
                index: 0,
                values: a,
            }),
        ),
    ] {
        assert_eq!(model.replace(source, replacement), Err(error));
        assert_eq!(model.order(), [source, id]);
        assert_eq!(model.object(source)?, &data);
        assert_eq!(model.object(id)?, &chart(a, b));
        assert_eq!(model.dependents(source)?.collect::<Vec<_>>(), [id]);
    }
    let updated = table([[1, 10], [3, 30]]);
    model.replace(source, updated.clone())?;
    assert_eq!(model.object(source)?, &updated);
    assert_eq!(model.object(id)?, &chart(a, b));
    assert_eq!(model.dependents(source)?.collect::<Vec<_>>(), [id]);
    Ok(())
}

#[test]
fn malformed_second_range_never_attaches_the_first_series() -> Result<(), ModelError> {
    let mut model = Model::default();
    let source = model.insert(table([[1, 2], [3, 4]]))?;
    let alternate = model.insert(table([[5, 6], [7, 8]]))?;
    let (a, b) = (column(source, 0), column(source, 1));
    let id = model.insert(chart(a, b))?;
    for invalid in [
        CellRange { row_count: 0, ..b },
        CellRange {
            column_count: 0,
            ..b
        },
        CellRange { first_row: 1, ..b },
        CellRange {
            first_column: 2,
            ..b
        },
        CellRange {
            first_row: u32::MAX,
            ..b
        },
        CellRange {
            column_count: u32::MAX,
            ..b
        },
    ] {
        let rejected = chart(column(alternate, 0), invalid);
        let error = ModelError::InvalidRange(invalid);
        assert_eq!(model.insert(rejected.clone()), Err(error));
        assert_eq!(model.replace(id, rejected), Err(error));
        assert_eq!(model.object(id)?, &chart(a, b));
        assert_eq!(model.order(), [source, alternate, id]);
        assert_eq!(model.dependents(source)?.collect::<Vec<_>>(), [id]);
        assert_eq!(model.dependents(alternate)?.next(), None);
    }
    Ok(())
}

#[test]
fn a_series_cannot_reference_an_equation_a_deleted_table_or_its_own_chart() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let source = model.insert(table([[1, 2], [3, 4]]))?;
    let a = column(source, 0);
    let formula = model.insert(Object::Equation(Equation::Atom("x".into())))?;
    let invalid = column(formula, 1);
    assert_eq!(
        model.insert(chart(a, invalid)),
        Err(ModelError::WrongTarget(Relation::Series {
            index: 1,
            values: invalid
        }))
    );
    assert_eq!(model.dependents(source)?.next(), None);
    assert_eq!(model.dependents(formula)?.next(), None);
    let removed = model.insert(table([[5, 6], [7, 8]]))?;
    model.remove(removed)?;
    assert_eq!(
        model.insert(chart(a, column(removed, 1))),
        Err(ModelError::MissingObject(removed))
    );
    let id = model.insert(chart(a, a))?;
    assert_eq!(
        model.replace(id, chart(a, column(id, 1))),
        Err(ModelError::SelfReference(id))
    );
    assert_eq!(model.order(), [source, formula, id]);
    assert_eq!(model.object(id)?, &chart(a, a));
    assert_eq!(model.dependents(id)?.next(), None);
    assert_eq!(model.dependents(source)?.collect::<Vec<_>>(), [id]);
    Ok(())
}
