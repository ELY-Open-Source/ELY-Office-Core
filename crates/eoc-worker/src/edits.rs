use eoc::model::{Document, Equation, ModelError, Object, Snapshot};

use crate::{
    BATCH_ATOMS, BATCH_REVISIONS, Checkpoint, Command, DocumentState, Error, Inputs,
    MAX_ATOM_BYTES, MAX_ATOMS,
};

pub(super) fn model_error(error: ModelError) -> Error {
    match error {
        ModelError::StaleRevision { .. }
        | ModelError::StaleCalculation { .. }
        | ModelError::StaleExternal { .. } => Error::StaleRevision,
        ModelError::Cancelled => Error::Cancelled,
        ModelError::ReadOnly | ModelError::Restricted { .. } => Error::ReadOnly,
        ModelError::UnconfirmedCell(_) => Error::CalculationFailed,
        ModelError::WrongDocument
        | ModelError::MissingObject(_)
        | ModelError::MissingSlide(_)
        | ModelError::MissingComment(_)
        | ModelError::MissingStyle(_) => Error::InvalidHandle,
        ModelError::NothingToUndo | ModelError::NothingToRedo => Error::Conflict,
        ModelError::IdExhausted | ModelError::VersionExhausted | ModelError::ResourceLimit => {
            Error::ResourceLimit
        }
        ModelError::Memory(error) => error.into(),
        _ => {
            eprintln!("stage=model error={error:?}");
            Error::InternalError
        }
    }
}

fn state(snapshot: &Snapshot) -> Result<DocumentState, Error> {
    let model = snapshot.model();
    let order = model.order();
    let last = match order.last() {
        None => None,
        Some(&id) => {
            let Object::Equation(Equation::Atom(value)) = model.object(id).map_err(model_error)?
            else {
                return Err(Error::Unsupported);
            };
            Some(value.clone())
        }
    };
    Ok(DocumentState {
        revision: snapshot.version().revision,
        count: order.len(),
        last,
    })
}

pub(super) fn check_insert(value: &str, count: usize, limit: usize) -> Result<(), Error> {
    if value.is_empty() {
        return Err(Error::Conflict);
    }
    if value.len() > MAX_ATOM_BYTES || count >= limit {
        return Err(Error::ResourceLimit);
    }
    Ok(())
}

/// Refuses a write whose values were read from another calculation or other linked books.
pub(super) fn check_inputs(document: &Document, inputs: Option<Inputs>) -> Result<(), Error> {
    let version = document.snapshot().map_err(model_error)?.version();
    if inputs.is_some_and(|read| {
        read.calculation != version.calculation || read.external != version.external
    }) {
        return Err(Error::StaleRevision);
    }
    Ok(())
}

pub(super) fn execute(
    document: &Document,
    expected: u64,
    command: &Command,
    batch: bool,
) -> Result<DocumentState, Error> {
    let base = document.snapshot().map_err(model_error)?;
    let version = base.version();
    if expected != version.revision {
        return Err(Error::StaleRevision);
    }
    // Content this protocol cannot describe is refused before anything changes.
    let current = state(&base)?;
    if batch && expected >= BATCH_REVISIONS && !matches!(command, Command::Inspect) {
        return Err(Error::ResourceLimit);
    }
    let next = match command {
        Command::Inspect => return Ok(current),
        Command::InsertAtom(value) => {
            let limit = if batch { BATCH_ATOMS } else { MAX_ATOMS };
            check_insert(value, base.model().order().len(), limit)?;
            document.edit(version, |draft| {
                draft.insert(Object::Equation(Equation::Atom(value.clone())))?;
                Ok(())
            })
        }
        Command::Undo => document.undo(version),
        Command::Redo => document.redo(version),
    }
    .map_err(model_error)?;
    state(&next)
}

pub(super) fn restore(document: &Document, snapshot: &Checkpoint) -> Result<DocumentState, Error> {
    if snapshot.atoms.len() > MAX_ATOMS {
        return Err(Error::ResourceLimit);
    }
    let mut objects = Vec::new();
    objects
        .try_reserve_exact(snapshot.atoms.len())
        .map_err(|_| Error::ResourceLimit)?;
    for value in &snapshot.atoms {
        if value.is_empty() {
            return Err(Error::Corrupt);
        }
        if value.len() > MAX_ATOM_BYTES {
            return Err(Error::ResourceLimit);
        }
        objects.push(Object::Equation(Equation::Atom(value.clone())));
    }
    let restored = document
        .restore_insertions(snapshot.revision, snapshot.cursor, objects)
        .map_err(|error| match error {
            ModelError::InvalidPosition { .. } | ModelError::StaleRevision { .. } => Error::Corrupt,
            ModelError::WrongDocument => Error::Conflict,
            _ => model_error(error),
        })?;
    state(&restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command::{InsertAtom, Inspect, Redo, Undo};
    use eoc::model::Model;

    #[test]
    fn failed_commands_do_not_consume_a_revision_or_redo() {
        let doc = Document::new(Model::default()).unwrap();
        for command in [Undo, Redo, InsertAtom(String::new())] {
            assert!(matches!(
                execute(&doc, 0, &command, false),
                Err(Error::Conflict)
            ));
        }
        let value = "±".repeat(MAX_ATOM_BYTES / 2);
        let inserted = execute(&doc, 0, &InsertAtom(value.clone()), false).unwrap();
        assert_eq!(inserted.last.as_ref(), Some(&value));
        let empty = execute(&doc, 1, &Undo, false).unwrap();
        assert_eq!(
            empty,
            DocumentState {
                revision: 2,
                count: 0,
                last: None
            }
        );
        for command in [Inspect, Undo, Redo, InsertAtom("1".into())] {
            assert!(matches!(
                execute(&doc, 1, &command, false),
                Err(Error::StaleRevision)
            ));
        }
        let too_long = InsertAtom(format!("{value}0"));
        assert!(matches!(
            execute(&doc, 2, &too_long, false),
            Err(Error::ResourceLimit)
        ));
        assert_eq!(execute(&doc, 2, &Inspect, false).unwrap(), empty);
        assert_eq!(
            execute(&doc, 2, &Redo, false).unwrap(),
            DocumentState {
                revision: 3,
                ..inserted
            }
        );
    }

    #[test]
    fn a_write_names_the_calculation_and_the_linked_book_it_read() {
        let mut model = Model::default();
        let key = model.record_external(None).unwrap();
        let doc = Document::new(model).unwrap();
        let read = |snapshot: &Snapshot| Inputs {
            calculation: snapshot.version().calculation,
            external: snapshot.version().external,
        };
        let first = doc.snapshot().unwrap();
        check_inputs(&doc, Some(read(&first))).unwrap();
        let linked = doc
            .update_external(first.version(), &key, vec![1].into())
            .unwrap();
        assert_ne!(read(&linked).external, read(&first).external);
        let round = doc.begin_calculation(linked.version()).unwrap();
        let computed = doc.publish_calculation(round, []).unwrap();
        assert_ne!(read(&computed).calculation, read(&linked).calculation);
        for old in [&first, &linked] {
            assert!(matches!(
                check_inputs(&doc, Some(read(old))),
                Err(Error::StaleRevision)
            ));
        }
        check_inputs(&doc, Some(read(&computed))).unwrap();
        check_inputs(&doc, None).unwrap();
    }

    #[test]
    fn restored_undo_and_redo_follow_the_branch_after_the_last_insert() {
        let doc = Document::new(Model::default()).unwrap();
        let saved = Checkpoint {
            revision: 7,
            cursor: 1,
            atoms: vec!["1".into(), "2".into(), "3".into()],
        };
        let current = restore(&doc, &saved).unwrap();
        assert_eq!(
            current,
            DocumentState {
                revision: 7,
                count: 1,
                last: Some("1".into())
            }
        );
        assert!(matches!(restore(&doc, &saved), Err(Error::Conflict)));
        for (revision, command, count, last) in [
            (7, Redo, 2, "2"),
            (8, Redo, 3, "3"),
            (9, Undo, 2, "2"),
            (10, InsertAtom("4".into()), 3, "4"),
            (11, Undo, 2, "2"),
            (12, Redo, 3, "4"),
        ] {
            let next = execute(&doc, revision, &command, false).unwrap();
            assert_eq!(
                next,
                DocumentState {
                    revision: revision + 1,
                    count,
                    last: Some(last.into()),
                }
            );
        }
        assert!(matches!(
            execute(&doc, 13, &Redo, false),
            Err(Error::Conflict)
        ));
        let next = doc.snapshot().unwrap();
        let model = next.model();
        assert_eq!(model.order().len(), 3);
        for (&id, atom) in model.order().iter().zip(["1", "2", "4"]) {
            assert_eq!(
                model.object(id).unwrap(),
                &Object::Equation(Equation::Atom(atom.into()))
            );
        }
    }

    #[test]
    fn corrupt_and_oversized_checkpoints_leave_a_fresh_target() {
        let doc = Document::new(Model::default()).unwrap();
        for (revision, cursor, atoms) in [
            (2, 2, vec!["1".into()]),
            (1, 1, vec!["1".into(), "2".into()]),
            (4, 1, vec!["1".into(), "2".into()]),
            (3, 1, vec!["1".into(), String::new()]),
            (2, 0, vec![]),
        ] {
            let snapshot = Checkpoint {
                revision,
                cursor,
                atoms,
            };
            assert!(matches!(restore(&doc, &snapshot), Err(Error::Corrupt)));
        }
        for atoms in [
            vec!["1".repeat(MAX_ATOM_BYTES + 1)],
            vec!["0".into(); MAX_ATOMS + 1],
        ] {
            let snapshot = Checkpoint {
                revision: atoms.len() as u64,
                cursor: atoms.len(),
                atoms,
            };
            assert!(matches!(
                restore(&doc, &snapshot),
                Err(Error::ResourceLimit)
            ));
        }
        let snapshot = Checkpoint {
            revision: u64::MAX,
            cursor: 1,
            atoms: vec!["1".into()],
        };
        let final_state = restore(&doc, &snapshot).unwrap();
        assert!(matches!(
            execute(&doc, u64::MAX, &Undo, false),
            Err(Error::ResourceLimit)
        ));
        assert_eq!(
            execute(&doc, u64::MAX, &Inspect, false).unwrap(),
            final_state
        );
    }

    #[test]
    fn document_and_batch_atom_limits_allow_replacing_an_undone_atom() {
        for (batch, limit) in [(true, BATCH_ATOMS), (false, MAX_ATOMS)] {
            let doc = Document::new(Model::default()).unwrap();
            let insert = InsertAtom("1".into());
            for revision in 0..limit as u64 {
                let result = execute(&doc, revision, &insert, batch).unwrap();
                assert_eq!(result.revision, revision + 1);
                assert_eq!(result.count, revision as usize + 1);
            }
            let revision = limit as u64;
            assert!(matches!(
                execute(&doc, revision, &insert, batch),
                Err(Error::ResourceLimit)
            ));
            assert_eq!(
                execute(&doc, revision, &Inspect, batch).unwrap().count,
                limit
            );
            execute(&doc, revision, &Undo, batch).unwrap();
            let branch = execute(&doc, revision + 1, &InsertAtom("2".into()), batch).unwrap();
            assert_eq!(branch.count, limit);
            assert_eq!(branch.last.as_deref(), Some("2"));
            assert!(matches!(
                execute(&doc, revision + 2, &Redo, batch),
                Err(Error::Conflict)
            ));
        }
    }

    #[test]
    fn batch_writes_stop_at_the_revision_limit_and_inspection_remains_available() {
        let doc = Document::new(Model::default()).unwrap();
        let insert = InsertAtom("0".into());
        execute(&doc, 0, &insert, true).unwrap();
        for revision in 1..BATCH_REVISIONS {
            let command = if revision % 2 == 1 { Undo } else { Redo };
            let current = execute(&doc, revision, &command, true).unwrap();
            assert_eq!(current.revision, revision + 1);
        }
        for command in [insert, Undo, Redo] {
            assert!(matches!(
                execute(&doc, BATCH_REVISIONS, &command, true),
                Err(Error::ResourceLimit)
            ));
        }
        assert_eq!(
            execute(&doc, BATCH_REVISIONS, &Inspect, true).unwrap(),
            DocumentState {
                revision: BATCH_REVISIONS,
                count: 0,
                last: None
            }
        );
    }
}
