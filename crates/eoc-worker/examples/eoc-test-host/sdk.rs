use std::num::NonZeroU64;

use eoc::model::{
    CalculatedValue, Cell, CellAddress, CellRange, Chart, ChartKind, Document, Drawing, Equation,
    Format, Model, ModelError, Object, ObjectId, Series, Shape, Style, Table, TableError,
};
use eoc::{Layout, Session};

use super::{Case, Failure, Outcome, check, invalid};

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(914400).unwrap(),
    content_height_emu: NonZeroU64::new(685800).unwrap(),
};
const SAMPLE: &str = "示例演示文本";

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 228600,
        height_emu: 57150,
        shape,
    })
}

fn text(value: &str) -> Object {
    drawing(Shape::TextBox(value.into()))
}

fn equation() -> Object {
    Object::Equation(Equation::Fraction {
        numerator: Box::new(Equation::Atom("1".into())),
        denominator: Box::new(Equation::Atom("2".into())),
    })
}

fn sample(content: &str) -> Result<(Model, ObjectId), ModelError> {
    let mut model = Model::default();
    let id = model.insert(text(content))?;
    Ok((model, id))
}

fn rejected<T>(
    result: Result<T, ModelError>,
    expected: ModelError,
    stage: &'static str,
) -> Outcome {
    match result {
        Err(error) if error == expected => Ok(()),
        Err(error) => Err(Failure {
            stage,
            ..error.into()
        }),
        Ok(_) => Err(Failure::assertion(stage, "unexpected_success")),
    }
}

pub fn object_order(case: &Case) -> Outcome {
    let (mut model, first) = sample(SAMPLE)?;
    let second = model.insert(equation())?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let ellipse = drawing(Shape::Ellipse);
    let added = doc.edit(initial.version(), |tx| tx.insert(ellipse.clone()).map(drop))?;
    let &[_, _, third] = added.model().order() else {
        return Err(Failure::assertion("insert", "count"));
    };
    check(
        added.changes().inserted.contains(&third)
            && added.model().order() == [first, second, third],
        "insert",
        "order",
    )?;
    let [from, to]: [usize; 2] =
        serde_json::from_value(case.input["move"].clone()).map_err(|_| invalid())?;
    let ids = added.model().order();
    let selected = *ids.get(from).ok_or_else(invalid)?;
    let moved = doc.edit(added.version(), |tx| tx.move_to(selected, to))?;
    let positions: [usize; 3] =
        serde_json::from_value(case.observe["order"].clone()).map_err(|_| invalid())?;
    let expected = positions.map(|i| ids.get(i).copied());
    check(
        moved.model().order().iter().copied().map(Some).eq(expected),
        "move",
        "order",
    )?;
    let index: usize =
        serde_json::from_value(case.failure["input"]["index"].clone()).map_err(|_| invalid())?;
    rejected(
        doc.edit(moved.version(), |tx| tx.move_to(first, index)),
        ModelError::InvalidPosition {
            index,
            len: ids.len(),
        },
        "move",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == moved.version() && current.model().order() == moved.model().order(),
        "move",
        "mutated_on_error",
    )?;
    let undo = doc.undo(current.version())?;
    check(
        undo.model().order() == added.model().order(),
        "undo",
        "order",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        redo.model().order() == moved.model().order()
            && redo.model().object(first)? == &text(SAMPLE)
            && redo.model().object(second)? == &equation()
            && redo.model().object(third)? == &ellipse,
        "redo",
        "object_identity",
    )
}

pub fn view_versions(case: &Case) -> Outcome {
    let (model, id) = sample(SAMPLE)?;
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let layout = Layout {
        content_width_emu: serde_json::from_value(case.before["width_emu"].clone())
            .map_err(|_| invalid())?,
        ..LAYOUT
    };
    let mut view = session.attach_view(key, layout)?;
    let peer = session.attach_view(key, layout)?;
    let initial = session.bind_view(&view)?;
    check(session.is_current(&view, &initial)?, "bind", "initial")?;
    view.set_layout(Layout {
        content_width_emu: serde_json::from_value(case.input["resize_emu"].clone())
            .map_err(|_| invalid())?,
        ..LAYOUT
    });
    check(
        !session.is_current(&view, &initial)?
            && session.is_current(&peer, &initial)?
            && peer.layout() == layout,
        "resize",
        "layout",
    )?;
    let resized = session.bind_view(&view)?;
    check(session.is_current(&view, &resized)?, "resize", "new_layout")?;
    let resources = session.resources_changed()?;
    let fresh = session.bind_view(&view)?;
    check(
        !session.is_current(&view, &resized)?
            && !session.is_current(&peer, &initial)?
            && session.is_current(&view, &fresh)?
            && fresh.resources() == resources,
        "resources",
        "stale",
    )?;
    let update = session
        .document(key)?
        .edit(fresh.snapshot().version(), |tx| tx.replace(id, equation()))?;
    let latest = session.bind_view(&view)?;
    check(
        !session.is_current(&view, &fresh)?
            && session.is_current(&view, &latest)?
            && latest.snapshot().version() == update.version(),
        "edit",
        "stale",
    )?;
    session.close(key)?;
    rejected(
        session.is_current(&view, &latest),
        ModelError::WrongDocument,
        "closed",
    )
}

pub fn composition(case: &Case) -> Outcome {
    let original = case.before["text_box"].as_str().ok_or_else(invalid)?;
    let (model, id) = sample(original)?;
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let doc = session.document(key)?;
    let mut editor = session.attach_view(key, LAYOUT)?;
    let peer = session.attach_view(key, LAYOUT)?;
    editor.set_focused(true);
    let initial = doc.snapshot()?;
    let target = eoc::EditTarget::Object(id);
    session.select_text(
        &mut editor,
        initial.version(),
        target,
        eoc::Position::Utf8(0),
        eoc::SelectMode::Replace,
    )?;
    session.select_text(
        &mut editor,
        initial.version(),
        target,
        eoc::Position::Utf8(original.len()),
        eoc::SelectMode::Extend,
    )?;
    let first_composition = session.begin_composition(&mut editor, initial.version())?;
    let [first, second] = case.input["candidates"]
        .as_array()
        .ok_or_else(invalid)?
        .as_slice()
    else {
        return Err(invalid());
    };
    let first = first.as_str().ok_or_else(invalid)?;
    let second = second.as_str().ok_or_else(invalid)?;
    if first.is_empty() || second.is_empty() || first == second {
        return Err(invalid());
    }
    for candidate in [first, second] {
        session.update_composition(&mut editor, first_composition, candidate)?;
        check(
            editor.preedit() == Some(candidate)
                && peer.preedit().is_none()
                && doc.snapshot()?.version() == initial.version(),
            "preedit",
            "isolation",
        )?;
    }
    session.cancel_composition(&mut editor, first_composition)?;
    rejected(
        session.commit_composition(&mut editor, first_composition, second),
        ModelError::StaleComposition,
        "late_commit",
    )?;
    check(
        editor.preedit().is_none() && !doc.is_modified()? && editor.selection() == Some(id),
        "cancel",
        "mutation",
    )?;
    rejected(
        doc.undo(initial.version()),
        ModelError::NothingToUndo,
        "cancel",
    )?;
    let next = session.begin_composition(&mut editor, initial.version())?;
    session.update_composition(&mut editor, next, second)?;
    let committed = session.commit_composition(&mut editor, next, second)?;
    rejected(
        session.commit_composition(&mut editor, next, second),
        ModelError::StaleComposition,
        "duplicate_end",
    )?;
    check(
        committed.model().object(id)? == &text(second)
            && case.observe["edits"] == committed.version().revision
            && peer.preedit().is_none()
            && editor.preedit().is_none(),
        "commit",
        "text",
    )?;
    let undone = doc.undo(committed.version())?;
    check(
        undone.model().object(id)? == &text(original) && !doc.is_modified()?,
        "undo",
        "original",
    )?;
    rejected(
        doc.undo(undone.version()),
        ModelError::NothingToUndo,
        "undo_again",
    )
}

pub fn selection() -> Outcome {
    let mut session = Session::default();
    let (model, id) = sample(SAMPLE)?;
    let (other, foreign) = sample(SAMPLE)?;
    let key = session.add_document(model, None)?;
    let second = session.add_document(other, None)?;
    let mut view = session.attach_view(key, LAYOUT)?;
    let peer = session.attach_view(key, LAYOUT)?;
    let mut outside = session.attach_view(second, LAYOUT)?;
    view.set_focused(true);
    session.select(&mut view, Some(id))?;
    session.select(&mut outside, Some(foreign))?;
    rejected(
        session.select(&mut view, Some(foreign)),
        ModelError::MissingObject(foreign),
        "foreign",
    )?;
    check(
        view.focused()
            && view.selection() == Some(id)
            && !peer.focused()
            && peer.selection().is_none()
            && !outside.focused()
            && outside.selection() == Some(foreign)
            && session.document(key)?.snapshot()?.version().revision == 0
            && session.document(second)?.snapshot()?.version().revision == 0,
        "select",
        "isolation",
    )
}

pub fn style_history(case: &Case) -> Outcome {
    let (mut model, id) = sample(SAMPLE)?;
    let parent = model.insert_style(Style::default())?;
    let original = Format {
        italic: Some(
            case.before["style"]["italic"]
                .as_bool()
                .ok_or_else(invalid)?,
        ),
        ..Format::default()
    };
    let child = model.insert_style(Style {
        parent: Some(parent),
        format: original.clone(),
    })?;
    model.set_style(id, Some(child))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let bold = case.input["bold"].as_bool().ok_or_else(invalid)?;
    let changed = doc.edit(initial.version(), |tx| {
        tx.update_style(
            parent,
            Style {
                parent: None,
                format: Format {
                    bold: Some(bold),
                    ..Format::default()
                },
            },
        )
    })?;
    let expected = Format {
        bold: Some(
            case.observe["resolved"]["bold"]
                .as_bool()
                .ok_or_else(invalid)?,
        ),
        italic: Some(
            case.observe["resolved"]["italic"]
                .as_bool()
                .ok_or_else(invalid)?,
        ),
        ..Format::default()
    };
    check(
        changed.model().object_style(id)? == Some(child)
            && changed.model().resolve_style(child)? == expected
            && changed.changes().invalidated.contains(&id),
        "style",
        "inheritance",
    )?;
    rejected(
        doc.edit(changed.version(), |tx| tx.remove_style(parent)),
        ModelError::StyleInUse(parent),
        "remove_parent",
    )?;
    check(
        changed.version() == doc.snapshot()?.version(),
        "remove_parent",
        "revision",
    )?;
    let undo = doc.undo(changed.version())?;
    check(
        undo.model().resolve_style(child)? == original,
        "undo",
        "style",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        redo.model().resolve_style(child)? == expected,
        "redo",
        "style",
    )
}

pub fn clipboard(case: &Case) -> Outcome {
    let original = case.before["text_box"].as_str().ok_or_else(invalid)?;
    let (model, object) = sample(original)?;
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let other = session.add_document(Model::default(), None)?;
    session.set_clipboard_source(key, object)?;
    rejected(
        session.set_clipboard_source(other, object),
        ModelError::MissingObject(object),
        "foreign_copy",
    )?;
    let doc = session.document(key)?;
    let (copy, source) = session
        .clipboard_source()
        .ok_or(Failure::assertion("copy", "empty"))?;
    let changed = doc.edit(copy.version(), |tx| tx.replace(object, equation()))?;
    rejected(
        doc.edit(copy.version(), |tx| tx.remove(source).map(drop)),
        ModelError::StaleRevision {
            expected: copy.version().revision,
            actual: changed.version().revision,
        },
        "cut",
    )?;
    let current = doc.snapshot()?;
    check(
        source == object
            && copy.model().object(source)? == &text(original)
            && current.version() == changed.version()
            && current.model().object(object)? == &equation(),
        "cut",
        "source_mutation",
    )?;
    session.close(other)?;
    check(
        session.clipboard_source().is_some(),
        "close_peer",
        "lost_copy",
    )?;
    session.close(key)?;
    check(
        session.clipboard_source().is_none(),
        "close_source",
        "retained_copy",
    )
}

fn pair(data: &serde_json::Value) -> Result<[i32; 2], Failure> {
    serde_json::from_value(data.clone()).map_err(|_| invalid())
}

fn values([a, b]: [i32; 2]) -> Result<Table, TableError> {
    let mut table = Table::new(2, 1)?;
    for (row, value) in [(0, a), (1, b)] {
        table.set(
            row,
            0,
            Cell {
                text: value.to_string(),
                ..Cell::default()
            },
        )?;
    }
    Ok(table)
}

pub fn chart_query(case: &Case) -> Outcome {
    let mut model = Model::default();
    let cells = pair(&case.input["cells"])?;
    let source = model.insert(Object::Table(values(cells)?))?;
    let range = CellRange {
        table: source,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 1,
    };
    let chart = Object::Chart(Chart::new(
        case.input["title"].as_str().ok_or_else(invalid)?.into(),
        vec![Series::new(
            case.input["series"].as_str().ok_or_else(invalid)?.into(),
            ChartKind::Line,
            range,
        )],
    ));
    let id = model.insert(chart.clone())?;
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let editor = session.attach_view(key, LAYOUT)?;
    let peer = session.attach_view(key, LAYOUT)?;
    let bound = session.bind_view(&editor)?;
    let doc = session.document(key)?;
    let initial = bound.snapshot();
    check(
        initial.model().object(id)? == &chart
            && initial.model().dependents(source)?.eq([id])
            && initial
                .model()
                .object(id)?
                .relations()
                .map(|r| r.target())
                .eq([source]),
        "query",
        "series",
    )?;
    rejected(
        doc.edit(initial.version(), |tx| tx.remove(source).map(drop)),
        ModelError::ObjectInUse {
            target: source,
            source: id,
        },
        "remove_source",
    )?;
    let update = pair(&case.input["update"])?;
    let next = Object::Table(values(update)?);
    let changed = doc.edit(initial.version(), |tx| tx.replace(source, next.clone()))?;
    let updated = session.bind_view(&peer)?;
    let before = initial.chart_data(id)?;
    let after = updated.snapshot().chart_data(id)?;
    check(
        before.version == initial.version()
            && after.version == changed.version()
            && before.series.len() == 1
            && after.series.len() == 1
            && before.series[0].values == cells.map(|n| Some(f64::from(n)))
            && after.series[0].values == update.map(|n| Some(f64::from(n)))
            && after.series[0].name == case.input["series"]
            && changed.changes().invalidated.contains(&id)
            && changed.changes().cells.contains(&CellAddress {
                table: source,
                row: 1,
                column: 0,
            })
            && updated.snapshot().version() == changed.version()
            && updated.snapshot().model().object(id)? == &chart
            && updated.snapshot().model().object(source)? == &next
            && initial.model().object(source)? == &Object::Table(values(cells)?),
        "update",
        "linked_views",
    )
}

pub fn save_point(case: &Case) -> Outcome {
    let (model, id) = sample(SAMPLE)?;
    let doc = Document::new(model)?;
    let other = Document::new(Model::default())?;
    let start = doc.snapshot()?;
    let first = doc.edit(start.version(), |tx| tx.replace(id, equation()))?;
    let second = doc.edit(first.version(), |tx| {
        tx.replace(id, drawing(Shape::Rectangle))
    })?;
    let saved = [&start, &first, &second];
    let revision: usize =
        serde_json::from_value(case.input["mark_saved"].clone()).map_err(|_| invalid())?;
    doc.mark_saved(saved.get(revision).ok_or_else(invalid)?)?;
    check(
        case.observe["modified"][0] == doc.is_modified()?
            && case.observe["saved_revision"] == doc.saved_revision()?,
        "late_save",
        "modified",
    )?;
    rejected(
        doc.mark_saved(&start),
        ModelError::StaleRevision {
            expected: 0,
            actual: 1,
        },
        "older_save",
    )?;
    rejected(
        doc.mark_saved(&other.snapshot()?),
        ModelError::WrongDocument,
        "foreign_save",
    )?;
    let undo = doc.undo(second.version())?;
    check(
        case.observe["modified"][1] == doc.is_modified()?
            && undo.content_id() == first.content_id(),
        "undo",
        "save_point",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        case.observe["modified"][2] == doc.is_modified()?
            && case.observe["saved_revision"] == doc.saved_revision()?
            && redo.content_id() == second.content_id(),
        "redo",
        "save_point",
    )
}

pub fn snapshot() -> Outcome {
    let (model, id) = sample(SAMPLE)?;
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let bound = session.bind(key, LAYOUT)?;
    let doc = session.document(key)?;
    let edited = doc.edit(bound.snapshot().version(), |tx| tx.replace(id, equation()))?;
    rejected(
        doc.edit(edited.version(), |tx| {
            tx.remove(id)?;
            tx.move_to(id, 0)
        }),
        ModelError::MissingObject(id),
        "abort",
    )?;
    let current = doc.snapshot()?;
    check(
        bound.snapshot().model().object(id)? == &text(SAMPLE)
            && current.model().object(id)? == &equation()
            && current.version() == edited.version()
            && doc.saved_revision()? == 0
            && doc.is_modified()?,
        "abort",
        "snapshot_mutation",
    )
}

pub fn batch(case: &Case) -> Outcome {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(2, 1)?))?;
    let doc = Document::new(model)?;
    let a = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let b = CellAddress { row: 1, ..a };
    let initial = doc.snapshot()?;
    let inputs = pair(&case.input["calculate"])?;
    let results = [
        (a, CalculatedValue::Number(inputs[0].into())),
        (b, CalculatedValue::Number(inputs[1].into())),
    ];
    let expected = pair(&case.observe["published"])?;
    let calc = doc.begin_calculation(initial.version())?;
    let published = doc.publish_calculation(calc, results.clone())?;
    check(
        published.result(a) == Some(&CalculatedValue::Number(expected[0].into()))
            && published.result(b) == Some(&CalculatedValue::Number(expected[1].into()))
            && initial.result(a).is_none()
            && initial.result(b).is_none(),
        "publish",
        "cells",
    )?;
    let pending = doc.begin_calculation(published.version())?;
    let reset = doc.invalidate_external(published.version())?;
    rejected(
        doc.publish_calculation(pending, results.clone()),
        ModelError::StaleExternal {
            expected: 0,
            actual: 1,
        },
        "external",
    )?;
    check(
        reset.result(a).is_none()
            && reset.result(b).is_none()
            && reset.changes().cells.iter().copied().eq([a, b]),
        "external",
        "invalidation",
    )?;
    let pending = doc.begin_calculation(reset.version())?;
    let supplied = Object::Table(values(inputs)?);
    let edited = doc.edit(reset.version(), |tx| tx.replace(table, supplied.clone()))?;
    rejected(
        doc.publish_calculation(pending, results),
        ModelError::StaleRevision {
            expected: 0,
            actual: 1,
        },
        "concurrent_edit",
    )?;
    let pending = doc.begin_calculation(edited.version())?;
    rejected(
        doc.publish_calculation(
            pending,
            [
                (a, CalculatedValue::Number(2.0)),
                (a, CalculatedValue::Blank),
            ],
        ),
        ModelError::DuplicateCell(a),
        "duplicate",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == edited.version()
            && current.model().object(table)? == &supplied
            && current.result(a).is_none()
            && current.result(b).is_none(),
        "reject",
        "partial_result",
    )
}

pub fn conditional_edit(case: &Case) -> Outcome {
    let mut model = Model::default();
    let table = model.insert(Object::Table(values(pair(&case.before["cells"])?)?))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let proposal = Object::Table(values(pair(&case.input["proposed"])?)?);
    let concurrent = Object::Table(values(pair(&case.input["interleaved"])?)?);
    let changed = doc.edit(base.version(), |tx| tx.replace(table, concurrent.clone()))?;
    rejected(
        doc.edit(base.version(), |tx| tx.replace(table, proposal.clone())),
        ModelError::StaleRevision {
            expected: 0,
            actual: 1,
        },
        "stale_write",
    )?;
    let after = doc.snapshot()?;
    check(
        after.version() == changed.version()
            && after.model().object(table)? == &concurrent
            && base.model().object(table)?
                == &Object::Table(values(pair(&case.observe["snapshot"])?)?),
        "stale_write",
        "partial_write",
    )?;
    let applied = doc.edit(after.version(), |tx| tx.replace(table, proposal.clone()))?;
    check(
        applied.model().object(table)? == &proposal
            && case.observe["changed_cells"] == applied.changes().cells.len(),
        "apply",
        "cells",
    )?;
    let reverted = doc.undo(applied.version())?;
    check(
        reverted.model().object(table)? == &Object::Table(values(pair(&case.observe["undo"])?)?),
        "undo",
        "atomicity",
    )
}
