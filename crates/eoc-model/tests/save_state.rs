use std::sync::Arc;

use eoc_model::{
    CalculatedValue::Number, Cell, CellAddress, Document, Model, ModelError, Object, Table,
};

const FIRST: &[u8] = b"1";
const SECOND: &[u8] = b"2";

fn text(value: &str) -> Object {
    Object::Paragraph(value.into())
}

#[test]
fn undo_returns_to_the_saved_content_under_a_new_revision() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(text("a"))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let opened = doc.save_state()?;
    assert!(!opened.modified);
    assert_eq!(opened.content, opened.saved_content);
    assert_eq!(opened.saved, start.version());

    let saved = doc.edit(start.version(), |tx| tx.replace(id, text("b")))?;
    assert!(doc.save_state()?.modified);
    doc.mark_saved(&saved)?;
    let later = doc.edit(saved.version(), |tx| tx.replace(id, text("c")))?;
    let state = doc.save_state()?;
    assert!(state.modified);
    assert_eq!(state.version, later.version());
    assert_eq!(state.saved, saved.version());
    assert_eq!(state.saved_content, saved.content_id());

    let back = doc.undo(later.version())?;
    let state = doc.save_state()?;
    assert!(!state.modified);
    assert_eq!(state.version, back.version());
    assert_eq!(state.version.revision, 3);
    assert_eq!(state.saved.revision, 1);
    assert_eq!(state.content, state.saved_content);
    Ok(())
}

#[test]
fn a_commit_survives_an_external_refresh_that_happened_while_writing() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(text("a"))?;
    let key = model.record_external(Some(Arc::from(FIRST)))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let written = doc.edit(start.version(), |tx| tx.replace(id, text("b")))?;
    let refreshed = doc.update_external(written.version(), &key, SECOND.into())?;
    assert!(matches!(
        doc.mark_saved(&written),
        Err(ModelError::StaleExternal { .. })
    ));
    doc.check_commit(&written)?;
    doc.record_commit(&written)?;
    let state = doc.save_state()?;
    assert_eq!(state.saved, written.version());
    assert_eq!(state.version, refreshed.version());
    assert!(state.modified);

    doc.record_commit(&refreshed)?;
    assert!(!doc.save_state()?.modified);
    assert!(doc.record_commit(&written).is_err());
    assert_eq!(doc.save_state()?.saved, refreshed.version());

    let other = Document::new(Model::default())?.snapshot()?;
    assert_eq!(doc.record_commit(&other), Err(ModelError::WrongDocument));
    let locked = Document::new_read_only(Model::default())?;
    assert_eq!(
        locked.check_commit(&locked.snapshot()?),
        Err(ModelError::ReadOnly)
    );
    Ok(())
}

#[test]
fn calculation_waiting_to_be_written_is_separate_from_edits() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut sheet = Table::new(1, 2).unwrap();
    sheet
        .set(
            0,
            0,
            Cell {
                text: "=1+1".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let table = model.insert(Object::Table(sheet))?;
    let cell = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    assert!(!doc.unwritten_calculation()?.any());

    let first = doc.publish_calculation(
        doc.begin_calculation(start.version())?,
        [(cell, Number(2.0))],
    )?;
    let waiting = doc.unwritten_calculation()?;
    assert!(waiting.results && !waiting.pending_formulas && !waiting.recalculate_on_load);
    assert_eq!(waiting.version, first.version());
    assert!(!doc.save_state()?.modified);

    let second = doc.publish_calculation(
        doc.begin_calculation(first.version())?,
        [(cell, Number(3.0))],
    )?;
    doc.record_commit(&first)?;
    assert!(doc.unwritten_calculation()?.results);
    doc.record_commit(&second)?;
    assert!(!doc.unwritten_calculation()?.any());

    let mut round = doc.begin_calculation(second.version())?;
    round.set_recalculate_on_load(true);
    let flagged = doc.publish_calculation(round, [])?;
    let waiting = doc.unwritten_calculation()?;
    assert!(waiting.recalculate_on_load && !waiting.results);
    assert_eq!(flagged.version().revision, start.version().revision);
    assert!(!doc.save_state()?.modified);
    doc.record_commit(&flagged)?;
    assert!(!doc.unwritten_calculation()?.any());
    Ok(())
}
