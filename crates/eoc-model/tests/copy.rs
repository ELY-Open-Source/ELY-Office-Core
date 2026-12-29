use std::collections::BTreeMap;

use eoc_model::{
    Capability, Cell, CellAddress, DiagnosticKind, Document, Drawing, Format, Location, Model,
    ModelError, Object, ObjectId, Shape, Style, Table,
};

fn table(text: &str) -> Object {
    let mut grid = Table::new(1, 1).unwrap();
    grid.set(
        0,
        0,
        Cell {
            text: text.into(),
            ..Cell::default()
        },
    )
    .unwrap();
    Object::Table(grid)
}

#[test]
fn copies_keep_the_root_id_and_their_own_diagnostics_across_history() -> Result<(), ModelError> {
    let mut model = Model::default();
    let original = model.insert(table("01"))?;
    let address = |table| CellAddress {
        table,
        row: 0,
        column: 0,
    };
    model.record_cell_font(address(original), 1..2, "A")?;
    model.report(DiagnosticKind::BrokenLink, Location::Object(original))?;
    let first = model.duplicate(original)?;
    assert_ne!(first, original);
    assert_eq!(model.copy_source(original), None);
    assert_eq!(model.copy_source(first), Some(original));
    model.replace(first, table("001"))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let copied = doc.edit(start.version(), |tx| {
        let second = tx.duplicate(first)?;
        assert_eq!(tx.model().object(second)?, &table("001"));
        tx.replace(second, table("0001"))
    })?;
    let second = copied.model().order()[2];
    assert_eq!(copied.model().order(), &[original, first, second]);
    assert_eq!(copied.changes().inserted, [second].into());
    assert_eq!(copied.model().copy_source(second), Some(original));
    assert_eq!(copied.model().object(original)?, &table("01"));
    assert_eq!(copied.model().object(first)?, &table("001"));
    assert_eq!(copied.model().object(second)?, &table("0001"));
    let fonts = BTreeMap::new();
    let issues = copied.diagnostics(&fonts)?;
    assert_eq!(issues.len(), 6);
    for (id, bytes) in [(original, 1..2), (first, 2..3), (second, 3..4)] {
        assert!(issues.iter().any(|issue| {
            issue.kind == DiagnosticKind::BrokenLink && issue.location == Location::Object(id)
        }));
        let location = Location::CellText {
            cell: address(id),
            bytes,
            family: "A".into(),
        };
        assert!(issues.iter().any(|issue| {
            issue.kind == DiagnosticKind::MissingFont && issue.location == location
        }));
    }
    let removed = doc.edit(copied.version(), |tx| {
        tx.remove(original)?;
        tx.remove(first)?;
        Ok(())
    })?;
    assert_eq!(removed.model().order(), &[second]);
    assert_eq!(removed.model().copy_source(second), Some(original));
    assert_eq!(removed.model().copy_source(first), None);
    let remaining = removed.diagnostics(&fonts)?;
    assert_eq!(remaining.len(), 2);
    assert!(
        remaining
            .iter()
            .all(|d| d.location.object() == Some(second))
    );
    let restored = doc.undo(removed.version())?;
    assert_eq!(restored.diagnostics(&fonts)?, issues);
    let initial = doc.undo(restored.version())?;
    assert_eq!(initial.model().copy_source(second), None);
    assert_eq!(initial.diagnostics(&fonts)?, start.diagnostics(&fonts)?);
    let replayed = doc.redo(initial.version())?;
    assert_eq!(replayed.model().copy_source(second), Some(original));
    assert_eq!(replayed.diagnostics(&fonts)?, issues);
    Ok(())
}

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1,
        height_emu: 1,
        shape,
    })
}

fn connector(start: ObjectId, end: ObjectId) -> Object {
    drawing(Shape::Connector { start, end })
}

#[test]
fn copied_edges_keep_styles_and_recheck_transitive_dependencies() -> Result<(), ModelError> {
    for incoming in [true, false] {
        let mut model = Model::default();
        let parent = model.insert_style(Style::default())?;
        let child = model.insert_style(Style {
            parent: Some(parent),
            ..Style::default()
        })?;
        let left = model.insert(drawing(Shape::Rectangle))?;
        let right = model.insert(drawing(Shape::Ellipse))?;
        let inner = model.insert(connector(left, right))?;
        let edge = model.insert(connector(inner, right))?;
        model.set_style(edge, Some(child))?;
        let copy = model.duplicate(edge)?;
        model.remove(edge)?;
        assert_eq!(model.object_style(copy)?, Some(child));
        assert_eq!(model.dependents(inner)?.collect::<Vec<_>>(), [copy]);
        assert_eq!(
            model.remove_style(child),
            Err(ModelError::StyleInUse(child))
        );
        let outer = model.insert(connector(copy, right))?;
        let last = model.insert(connector(outer, right))?;
        let protected = if incoming { last } else { left };
        model.report(DiagnosticKind::ProtectedRegion, Location::Object(protected))?;
        let denied = ModelError::Restricted {
            object: Some(protected),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        };
        let order = model.order().to_vec();
        assert_eq!(model.duplicate(protected), Err(denied));
        assert_eq!(model.duplicate(copy), Err(denied));
        assert_eq!(model.order(), order);
        assert_eq!(model.dependents(inner)?.collect::<Vec<_>>(), [copy]);
        let doc = Document::new(model)?;
        let start = doc.snapshot()?;
        let failed = doc.edit(start.version(), |tx| {
            tx.insert(Object::Paragraph("0".into()))?;
            tx.duplicate(if incoming { left } else { last })?;
            Ok(())
        });
        assert_eq!(failed.err(), Some(denied));
        let styled = doc.edit(start.version(), |tx| {
            tx.update_style(
                parent,
                Style {
                    format: Format {
                        bold: Some(true),
                        ..Format::default()
                    },
                    ..Style::default()
                },
            )
        });
        assert_eq!(styled.err(), Some(denied));
        let live = doc.snapshot()?;
        assert_eq!(live.version(), start.version());
        assert_eq!(live.model().order(), order);
        assert_eq!(live.model().resolve_style(child)?, Format::default());
        assert_eq!(
            doc.undo(live.version()).err(),
            Some(ModelError::NothingToUndo)
        );
        assert!(!doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn retargeting_a_new_copy_rechecks_its_final_links_before_publish() -> Result<(), ModelError> {
    let mut model = Model::default();
    let left = model.insert(drawing(Shape::Rectangle))?;
    let right = model.insert(drawing(Shape::Ellipse))?;
    let locked = model.insert(drawing(Shape::Rectangle))?;
    let target = model.insert(connector(locked, right))?;
    let original = model.insert(connector(left, right))?;
    model.report(DiagnosticKind::UnsupportedObject, Location::Object(locked))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let failed = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate(original)?;
        tx.replace(copy, connector(target, right))
    });
    assert_eq!(
        failed.err(),
        Some(ModelError::Restricted {
            object: Some(locked),
            level: Capability::Preserve,
            reason: DiagnosticKind::UnsupportedObject,
        })
    );
    let live = doc.snapshot()?;
    assert_eq!(live.version(), start.version());
    assert_eq!(live.model().dependents(target)?.next(), None);
    assert_eq!(live.model().order(), start.model().order());
    Ok(())
}
