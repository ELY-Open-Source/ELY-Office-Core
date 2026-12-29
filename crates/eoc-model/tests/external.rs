use std::ptr;
use std::sync::Arc;

use eoc_model::{
    CalculatedValue::Number, CellAddress, CellRange, ChangeKind, ChangeSet, Chart, ChartKind,
    DiagnosticKind, Document, ExternalKey, Location, Model, ModelError, Object, Series, Table,
    Version,
};

const A: &[u8] = &[0, 42, 255];
const B: &[u8] = &[1, 42, 255];

fn cached() -> Result<(Model, ExternalKey), ModelError> {
    let mut model = Model::default();
    let key = model.record_external(Some(A.into()))?;
    Ok((model, key))
}

#[test]
fn cache_history_restores_unresolved_and_saved_content() -> Result<(), ModelError> {
    let (mut model, other) = cached()?;
    let key = model.record_external(None)?;
    let id = key.id();
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    assert_ne!(id, other.id());
    assert_eq!(start.model().external(id)?, None);
    assert!(!doc.needs_write(&start)?);
    assert_eq!(
        doc.restore_insertions(0, 0, vec![]).err(),
        Some(ModelError::WrongDocument)
    );

    let value: Arc<[u8]> = A.into();
    let edit = doc.update_external(start.version(), &key, Arc::clone(&value))?;
    assert!(ptr::eq(edit.model().external(id)?.unwrap(), value.as_ref()));
    assert_eq!(edit.kind(), ChangeKind::Edit);
    assert_eq!(edit.previous_version(), start.version());
    assert_eq!(
        edit.version(),
        Version {
            revision: 1,
            external: 1,
            ..start.version()
        }
    );
    assert_eq!(
        edit.changes(),
        &ChangeSet {
            external: [id].into(),
            ..ChangeSet::default()
        }
    );
    assert!(doc.is_modified()?);
    assert!(doc.needs_write(&edit)?);
    assert_eq!(
        doc.mark_saved(&start),
        Err(ModelError::StaleExternal {
            expected: 0,
            actual: 1
        })
    );
    doc.mark_saved(&edit)?;
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&edit)?);

    let back = doc.undo(edit.version())?;
    assert_eq!(back.kind(), ChangeKind::Undo);
    assert_eq!(back.changes(), edit.changes());
    assert_eq!(back.version().revision, 2);
    assert_eq!(back.version().external, 2);
    assert!(ptr::eq(back.model(), start.model()));
    assert_eq!(back.model().external(id)?, None);
    assert_eq!(back.model().external(other.id())?, Some(A));
    assert!(doc.is_modified()?);
    assert!(doc.needs_write(&back)?);
    let restored = doc.redo(back.version())?;
    assert_eq!(restored.kind(), ChangeKind::Redo);
    assert_eq!(restored.version().revision, 3);
    assert_eq!(restored.version().external, 3);
    assert_eq!(restored.changes(), edit.changes());
    assert!(ptr::eq(restored.model(), edit.model()));
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&restored)?);
    let changed = doc.update_external(restored.version(), &key, B.into())?;
    assert_eq!(changed.model().external(id)?, Some(B));
    assert_eq!(changed.model().external(other.id())?, Some(A));
    let matched = doc.update_external(changed.version(), &key, A.into())?;
    assert_eq!(matched.content_id(), edit.content_id());
    assert_eq!(doc.saved_revision()?, 1);
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&matched)?);
    Ok(())
}

#[test]
fn foreign_keys_versions_and_read_only_updates_do_not_publish() -> Result<(), ModelError> {
    let (model, key) = cached()?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let (foreign, other) = cached()?;
    let locked = Document::new_read_only(foreign)?;
    let version = locked.snapshot()?.version();
    assert_eq!(
        initial.model().external(other.id()),
        Err(ModelError::WrongDocument)
    );
    for value in [A, B] {
        assert_eq!(
            locked.update_external(version, &other, value.into()).err(),
            Some(ModelError::ReadOnly)
        );
        assert_eq!(
            doc.update_external(initial.version(), &other, value.into())
                .err(),
            Some(ModelError::WrongDocument)
        );
        assert_eq!(
            doc.update_external(version, &key, value.into()).err(),
            Some(ModelError::WrongDocument)
        );
    }
    assert_eq!(locked.snapshot()?.version(), version);
    let fresh = doc.invalidate_external(initial.version())?;
    let calculated = doc.publish_calculation(doc.begin_calculation(fresh.version())?, [])?;
    for value in [A, B] {
        assert_eq!(
            doc.update_external(initial.version(), &key, value.into())
                .err(),
            Some(ModelError::StaleExternal {
                expected: 0,
                actual: 1
            })
        );
        assert_eq!(
            doc.update_external(fresh.version(), &key, value.into())
                .err(),
            Some(ModelError::StaleCalculation {
                expected: 0,
                actual: 1
            })
        );
    }
    assert_eq!(doc.snapshot()?.version(), calculated.version());
    assert!(ptr::eq(doc.snapshot()?.model(), initial.model()));
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(calculated.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn protection_and_incomplete_dependencies_block_cache_writes() -> Result<(), ModelError> {
    use DiagnosticKind::*;
    for reason in [
        Loading,
        SignedDocument,
        MacroEnabled,
        ReadOnlyDocument,
        ProtectedStructure,
        ProtectedRegion,
        UnresolvedDependency,
    ] {
        let (mut model, key) = cached()?;
        let location = if matches!(reason, ProtectedRegion | UnresolvedDependency) {
            Location::Object(model.insert(Object::Paragraph(String::new()))?)
        } else {
            Location::Document
        };
        model.report(reason, location)?;
        let doc = Document::new(model)?;
        let start = doc.snapshot()?;
        for value in [A, B] {
            assert!(matches!(
                doc.update_external(start.version(), &key, value.into()),
                Err(ModelError::Restricted { reason: actual, .. }) if actual == reason
            ));
        }
        assert_eq!(doc.snapshot()?.version(), start.version());
        assert!(ptr::eq(doc.snapshot()?.model(), start.model()));
        assert!(!doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn changes_expire_pending_results_and_consumers_in_both_directions() -> Result<(), ModelError> {
    let (mut model, key) = cached()?;
    let table = model.insert(Object::Table(Table::new(1, 2).unwrap()))?;
    let [left, right] = [0, 1].map(|column| CellAddress {
        table,
        row: 0,
        column,
    });
    let range = |first_column| CellRange {
        table,
        first_row: 0,
        first_column,
        row_count: 1,
        column_count: 1,
    };
    model.record_formula_cache(range(0), Some(Number(1.0)))?;
    let chart = model.insert(Object::Chart(Chart {
        title: String::new(),
        series: vec![Series {
            name: String::new(),
            kind: ChartKind::Column,
            values: range(1),
        }],
    }))?;
    let doc = Document::new(model)?;
    for kind in [ChangeKind::Edit, ChangeKind::Undo, ChangeKind::Redo] {
        let calc = doc.begin_calculation(doc.snapshot()?.version())?;
        let base = doc.publish_calculation(calc, [(left, Number(3.0)), (right, Number(4.0))])?;
        let pending = doc.begin_calculation(base.version())?;
        let version = base.version();
        let next = match kind {
            ChangeKind::Edit => doc.update_external(version, &key, B.into())?,
            ChangeKind::Undo => doc.undo(version)?,
            ChangeKind::Redo => doc.redo(version)?,
            _ => unreachable!(),
        };
        assert_eq!(next.kind(), kind);
        assert_eq!(
            next.version(),
            Version {
                revision: version.revision + 1,
                external: version.external + 1,
                ..version
            }
        );
        assert_eq!(next.changes().external, [key.id()].into());
        assert_eq!(next.changes().cells, [left, right].into());
        assert_eq!(next.changes().invalidated, [table, chart].into());
        assert!(next.changes().updated.is_empty());
        assert_eq!(base.result(left), Some(&Number(3.0)));
        assert_eq!(next.result(left), None);
        assert_eq!(next.result(right), None);
        let stale = ModelError::StaleRevision {
            expected: version.revision,
            actual: next.version().revision,
        };
        assert_eq!(
            doc.publish_calculation(pending, [(left, Number(5.0))])
                .err(),
            Some(stale)
        );
        assert_eq!(
            doc.update_external(version, &key, A.into()).err(),
            Some(stale)
        );
        assert_eq!(doc.snapshot()?.version(), next.version());
        assert_eq!(doc.snapshot()?.result(left), None);
        assert!(ptr::eq(
            base.model().object(table)?,
            next.model().object(table)?
        ));
    }
    Ok(())
}

#[test]
fn identical_bytes_preserve_redo_and_in_flight_calculations() -> Result<(), ModelError> {
    let (mut model, key) = cached()?;
    let cell = CellAddress {
        table: model.insert(Object::Table(Table::new(1, 1).unwrap()))?,
        row: 0,
        column: 0,
    };
    let doc = Document::new(model)?;
    let edited = doc.update_external(doc.snapshot()?.version(), &key, B.into())?;
    let back = doc.undo(edited.version())?;
    let calc = doc.begin_calculation(back.version())?;
    let published = doc.publish_calculation(calc, [(cell, Number(2.0))])?;
    let pending = doc.begin_calculation(published.version())?;
    let same = doc.update_external(published.version(), &key, A.into())?;
    assert_eq!(same.version(), published.version());
    assert!(ptr::eq(same.model(), published.model()));
    assert_eq!(same.result(cell), Some(&Number(2.0)));
    assert!(!doc.is_modified()?);
    let finish = doc.publish_calculation(pending, [(cell, Number(3.0))])?;
    assert_eq!(finish.result(cell), Some(&Number(3.0)));
    let redone = doc.redo(finish.version())?;
    assert_eq!(redone.content_id(), edited.content_id());
    assert_eq!(redone.result(cell), None);
    Ok(())
}

#[test]
fn a_prepared_body_edit_cannot_erase_a_cache_update() -> Result<(), ModelError> {
    let (mut model, key) = cached()?;
    let object = model.insert(Object::Paragraph(String::new()))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let stale = doc.edit(start.version(), |tx| {
        tx.replace(object, Object::Paragraph("1".into()))?;
        doc.update_external(start.version(), &key, B.into())?;
        Ok(())
    });
    assert_eq!(
        stale.err(),
        Some(ModelError::StaleRevision {
            expected: 0,
            actual: 1
        })
    );
    let live = doc.snapshot()?;
    assert!(ptr::eq(
        live.model().object(object)?,
        start.model().object(object)?
    ));
    assert_eq!(live.model().external(key.id())?, Some(B));
    let back = doc.undo(live.version())?;
    assert!(ptr::eq(back.model(), start.model()));
    assert_eq!(
        doc.undo(back.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn loading_blocks_cache_history_without_consuming_it() -> Result<(), ModelError> {
    let (model, key) = cached()?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    doc.update_external(doc.snapshot()?.version(), &key, B.into())?;
    let mut partial = Model::default();
    partial.report(DiagnosticKind::Loading, Location::Document)?;
    loader.append(&doc, partial)?;
    let live = doc.snapshot()?;
    assert!(matches!(
        doc.undo(live.version()),
        Err(ModelError::Restricted {
            reason: DiagnosticKind::Loading,
            ..
        })
    ));
    assert_eq!(doc.snapshot()?.version(), live.version());
    assert_eq!(doc.snapshot()?.model().external(key.id())?, Some(B));
    loader.append(&doc, Model::default())?;
    let back = doc.undo(doc.snapshot()?.version())?;
    assert_eq!(back.model().external(key.id())?, Some(A));
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn cache_only_batches_extend_the_baseline_save_point_and_all_history() -> Result<(), ModelError> {
    let (mut model, first) = cached()?;
    let object = model.insert(Object::Paragraph(String::new()))?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let start = doc.snapshot()?;
    let saved = doc.update_external(start.version(), &first, B.into())?;
    doc.mark_saved(&saved)?;
    let edited = doc.edit(saved.version(), |tx| {
        tx.replace(object, Object::Paragraph("1".into()))
    })?;
    let previous = doc.undo(edited.version())?;
    assert_eq!(previous.version().external, saved.version().external);
    let mut chunk = Model::default();
    let late = chunk.record_external(None)?;
    assert_eq!(
        previous.model().external(late.id()),
        Err(ModelError::WrongDocument)
    );
    let original = loader.append(&doc, chunk)?;
    let live = doc.snapshot()?;
    assert_eq!(original.model().external(first.id())?, Some(A));
    assert_eq!(live.model().external(first.id())?, Some(B));
    assert_eq!(original.model().external(late.id())?, None);
    assert_eq!(live.model().external(late.id())?, None);
    assert_eq!(live.changes().external, [late.id()].into());
    assert_eq!(original.changes(), live.changes());
    assert_eq!(live.version().external, previous.version().external + 1);
    assert_eq!(live.version().revision, previous.version().revision);
    assert!(!doc.needs_write(&live)?);
    assert!(!doc.is_modified()?);
    let undo = doc.undo(live.version())?;
    assert!(ptr::eq(original.model(), undo.model()));
    assert_eq!(undo.changes().external, [first.id()].into());
    let again = doc.redo(undo.version())?;
    assert!(!doc.is_modified()?);
    let forward = doc.redo(again.version())?;
    assert_eq!(forward.version().external, again.version().external);
    assert!(forward.changes().external.is_empty());
    assert_eq!(forward.model().external(late.id())?, None);
    assert_eq!(forward.model().external(first.id())?, Some(B));
    let changed = doc.update_external(forward.version(), &late, A.into())?;
    assert_eq!(changed.model().external(late.id())?, Some(A));
    assert_eq!(changed.model().external(first.id())?, Some(B));
    assert_eq!(
        doc.undo(changed.version())?.model().external(late.id())?,
        None
    );
    Ok(())
}
