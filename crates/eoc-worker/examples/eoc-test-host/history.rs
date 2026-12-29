use eoc::model::{
    BatchEdit, Capability, Cell, CellAddress, CellRange, DiagnosticKind, Document, Format,
    Location, Model, ModelError, Object, Snapshot, Style, StyleId, Table,
};
use eoc::{EditTarget, Position, SelectMode, Session, View};
use serde_json::{Value, json};

use super::{Case, Failure, Outcome, check, editing::paragraph, invalid};

fn nonempty(value: &Value) -> Result<&str, Failure> {
    value.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)
}

fn type_run(
    session: &Session,
    view: &mut View,
    mut current: Snapshot,
    input: &Value,
) -> Result<Snapshot, Failure> {
    let keys = input
        .as_array()
        .filter(|v| v.len() >= 2)
        .ok_or_else(invalid)?;
    let doc = session.document(view.document())?;
    for key in keys {
        let next = session.type_text(view, current.version(), nonempty(key)?)?;
        check(
            next.previous_version() == current.version()
                && next.version().revision == current.version().revision + 1
                && next.content_id() != current.content_id()
                && doc.snapshot()?.version() == next.version()
                && doc.can_undo(next.version())?
                && !doc.can_redo(next.version())?
                && doc.is_modified()?,
            "typing",
            "revision",
        )?;
        current = next;
    }
    Ok(current)
}

pub fn typing_history(case: &Case) -> Outcome {
    if case.failure["input"] != "redo_after_branch"
        || case.failure["reject"] != "NothingToRedo"
        || case.failure["keep"] != "text_and_carets"
    {
        return Err(invalid());
    }
    let (session, mut view, target) = paragraph(case)?;
    let doc = session.document(view.document())?;
    let start = doc.snapshot()?;
    let caret = serde_json::from_value(case.input["caret_utf8"].clone()).map_err(|_| invalid())?;
    session.select_text(
        &mut view,
        start.version(),
        target,
        Position::Utf8(caret),
        SelectMode::Replace,
    )?;
    let saved = type_run(
        &session,
        &mut view,
        start.clone(),
        &case.input["before_save"],
    )?;
    doc.mark_saved(&saved)?;
    check(
        case.observe["saved_revision"] == saved.version().revision
            && doc.saved_revision()? == saved.version().revision
            && !doc.is_modified()?,
        "save",
        "save_point",
    )?;
    let typed = type_run(
        &session,
        &mut view,
        saved.clone(),
        &case.input["after_save"],
    )?;
    check(
        case.observe["text"] == target.text(typed.model())?,
        "typing",
        "text",
    )?;

    let undo = doc.undo(typed.version())?;
    check(
        undo.content_id() == saved.content_id()
            && case.observe["undo"] == target.text(undo.model())?
            && case.observe["modified_after_undo"] == doc.is_modified()?
            && !doc.needs_write(&undo)?
            && doc.can_undo(undo.version())?
            && doc.can_redo(undo.version())?,
        "undo",
        "save_point",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        redo.content_id() == typed.content_id()
            && case.observe["text"] == target.text(redo.model())?
            && doc.is_modified()?
            && !doc.can_redo(redo.version())?,
        "redo",
        "text",
    )?;
    let back = doc.undo(redo.version())?;
    let branch = session.type_text(&mut view, back.version(), nonempty(&case.input["branch"])?)?;
    let ranges = session.text_ranges(&view)?;
    check(
        case.observe["branch"] == target.text(branch.model())?
            && branch.content_id() != typed.content_id()
            && doc.is_modified()?
            && !doc.can_redo(branch.version())?
            && doc.redo(branch.version()).err() == Some(ModelError::NothingToRedo),
        "branch",
        "redo",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == branch.version()
            && current.content_id() == branch.content_id()
            && case.observe["branch"] == target.text(current.model())?
            && session.text_ranges(&view)? == ranges,
        "branch",
        "mutated_on_error",
    )?;
    let restored = doc.undo(current.version())?;
    check(
        restored.content_id() == saved.content_id()
            && doc.saved_revision()? == saved.version().revision
            && !doc.is_modified()?,
        "undo_branch",
        "save_point",
    )?;
    let original = doc.undo(restored.version())?;
    check(
        original.content_id() == start.content_id()
            && case.before["text"] == target.text(original.model())?
            && doc.is_modified()?
            && !doc.can_undo(original.version())?,
        "undo_typing",
        "original",
    )
}

fn grid(
    rows: u32,
    protected: u32,
    prefix: &str,
    style: Option<StyleId>,
) -> Result<Object, Failure> {
    let mut table = Table::new(rows, 1)?;
    for row in 0..rows {
        let (prefix, style) = if row == protected {
            ("", None)
        } else {
            (prefix, style)
        };
        table.set(
            row,
            0,
            Cell {
                text: format!("{prefix}{row}"),
                style,
                ..Cell::default()
            },
        )?;
    }
    Ok(Object::Table(table))
}

pub fn atomic_batch(case: &Case) -> Outcome {
    let rows: u32 = serde_json::from_value(case.before["cells"].clone()).map_err(|_| invalid())?;
    let protected: u32 =
        serde_json::from_value(case.before["protected_row"].clone()).map_err(|_| invalid())?;
    if rows != 1000
        || protected != 998
        || case.failure["reject"] != json!(["Restricted", "StaleRevision"])
        || case.failure["keep"] != "cells_and_history"
        || case.observe["undo"] != "original"
    {
        return Err(invalid());
    }
    let mut model = Model::default();
    let original = grid(rows, protected, "", None)?;
    let table = model.insert(original.clone())?;
    let style = model.insert_style(Style {
        parent: None,
        format: Format {
            bold: Some(case.input["bold"].as_bool().ok_or_else(invalid)?),
            ..Format::default()
        },
    })?;
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(CellRange {
            table,
            first_row: protected,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        }),
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let address = |row| CellAddress {
        table,
        row,
        column: 0,
    };
    let prefix = nonempty(&case.input["prefix"])?;
    let insert = |row| BatchEdit::Text {
        target: EditTarget::Cell(address(row)),
        bytes: 0..0,
        value: prefix,
    };
    let mut edits: Vec<_> = (0..=protected).map(insert).collect();
    if case.failure["input"]["item"] != edits.len()
        || case.failure["input"]["expected_revision"] != start.version().revision
    {
        return Err(invalid());
    }
    let denied = ModelError::Restricted {
        object: Some(table),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    };
    check(
        doc.edit_batch(start.version(), &edits).err() == Some(denied),
        "protected",
        "permission",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == start.version()
            && current.content_id() == start.content_id()
            && current.model().object(table)? == &original
            && !doc.is_modified()?
            && !doc.can_undo(current.version())?
            && !doc.can_redo(current.version())?,
        "protected",
        "partial_write",
    )?;

    *edits.last_mut().ok_or_else(invalid)? = insert(rows - 1);
    let writable = (0..rows).filter(|&row| row != protected);
    edits.extend(writable.clone().map(|row| BatchEdit::Style {
        target: EditTarget::Cell(address(row)),
        style: Some(style),
    }));
    let applied = doc.edit_batch(start.version(), &edits)?;
    let expected = grid(
        rows,
        protected,
        nonempty(&case.observe["prefix"])?,
        Some(style),
    )?;
    check(
        case.observe["edits"] == applied.version().revision
            && applied.previous_version() == start.version()
            && case.observe["changed_cells"] == applied.changes().cells.len()
            && applied
                .changes()
                .cells
                .iter()
                .copied()
                .eq(writable.map(address))
            && applied.model().object(table)? == &expected
            && applied.model().resolve_style(style)?.bold == case.observe["bold"].as_bool()
            && start.model().object(table)? == &original
            && doc.is_modified()?,
        "apply",
        "cells_or_style",
    )?;
    let undo = doc.undo(applied.version())?;
    check(
        undo.content_id() == start.content_id()
            && undo.model().object(table)? == &original
            && !doc.is_modified()?
            && !doc.can_undo(undo.version())?
            && doc.can_redo(undo.version())?,
        "undo",
        "atomicity",
    )?;
    let stale = ModelError::StaleRevision {
        expected: start.version().revision,
        actual: undo.version().revision,
    };
    check(
        doc.edit_batch(start.version(), &edits).err() == Some(stale),
        "stale_write",
        "revision",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == undo.version()
            && current.content_id() == undo.content_id()
            && current.model().object(table)? == &original
            && !doc.is_modified()?
            && !doc.can_undo(undo.version())?
            && doc.can_redo(undo.version())?,
        "stale_write",
        "cells_or_history",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        redo.content_id() == applied.content_id()
            && redo.model().object(table)? == &expected
            && !doc.can_redo(redo.version())?,
        "redo",
        "atomicity",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn history_replays_check_both_results_and_rejections() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let typing = cases
            .iter_mut()
            .find(|c| c.id == "sdk.typing_history")
            .ok_or_else(invalid)?;
        typing_history(typing)?;
        typing.observe["branch"] = typing.observe["undo"].clone();
        assert_eq!(typing_history(typing).unwrap_err().stage, "branch");
        typing.failure["reject"] = json!("NothingToUndo");
        assert_eq!(typing_history(typing).unwrap_err().stage, "manifest");

        let batch = cases
            .iter_mut()
            .find(|c| c.id == "sdk.atomic_batch")
            .ok_or_else(invalid)?;
        atomic_batch(batch)?;
        batch.input["bold"] = json!(false);
        assert_eq!(atomic_batch(batch).unwrap_err().stage, "apply");
        batch.failure["input"]["item"] = json!(998);
        assert_eq!(atomic_batch(batch).unwrap_err().stage, "manifest");
        Ok(())
    }
}
