use eoc_model::{Document, Equation, MathOperator, Model, ModelError, Object};

fn atom(s: &str) -> Equation {
    Equation::Atom(s.into())
}

fn equation() -> Equation {
    let bounds = Equation::Nary {
        operator: MathOperator::Integral,
        lower: None,
        upper: Some(Box::new(atom("1"))),
        body: Box::new(Equation::Radical {
            degree: None,
            radicand: Box::new(Equation::Scripts {
                base: Box::new(atom("x")),
                subscript: Box::new(atom("i")),
                superscript: Box::new(atom("2")),
            }),
        }),
    };
    Equation::Delimiter {
        open: "(".into(),
        close: ")".into(),
        body: Box::new(Equation::Matrix(vec![
            vec![atom("0"), atom("1")],
            vec![atom("1"), bounds],
        ])),
    }
}

#[test]
fn nested_edits_address_present_operands_only_and_publish_with_the_document_history()
-> Result<(), ModelError> {
    let tree = equation();
    let mut model = Model::default();
    let id = model.insert(Object::Equation(tree.clone()))?;
    let document = Document::new(model)?;
    let start = document.snapshot()?;
    let power = [0, 3, 1, 0, 2];
    assert_eq!(tree.at(&power)?, &atom("2"));
    let next = document.edit(start.version(), |tx| {
        tx.replace_equation_part(id, &power, atom("3"))
    })?;
    let Object::Equation(after) = next.model().object(id)? else {
        panic!()
    };
    assert_eq!(after.at(&power)?, &atom("3"));
    assert_eq!(after.at(&[0, 3, 0])?, &atom("1"));
    assert_eq!(after.at(&[0, 3, 1, 0, 1])?, &atom("i"));
    assert_eq!(tree.at(&power)?, &atom("2"));
    assert_eq!(after.at(&[0, 4]), Err(ModelError::InvalidLocation));
    let undone = document.undo(next.version())?;
    assert_eq!(undone.model().object(id)?, &Object::Equation(tree));
    assert_eq!(
        document.redo(undone.version())?.model().object(id)?,
        next.model().object(id)?
    );
    Ok(())
}

#[test]
fn invalid_paths_ragged_rows_and_too_deep_subtrees_leave_other_edits_unpublished()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let id = m.insert(Object::Equation(equation()))?;
    let doc = Document::new(m)?;
    let original = doc.snapshot()?;
    let mut deep = atom("x");
    for _ in 1..64 {
        deep = Equation::Row(vec![deep]);
    }
    deep.validate()?;
    for (path, replacement, error) in [
        (vec![0, 0, 0], atom("1"), ModelError::InvalidLocation),
        (
            vec![0],
            Equation::Matrix(vec![vec![atom("1")], vec![]]),
            ModelError::InvalidEquation,
        ),
        (vec![0, 2], deep, ModelError::ResourceLimit),
    ] {
        let result = doc.edit(original.version(), |tx| {
            tx.replace_equation_part(id, &[0, 1], atom("7"))?;
            tx.replace_equation_part(id, &path, replacement)
        });
        assert_eq!(result.err(), Some(error));
        assert_eq!(doc.snapshot()?.version(), original.version());
        assert_eq!(
            doc.snapshot()?.model().object(id)?,
            original.model().object(id)?
        );
    }
    assert_eq!(
        doc.undo(original.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn each_read_path_edits_exactly_that_leaf() -> Result<(), ModelError> {
    let tree = Equation::Row(vec![
        Equation::Radical {
            degree: Some(Box::new(atom("3"))),
            radicand: Box::new(atom("x")),
        },
        Equation::Power {
            base: Box::new(atom("2")),
            exponent: Box::new(atom("n")),
        },
        Equation::Subscript {
            base: Box::new(atom("x")),
            subscript: Box::new(atom("0")),
        },
        Equation::Fraction {
            numerator: Box::new(atom("1")),
            denominator: Box::new(atom("2")),
        },
        Equation::Nary {
            operator: MathOperator::Sum,
            lower: Some(Box::new(atom("0"))),
            upper: None,
            body: Box::new(atom("x")),
        },
    ]);
    let mut model = Model::default();
    let id = model.insert(Object::Equation(tree.clone()))?;
    let doc = Document::new(model)?;
    for (index, item) in tree.children().enumerate() {
        for (slot, _) in item.children().enumerate() {
            let next = doc.edit(doc.snapshot()?.version(), |tx| {
                tx.replace_equation_part(id, &[index, slot], atom("9"))
            })?;
            let Object::Equation(edited) = next.model().object(id)? else {
                panic!()
            };
            assert_eq!(edited.at(&[index, slot])?, &atom("9"));
            assert_eq!(edited.at(&[index, slot ^ 1])?, tree.at(&[index, slot ^ 1])?);
            doc.undo(next.version())?;
        }
    }
    Ok(())
}
