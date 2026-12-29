use std::ptr;

use eoc_model::{
    CalculatedValue::Number, CellAddress, CellRange, ChangeKind, Chart, ChartKind, Document, Model,
    ModelError, Object, ObjectId, Series, Style, Table, Version,
};

fn paragraph(n: u32) -> Object {
    Object::Paragraph(n.to_string())
}

fn linked() -> Result<(Model, CellAddress, ObjectId), ModelError> {
    let mut chunk = Model::default();
    let table = chunk.insert(Object::Table(Table::new(2, 2).unwrap()))?;
    let chart = chunk.insert(Object::Chart(Chart {
        title: "x".into(),
        series: vec![Series {
            name: "x".into(),
            kind: ChartKind::Line,
            values: CellRange {
                table,
                first_row: 0,
                first_column: 0,
                row_count: 2,
                column_count: 1,
            },
        }],
    }))?;
    chunk.move_to(chart, 0)?;
    let cell = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    Ok((chunk, cell, chart))
}

#[test]
fn late_objects_extend_the_source_and_both_sides_of_history() -> Result<(), ModelError> {
    let mut initial = Model::default();
    let a = initial.insert(paragraph(0))?;
    let b = initial.insert(paragraph(1))?;
    let (doc, mut loader) = Document::begin_load(initial, false)?;
    let source = doc.snapshot()?;
    let saved = doc.edit(source.version(), |tx| tx.replace(a, paragraph(2)))?;
    doc.mark_saved(&saved)?;
    let edited = doc.edit(saved.version(), |tx| {
        tx.remove(b)?;
        let added = tx.insert(paragraph(3))?;
        tx.move_to(added, 0)
    })?;
    let inserted = edited.model().order()[0];
    let undone = doc.undo(edited.version())?;
    let mut chunk = Model::default();
    let c = chunk.insert(paragraph(4))?;
    let d = chunk.insert(paragraph(5))?;
    chunk.move_to(d, 0)?;
    let baseline = loader.append(&doc, chunk)?;
    let live = doc.snapshot()?;
    assert_eq!(baseline.model().order(), &[a, b, d, c]);
    assert_eq!(baseline.model().object(a)?, &paragraph(0));
    assert_eq!(baseline.content_id(), source.content_id());
    assert_eq!(
        baseline.version(),
        Version {
            external: 1,
            ..source.version()
        }
    );
    assert_eq!(
        live.version(),
        Version {
            external: 1,
            ..undone.version()
        }
    );
    assert_eq!(live.previous_version(), undone.version());
    assert_eq!(live.kind(), ChangeKind::External);
    assert_eq!(live.changes().inserted, [c, d].into());
    assert_eq!(live.changes().invalidated, [c, d].into());
    assert!(live.changes().reordered.is_empty());
    assert_eq!(live.model().order(), &[a, b, d, c]);
    assert_eq!(live.model().object(a)?, &paragraph(2));
    assert_eq!(live.content_id(), saved.content_id());
    assert_eq!(doc.saved_revision()?, 1);
    assert!(!doc.is_modified()?);
    assert!(ptr::eq(
        live.model().object(c)?,
        baseline.model().object(c)?
    ));
    assert!(ptr::eq(live.model().object(a)?, saved.model().object(a)?));
    assert_eq!(source.model().order(), &[a, b]);
    assert_eq!(undone.model().order(), &[a, b]);
    let restored = doc.undo(live.version())?;
    assert!(ptr::eq(restored.model(), baseline.model()));
    assert!(doc.is_modified()?);
    assert_eq!(
        doc.undo(restored.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let back = doc.redo(restored.version())?;
    assert!(!doc.is_modified()?);
    let reapplied = doc.redo(back.version())?;
    assert_eq!(reapplied.content_id(), edited.content_id());
    assert_eq!(reapplied.model().order(), &[inserted, a, d, c]);
    assert!(doc.is_modified()?);
    let changed = doc.edit(reapplied.version(), |tx| tx.replace(d, paragraph(6)))?;
    let mut last = Model::default();
    let e = last.insert(paragraph(7))?;
    let full = loader.append(&doc, last)?;
    assert_eq!(full.version().external, 2);
    assert_eq!(full.model().order(), &[a, b, d, c, e]);
    assert_eq!(full.model().object(d)?, &paragraph(5));
    assert_eq!(baseline.model().order(), &[a, b, d, c]);
    let now = doc.snapshot()?;
    assert_eq!(now.content_id(), changed.content_id());
    assert_eq!(now.model().object(d)?, &paragraph(6));
    assert_eq!(now.model().order(), &[inserted, a, d, c, e]);
    let one = doc.undo(now.version())?;
    assert_eq!(one.model().object(d)?, &paragraph(5));
    let two = doc.undo(one.version())?;
    assert_eq!(two.model().order(), &[a, b, d, c, e]);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn a_detached_savepoint_also_gains_the_unedited_tail() -> Result<(), ModelError> {
    let mut start = Model::default();
    let first = start.insert(paragraph(1))?;
    let (doc, mut loader) = Document::begin_load(start, false)?;
    let saved = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.replace(first, paragraph(2))
    })?;
    doc.mark_saved(&saved)?;
    let prior = doc.undo(saved.version())?;
    let branch = doc.edit(prior.version(), |tx| tx.replace(first, paragraph(3)))?;
    let mut tail = Model::default();
    let last = tail.insert(paragraph(4))?;
    let original = loader.append(&doc, tail)?;
    let live = doc.snapshot()?;
    assert_eq!(original.model().object(first)?, &paragraph(1));
    assert_eq!(live.content_id(), branch.content_id());
    assert!(doc.is_modified()?);
    assert_eq!(
        doc.redo(live.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    let retyped = doc.edit(live.version(), |tx| tx.replace(first, paragraph(2)))?;
    assert_eq!(retyped.content_id(), saved.content_id());
    assert_eq!(retyped.model().order(), &[first, last]);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn empty_arrival_invalidates_calculations_and_stale_saves() -> Result<(), ModelError> {
    let (initial, cell, chart) = linked()?;
    let (doc, mut loader) = Document::begin_load(initial, false)?;
    let calculation = doc.begin_calculation(doc.snapshot()?.version())?;
    let previous = doc.publish_calculation(calculation, [(cell, Number(1.0))])?;
    let pending = doc.begin_calculation(previous.version())?;
    let baseline = loader.append(&doc, Model::default())?;
    let next = doc.snapshot()?;
    assert_eq!(
        next.version(),
        Version {
            external: 1,
            ..previous.version()
        }
    );
    assert_eq!(baseline.version().external, next.version().external);
    assert!(baseline.changes().is_empty());
    assert!(ptr::eq(previous.model(), next.model()));
    assert_eq!(next.result(cell), None);
    assert_eq!(previous.result(cell), Some(&Number(1.0)));
    assert_eq!(next.changes().cells, [cell].into());
    assert_eq!(next.changes().invalidated, [cell.table, chart].into());
    let stale = ModelError::StaleExternal {
        expected: 0,
        actual: 1,
    };
    assert_eq!(doc.mark_saved(&previous), Err(stale));
    assert_eq!(
        doc.publish_calculation(pending, [(cell, Number(2.0))])
            .err(),
        Some(stale)
    );
    assert_eq!(
        doc.edit(previous.version(), |_| unreachable!()).err(),
        Some(stale)
    );
    assert_eq!(doc.snapshot()?.version(), next.version());
    assert!(!doc.is_modified()?);
    let fresh = doc.begin_calculation(next.version())?;
    let done = doc.publish_calculation(fresh, [(cell, Number(3.0))])?;
    assert_eq!(done.result(cell), Some(&Number(3.0)));
    assert_eq!(done.version().revision, 0);
    Ok(())
}

#[test]
fn only_the_bound_loader_can_extend_a_read_only_document() -> Result<(), ModelError> {
    let (doc, mut loader) = Document::begin_load(Model::default(), true)?;
    let (other, mut foreign) = Document::begin_load(Model::default(), false)?;
    let original = doc.snapshot()?;
    assert_eq!(
        foreign.append(&doc, Model::default()).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(
        loader.append(&other, Model::default()).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(doc.snapshot()?.version(), original.version());
    assert_eq!(other.snapshot()?.version().external, 0);
    assert_eq!(
        doc.restore_insertions(1, 1, vec![paragraph(1)]).err(),
        Some(ModelError::ReadOnly)
    );
    let mut chunk = Model::default();
    let id = chunk.insert(paragraph(0))?;
    let baseline = loader.append(&doc, chunk)?;
    let current = doc.snapshot()?;
    assert!(doc.is_read_only());
    assert!(ptr::eq(baseline.model(), current.model()));
    assert_eq!(current.model().object(id)?, &paragraph(0));
    let version = current.version();
    assert_eq!(
        doc.edit(version, |_| unreachable!()).err(),
        Some(ModelError::ReadOnly)
    );
    assert_eq!(doc.undo(version).err(), Some(ModelError::ReadOnly));
    assert_eq!(doc.redo(version).err(), Some(ModelError::ReadOnly));
    assert_eq!(doc.mark_saved(&current), Err(ModelError::ReadOnly));
    assert!(!doc.is_modified()?);
    assert_eq!(doc.snapshot()?.version(), version);
    Ok(())
}

#[test]
fn a_prepared_edit_cannot_erase_arriving_relations_and_styles() -> Result<(), ModelError> {
    let (doc, mut loader) = Document::begin_load(Model::default(), false)?;
    let (mut chunk, cell, chart) = linked()?;
    let style = chunk.insert_style(Style::default())?;
    chunk.set_style(chart, Some(style))?;
    let base = doc.snapshot()?;
    let edit = doc.edit(base.version(), |tx| {
        tx.insert(paragraph(1))?;
        loader.append(&doc, chunk)?;
        Ok(())
    });
    assert_eq!(
        edit.err(),
        Some(ModelError::StaleExternal {
            expected: 0,
            actual: 1
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(current.model().order(), &[chart, cell.table]);
    assert_eq!(current.model().object_style(chart)?, Some(style));
    assert_eq!(current.changes().styles, [style].into());
    assert_eq!(
        current.model().dependents(cell.table)?.collect::<Vec<_>>(),
        [chart]
    );
    assert_eq!(
        doc.edit(current.version(), |tx| tx.remove(cell.table).map(drop))
            .err(),
        Some(ModelError::ObjectInUse {
            target: cell.table,
            source: chart
        })
    );
    assert_eq!(
        doc.edit(current.version(), |tx| tx.remove_style(style))
            .err(),
        Some(ModelError::StyleInUse(style))
    );
    assert_eq!(
        doc.undo(current.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    assert!(!doc.is_modified()?);
    Ok(())
}
