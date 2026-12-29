use std::collections::BTreeSet;
use std::iter::once_with;

use eoc_model::{
    CalculatedValue::{self, Number},
    CellAddress, CellRange, ChangeKind, Chart, ChartKind, Document, Equation, Model, ModelError,
    Object, Series, Table, Transaction, Version,
};

fn sheet() -> Result<(Model, [CellAddress; 2]), ModelError> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(1, 2).unwrap()))?;
    Ok((
        model,
        [0, 1].map(|column| CellAddress {
            table,
            row: 0,
            column,
        }),
    ))
}

fn add_variable(draft: &mut Transaction<'_>) -> Result<(), ModelError> {
    draft.insert(Object::Equation(Equation::Atom("x".into())))?;
    Ok(())
}

fn updates(
    [a, b]: [CellAddress; 2],
    between: impl FnOnce(),
) -> impl Iterator<Item = (CellAddress, CalculatedValue)> {
    [(a, Number(1.0))].into_iter().chain(once_with(move || {
        between();
        (b, Number(2.0))
    }))
}

#[test]
fn a_new_round_supersedes_the_old_one_before_and_after_publication() -> Result<(), ModelError> {
    for publish_first in [false, true] {
        let (model, [a, _]) = sheet()?;
        let doc = Document::new(model)?;
        let base = doc.snapshot()?.version();
        let old = doc.begin_calculation(base)?;
        let new = doc.begin_calculation(base)?;
        let round = new.round();
        assert!(round > old.round());
        let publish_old = || doc.publish_calculation(old, [(a, Number(1.0))]).err();
        let publish_new = || doc.publish_calculation(new, [(a, Number(2.0))]);
        let rejection = if publish_first {
            publish_new()?;
            publish_old()
        } else {
            let rejection = publish_old();
            let unchanged = doc.snapshot()?;
            assert_eq!(unchanged.version(), base);
            assert_eq!(unchanged.result(a), None);
            publish_new()?;
            rejection
        };
        assert!(
            matches!(rejection, Some(ModelError::StaleCalculation { actual, .. }) if actual == round)
        );
        let current = doc.snapshot()?;
        assert_eq!(
            current.version(),
            Version {
                calculation: round,
                ..base
            }
        );
        assert_eq!(current.result(a), Some(&Number(2.0)));
    }
    Ok(())
}

#[test]
fn an_edit_between_updates_discards_the_entire_calculation() -> Result<(), ModelError> {
    let (model, cells) = sheet()?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?.version();
    let pending = doc.begin_calculation(base)?;
    let values = updates(cells, || {
        doc.edit(base, add_variable).unwrap();
    });
    assert_eq!(
        doc.publish_calculation(pending, values).err(),
        Some(ModelError::StaleRevision {
            expected: 0,
            actual: 1
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(
        current.version(),
        Version {
            revision: 1,
            ..base
        }
    );
    assert_eq!(current.model().order().len(), 2);
    assert!(cells.iter().all(|&cell| current.result(cell).is_none()));
    Ok(())
}

#[test]
fn starting_a_round_between_updates_prevents_partial_publication() -> Result<(), ModelError> {
    let (model, [a, b]) = sheet()?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?.version();
    let pending = doc.begin_calculation(base)?;
    let expected = pending.round();
    let mut next = None;
    let values = updates([a, b], || {
        next = Some(doc.begin_calculation(base).unwrap());
    });
    let rejection = doc.publish_calculation(pending, values).err();
    let next = next.unwrap();
    assert_eq!(
        rejection,
        Some(ModelError::StaleCalculation {
            expected,
            actual: next.round()
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), base);
    assert_eq!(current.result(a), None);
    assert_eq!(current.result(b), None);
    let published = doc.publish_calculation(next, [(b, Number(3.0))])?;
    assert_eq!(published.result(a), None);
    assert_eq!(published.result(b), Some(&Number(3.0)));
    Ok(())
}

#[test]
fn edits_check_the_calculation_both_before_and_after_preparation() -> Result<(), ModelError> {
    let (model, [a, _]) = sheet()?;
    let doc = Document::new(model)?;
    let first = doc.begin_calculation(doc.snapshot()?.version())?;
    let read = doc.publish_calculation(first, [(a, Number(1.0))])?;
    let next = doc.begin_calculation(read.version())?;
    let stale = ModelError::StaleCalculation {
        expected: read.version().calculation,
        actual: next.round(),
    };
    let edit = doc.edit(read.version(), |draft| {
        add_variable(draft)?;
        doc.publish_calculation(next, [(a, Number(2.0))])?;
        Ok(())
    });
    assert_eq!(edit.err(), Some(stale));
    assert_eq!(
        doc.edit(read.version(), |_| unreachable!()).err(),
        Some(stale)
    );
    let current = doc.snapshot()?;
    assert_eq!(current.content_id(), read.content_id());
    assert_eq!(current.model().order(), read.model().order());
    assert_eq!(read.result(a), Some(&Number(1.0)));
    assert_eq!(current.result(a), Some(&Number(2.0)));
    assert_eq!(
        doc.undo(current.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn undo_to_the_original_content_does_not_revive_an_old_round() -> Result<(), ModelError> {
    let (model, [a, _]) = sheet()?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pending = doc.begin_calculation(base.version())?;
    let edited = doc.edit(base.version(), add_variable)?;
    let restored = doc.undo(edited.version())?;
    assert_eq!(restored.content_id(), base.content_id());
    assert_eq!(
        doc.publish_calculation(pending, [(a, Number(1.0))]).err(),
        Some(ModelError::StaleRevision {
            expected: 0,
            actual: 2
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), restored.version());
    assert_eq!(current.result(a), None);
    assert_eq!(
        doc.redo(current.version())?.content_id(),
        edited.content_id()
    );
    Ok(())
}

#[test]
fn matching_rounds_do_not_authorize_publication_in_another_document() -> Result<(), ModelError> {
    let (model, [a, _]) = sheet()?;
    let left = Document::new(model)?;
    let (model, [b, _]) = sheet()?;
    let right = Document::new(model)?;
    let foreign = left.snapshot()?.version();
    let local = right.snapshot()?.version();
    let x = left.begin_calculation(foreign)?;
    let y = right.begin_calculation(local)?;
    assert_eq!(x.round(), y.round());
    assert_eq!(
        right.begin_calculation(foreign).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(
        right.invalidate_external(foreign).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(
        right.publish_calculation(x, [(a, Number(1.0))]).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(right.snapshot()?.version(), local);
    let published = right.publish_calculation(y, [(b, Number(2.0))])?;
    assert_eq!(published.result(b), Some(&Number(2.0)));
    assert_eq!(left.snapshot()?.version(), foreign);
    assert_eq!(left.snapshot()?.result(a), None);
    Ok(())
}

#[test]
fn external_refresh_expires_results_dependencies_and_pending_writes() -> Result<(), ModelError> {
    let (mut model, [a, _]) = sheet()?;
    let chart = model.insert(Object::Chart(Chart {
        title: "x".into(),
        series: vec![Series {
            name: "x".into(),
            kind: ChartKind::Column,
            values: CellRange {
                table: a.table,
                first_row: 0,
                first_column: 0,
                row_count: 1,
                column_count: 1,
            },
        }],
    }))?;
    let doc = Document::new(model)?;
    let first = doc.begin_calculation(doc.snapshot()?.version())?;
    let saved = doc.publish_calculation(first, [(a, Number(1.0))])?;
    let read = saved.version();
    let pending = doc.begin_calculation(read)?;
    let stale = ModelError::StaleExternal {
        expected: 0,
        actual: 1,
    };
    let edit = doc.edit(read, |draft| {
        add_variable(draft)?;
        doc.invalidate_external(read)?;
        Ok(())
    });
    assert_eq!(edit.err(), Some(stale));
    assert_eq!(doc.edit(read, |_| unreachable!()).err(), Some(stale));
    assert_eq!(doc.begin_calculation(read).err(), Some(stale));
    assert_eq!(doc.invalidate_external(read).err(), Some(stale));
    assert_eq!(
        doc.publish_calculation(pending, [(a, Number(2.0))]).err(),
        Some(stale)
    );
    let expired = doc.snapshot()?;
    assert_eq!(expired.kind(), ChangeKind::External);
    assert_eq!(expired.previous_version(), read);
    assert_eq!(
        expired.version(),
        Version {
            external: 1,
            ..read
        }
    );
    assert_eq!(expired.content_id(), saved.content_id());
    assert_eq!(expired.changes().cells, BTreeSet::from([a]));
    assert_eq!(
        expired.changes().invalidated,
        BTreeSet::from([a.table, chart])
    );
    assert_eq!(expired.result(a), None);
    let fresh = doc.begin_calculation(expired.version())?;
    let current = doc.publish_calculation(fresh, [(a, Number(3.0))])?;
    assert_eq!(current.result(a), Some(&Number(3.0)));
    assert_eq!(current.version().external, 1);
    assert_eq!(saved.result(a), Some(&Number(1.0)));
    assert_eq!(expired.result(a), None);
    Ok(())
}
