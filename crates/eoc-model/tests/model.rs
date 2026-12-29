use std::collections::BTreeSet;

use eoc_model::{
    Cell, Drawing, Equation, Model, ModelError, Object, ObjectId, Relation, Shape, Style, StyleId,
    Table,
};

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: -12700,
        top_emu: 6300,
        width_emu: 914400,
        height_emu: 457200,
        shape,
    })
}

fn connector(start: ObjectId, end: ObjectId) -> Object {
    drawing(Shape::Connector { start, end })
}

fn cell_with_style(id: StyleId) -> Object {
    let mut table = Table::new(2, 2).unwrap();
    table
        .set(
            0,
            1,
            Cell {
                style: Some(id),
                ..Cell::default()
            },
        )
        .unwrap();
    Object::Table(table)
}

#[test]
fn moving_layers_preserves_connector_endpoints_and_attributes() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Ellipse))?;
    let line = model.insert(connector(a, b))?;
    let style = model.insert_style(Style::default())?;
    model.set_style(a, Some(style))?;
    model.move_to(line, 0)?;
    model.move_to(a, 2)?;
    assert_eq!(model.order(), [line, b, a]);
    assert_eq!(model.object(a)?, &drawing(Shape::Rectangle));
    assert_eq!(model.object_style(a)?, Some(style));
    assert_eq!(
        model.object(line)?.relations().collect::<Vec<_>>(),
        [Relation::ConnectorStart(a), Relation::ConnectorEnd(b)]
    );
    assert_eq!(
        model.move_to(b, 3),
        Err(ModelError::InvalidPosition { index: 3, len: 3 })
    );
    assert_eq!(model.order(), [line, b, a]);
    model.replace(a, drawing(Shape::TextBox("x".into())))?;
    assert_eq!(model.object_style(a)?, Some(style));
    assert_eq!(model.object(line)?, &connector(a, b));
    Ok(())
}

#[test]
fn replacing_one_connection_preserves_other_references() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Ellipse))?;
    let c = model.insert(model.object(a)?.clone())?;
    let first = model.insert(connector(a, b))?;
    let second = model.insert(connector(a, b))?;
    assert_ne!(a, c);
    assert_eq!(model.dependents(a)?.collect::<Vec<_>>(), [first, second]);
    model.replace(first, connector(c, b))?;
    assert_eq!(model.dependents(a)?.collect::<Vec<_>>(), [second]);
    assert_eq!(model.dependents(c)?.collect::<Vec<_>>(), [first]);
    assert_eq!(model.object(second)?, &connector(a, b));
    assert_eq!(
        model.remove(a),
        Err(ModelError::ObjectInUse {
            target: a,
            source: second
        })
    );
    model.remove(second)?;
    assert_eq!(model.remove(a)?, drawing(Shape::Rectangle));
    assert_eq!(model.dependents(b)?.collect::<Vec<_>>(), [first]);
    Ok(())
}

#[test]
fn invalid_relinks_and_target_changes_preserve_both_directions() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Ellipse))?;
    let formula = Object::Equation(Equation::Atom("3".into()));
    let x = model.insert(formula.clone())?;
    let line = model.insert(connector(a, b))?;
    assert_eq!(
        model.replace(line, connector(b, line)),
        Err(ModelError::SelfReference(line))
    );
    assert_eq!(
        model.replace(line, connector(b, x)),
        Err(ModelError::WrongTarget(Relation::ConnectorEnd(x)))
    );
    assert_eq!(
        model.replace(a, formula),
        Err(ModelError::WrongTarget(Relation::ConnectorStart(a)))
    );
    assert_eq!(model.object(a)?, &drawing(Shape::Rectangle));
    assert_eq!(model.object(line)?, &connector(a, b));
    for id in [a, b] {
        assert_eq!(model.dependents(id)?.collect::<Vec<_>>(), [line]);
    }
    assert_eq!(model.dependents(x)?.count(), 0);
    Ok(())
}

#[test]
fn object_and_cell_references_protect_styles_until_detached() -> Result<(), ModelError> {
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let shape = model.insert(drawing(Shape::Rectangle))?;
    let table = model.insert(cell_with_style(style))?;
    model.set_style(shape, Some(style))?;
    assert_eq!(
        model.remove_style(style),
        Err(ModelError::StyleInUse(style))
    );
    model.set_style(shape, None)?;
    assert_eq!(
        model.remove_style(style),
        Err(ModelError::StyleInUse(style))
    );
    model.replace(table, Object::Table(Table::new(2, 2).unwrap()))?;
    assert_eq!(model.object_style(shape)?, None);
    model.set_style(shape, Some(style))?;
    assert_eq!(
        model.remove_style(style),
        Err(ModelError::StyleInUse(style))
    );
    model.remove(shape)?;
    model.remove_style(style)?;
    let invalid = ModelError::MissingStyle(style);
    assert_eq!(model.insert(cell_with_style(style)), Err(invalid));
    assert_eq!(model.replace(table, cell_with_style(style)), Err(invalid));
    assert_eq!(model.set_style(table, Some(style)), Err(invalid));
    assert_eq!(
        model.object(table)?,
        &Object::Table(Table::new(2, 2).unwrap())
    );
    assert_eq!(model.order(), [table]);
    Ok(())
}

#[test]
fn removed_and_foreign_handles_are_never_resolved() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut other = Model::default();
    let foreign = other.insert(drawing(Shape::Rectangle))?;
    let foreign_style = other.insert_style(Style::default())?;
    let removed = model.insert(drawing(Shape::Rectangle))?;
    let old = model.remove(removed)?;
    let active = model.insert(old)?;
    let local = model.insert_style(Style::default())?;
    model.set_style(active, Some(local))?;
    for id in [removed, foreign] {
        assert_ne!(id, active);
        let error = ModelError::MissingObject(id);
        assert_eq!(model.object(id), Err(error));
        assert_eq!(model.remove(id), Err(error));
        assert_eq!(model.replace(id, drawing(Shape::Ellipse)), Err(error));
        assert_eq!(model.set_style(id, None), Err(error));
        assert_eq!(model.move_to(id, 0), Err(error));
        assert_eq!(model.insert(connector(active, id)), Err(error));
        assert!(matches!(model.dependents(id), Err(e) if e == error));
    }
    assert_eq!(
        model.set_style(active, Some(foreign_style)),
        Err(ModelError::MissingStyle(foreign_style))
    );
    assert_eq!(model.object_style(active)?, Some(local));
    assert_eq!(model.object(active)?, &drawing(Shape::Rectangle));
    assert_eq!(model.dependents(active)?.count(), 0);
    assert_eq!(model.order(), [active]);
    Ok(())
}

#[test]
fn changing_an_equation_leaf_preserves_the_tree_and_id() -> Result<(), ModelError> {
    let mut model = Model::default();
    let fraction = |exponent: &str| Equation::Fraction {
        numerator: Box::new(Equation::Row(vec![
            Equation::Atom("a".to_owned()),
            Equation::Atom("+".to_owned()),
            Equation::Atom("b".to_owned()),
        ])),
        denominator: Box::new(Equation::Power {
            base: Box::new(Equation::Atom("x".to_owned())),
            exponent: Box::new(Equation::Atom(exponent.to_owned())),
        }),
    };
    let id = model.insert(Object::Equation(fraction("2")))?;
    let mut changed = model.object(id)?.clone();
    let Object::Equation(Equation::Fraction { denominator, .. }) = &mut changed else {
        unreachable!()
    };
    let Equation::Power { exponent, .. } = denominator.as_mut() else {
        unreachable!()
    };
    **exponent = Equation::Atom("3".to_owned());
    assert_eq!(model.object(id)?, &Object::Equation(fraction("2")));
    model.replace(id, changed)?;
    assert_eq!(model.order(), [id]);
    assert_eq!(model.object(id)?, &Object::Equation(fraction("3")));
    Ok(())
}

#[test]
fn parallel_models_allocate_disjoint_ids() {
    let threads: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                let mut model = Model::default();
                for _ in 0..512 {
                    model.insert(drawing(Shape::Ellipse)).unwrap();
                }
                model.order().to_vec()
            })
        })
        .collect();
    let ids: BTreeSet<_> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(ids.len(), 8 * 512);
}
