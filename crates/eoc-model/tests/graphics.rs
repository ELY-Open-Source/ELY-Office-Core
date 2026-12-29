use eoc_model::{
    ColorStop, Document, Drawing, DrawingStyle, Fill, Model, ModelError, Object, Segment, Shape,
    VectorPath,
};
use std::collections::BTreeSet;

fn drawing(shape: Shape) -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 90_000,
        height_emu: 60_000,
        shape,
    }
}

#[test]
fn shape_edit_is_undoable_and_invalidates_all_owning_groups_and_connectors()
-> Result<(), ModelError> {
    let mut m = Model::default();
    let a = m.insert(Object::Drawing(drawing(Shape::Rectangle)))?;
    let b = m.insert(Object::Drawing(drawing(Shape::Ellipse)))?;
    let group = m.insert(Object::Drawing(drawing(Shape::Group(vec![a, b]))))?;
    let outer = m.insert(Object::Drawing(drawing(Shape::Group(vec![group]))))?;
    let edge = m.insert(Object::Drawing(drawing(Shape::Connector {
        start: a,
        end: b,
    })))?;
    let doc = Document::new(m)?;
    let first = doc.snapshot()?;
    let style = DrawingStyle {
        angle: 30 * 60_000,
        fill: Some(Fill::Solid([3, 4, 5, 6])),
        ..Default::default()
    };
    let second = doc.edit(first.version(), |tx| tx.set_drawing_style(a, style.clone()))?;
    assert_eq!(
        second.changes().invalidated,
        BTreeSet::from([a, group, outer, edge])
    );
    assert!(first.model().drawing_style(a)?.is_none());
    assert_eq!(second.model().drawing_style(a)?, Some(&style));
    let cycle = doc.edit(second.version(), |tx| {
        tx.set_drawing_style(b, style.clone())?;
        tx.replace(a, Object::Drawing(drawing(Shape::Group(vec![outer]))))
    });
    assert_eq!(cycle.err(), Some(ModelError::SelfReference(a)));
    assert!(doc.snapshot()?.model().drawing_style(b)?.is_none());
    assert_eq!(doc.snapshot()?.version(), second.version());
    assert_eq!(
        doc.edit(second.version(), |tx| tx.remove(group).map(drop))
            .err(),
        Some(ModelError::ObjectInUse {
            target: group,
            source: outer
        })
    );
    let old = doc.undo(second.version())?;
    assert!(old.model().drawing_style(a)?.is_none());
    let new = doc.redo(old.version())?;
    assert_eq!(new.model().drawing_style(a)?, Some(&style));
    Ok(())
}

#[test]
fn inserting_a_layer_into_the_middle_of_a_deck_keeps_each_page_contiguous() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let p = model.begin_slide()?;
    let left = model.insert(Object::Drawing(drawing(Shape::Rectangle)))?;
    let q = model.begin_slide()?;
    let r = model.begin_slide()?;
    let right = model.insert(Object::Drawing(drawing(Shape::Ellipse)))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let after = doc.edit(before.version(), |tx| {
        let child = tx.insert_on_slide(q, drawing(Shape::Ellipse))?;
        tx.insert_on_slide(q, drawing(Shape::Group(vec![child])))?;
        tx.insert_on_slide(p, drawing(Shape::TextBox("1".into())))?;
        Ok(())
    })?;
    let ids = after.model().order();
    assert_eq!(ids.len(), 5);
    let pages = after.model().page_objects()?;
    assert_eq!(pages[&p], [left, ids[1]]);
    assert_eq!(pages[&q], ids[2..4]);
    assert_eq!(pages[&r], [right]);
    let bad = doc.edit(after.version(), |tx| {
        tx.insert_on_slide(q, drawing(Shape::Group(vec![left])))
            .map(|_| ())
    });
    assert_eq!(bad.err(), Some(ModelError::InvalidLocation));
    let undone = doc.undo(after.version())?;
    assert_eq!(undone.model().order(), [left, right]);
    assert_eq!(doc.redo(undone.version())?.model().order(), ids);
    Ok(())
}

#[test]
fn malformed_paths_gradients_and_members_are_rejected_before_mutation() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Drawing(drawing(Shape::Rectangle)))?;
    for shape in [
        Shape::Path(VectorPath {
            segments: vec![Segment::Line([0, 0])],
            even_odd: false,
        }),
        Shape::Path(VectorPath {
            segments: vec![Segment::Move([0, 0]), Segment::Close],
            even_odd: false,
        }),
        Shape::Group(vec![id, id]),
        Shape::Group(vec![]),
    ] {
        assert_eq!(
            model.insert(Object::Drawing(drawing(shape))),
            Err(ModelError::InvalidLocation)
        );
    }
    let stop = |offset| ColorStop {
        offset,
        rgba: [0; 4],
    };
    for stops in [
        vec![],
        vec![stop(0)],
        vec![stop(100), stop(0)],
        vec![stop(100), stop(100001)],
    ] {
        let style = DrawingStyle {
            fill: Some(Fill::Linear { angle: 0, stops }),
            ..Default::default()
        };
        assert_eq!(
            model.set_drawing_style(id, style),
            Err(ModelError::InvalidLocation)
        );
    }
    assert_eq!(model.drawing_style(id)?, None);
    assert_eq!(model.order(), [id]);
    Ok(())
}
