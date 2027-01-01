use super::*;
use crate::model::{
    CalculatedValue, Capability, Cell, CellRange, DiagnosticKind, Document, Location, ObjectId,
    Style,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn grid(snapshot: &Snapshot, table: ObjectId) -> &Table {
    let Object::Table(grid) = snapshot.model().object(table).unwrap() else {
        panic!("expected a table")
    };
    grid
}

#[test]
fn compares_each_resolved_property_including_explicit_false_and_unset() -> Result<(), ModelError> {
    let mut model = Model::default();
    let format = Format {
        bold: Some(true),
        italic: None,
        font_family: Some("Sans".into()),
        font_size_hundredths_pt: NonZeroU32::new(1200),
        color_rgb: Some([10, 20, 30]),
        ..Default::default()
    };
    let base = model.insert_style(Style {
        parent: None,
        format: format.clone(),
    })?;
    let inherited = model.insert_style(Style {
        parent: Some(base),
        ..Style::default()
    })?;
    let different = model.insert_style(Style {
        parent: Some(inherited),
        format: Format {
            italic: Some(false),
            font_size_hundredths_pt: NonZeroU32::new(1400),
            ..Format::default()
        },
    })?;
    let paragraph = model.insert(Object::Paragraph("a".into()))?;
    model.set_style(paragraph, Some(base))?;
    let mut table = Table::new(1, 4).unwrap();
    for (column, style) in [inherited, different, inherited].into_iter().enumerate() {
        table
            .set(
                0,
                column as u32,
                Cell {
                    style: Some(style),
                    ..Cell::default()
                },
            )
            .unwrap();
    }
    let table = model.insert(Object::Table(table))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let version = session.document(id)?.snapshot()?.version();
    let object = EditTarget::Object(paragraph);
    let cell = |column| EditTarget::Cell(at(table, 0, column));
    let uniform = SelectionFormat::from(format);
    assert_eq!(
        session.selection_format(version, &[object, cell(0)])?,
        uniform
    );
    let expected = SelectionFormat {
        italic: Mixed::Mixed,
        font_size_hundredths_pt: Mixed::Mixed,
        ..uniform
    };
    for targets in [
        [object, cell(0), cell(1), cell(2)],
        [cell(1), cell(2), cell(0), object],
    ] {
        assert_eq!(session.selection_format(version, &targets)?, expected);
    }
    let mixed = session.selection_format(version, &[cell(3), object])?;
    assert_eq!(mixed.bold, Mixed::Mixed);
    assert_eq!(mixed.italic, Mixed::Uniform(None));
    assert_eq!(mixed.font_family, Mixed::Mixed);
    assert_eq!(mixed.color_rgb, Mixed::Mixed);
    assert_eq!(
        session.selection_format(version, &[cell(1)])?.italic,
        Mixed::Uniform(Some(false))
    );
    Ok(())
}

#[test]
fn paint_preserves_values_spans_and_unselected_cells_and_undoes_once() -> Result<(), ModelError> {
    let mut model = Model::default();
    let base = model.insert_style(Style {
        format: Format {
            bold: Some(true),
            ..Format::default()
        },
        parent: None,
    })?;
    let style = model.insert_style(Style {
        parent: Some(base),
        ..Style::default()
    })?;
    let source = model.insert(Object::Paragraph("source".into()))?;
    model.set_style(source, Some(style))?;
    let text = model.insert(Object::Paragraph("target".into()))?;
    let merged = Cell {
        text: "保留".into(),
        row_span: 2,
        column_span: 2,
        style: Some(base),
    };
    let mut original = Table::new(3, 4).unwrap();
    original.set(0, 0, merged.clone()).unwrap();
    original
        .set(
            2,
            3,
            Cell {
                text: "untouched".into(),
                ..Cell::default()
            },
        )
        .unwrap();
    let table = model.insert(Object::Table(original.clone()))?;
    let other = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let anchor = at(table, 0, 0);
    let blank = at(table, 2, 0);
    let across = at(other, 0, 0);
    let targets = [
        EditTarget::Cell(anchor),
        EditTarget::Object(text),
        EditTarget::Cell(across),
        EditTarget::Cell(blank),
        EditTarget::Object(table),
    ];
    let painted = session.paint_format(start.version(), EditTarget::Object(source), &targets)?;
    assert_eq!(painted.version().revision, start.version().revision + 1);
    assert_eq!(painted.changes().updated, [table, other, text].into());
    assert_eq!(
        painted.changes().cells,
        eoc_model::CellSet::from([anchor, blank, across])
    );
    assert!(painted.changes().styles.is_empty());
    assert_eq!(painted.model().object(text)?, start.model().object(text)?);
    assert_eq!(painted.model().object_style(text)?, Some(style));
    assert_eq!(painted.model().object_style(table)?, Some(style));
    let styled = Cell {
        style: Some(style),
        ..Cell::default()
    };
    let mut expected = original.clone();
    expected
        .set(
            0,
            0,
            Cell {
                style: Some(style),
                ..merged
            },
        )
        .unwrap();
    expected.set(2, 0, styled.clone()).unwrap();
    assert_eq!(grid(&painted, table), &expected);
    assert_eq!(grid(&painted, other).cell(0, 0), Some(&styled));
    assert_eq!(
        session.selection_format(painted.version(), &targets)?.bold,
        Mixed::Uniform(Some(true))
    );
    let back = doc.undo(painted.version())?;
    assert_eq!(back.content_id(), start.content_id());
    assert_eq!(grid(&back, table), &original);
    assert_eq!(grid(&back, other).cell(0, 0), None);
    assert_eq!(
        doc.undo(back.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let again = doc.redo(back.version())?;
    assert_eq!(again.content_id(), painted.content_id());
    assert_eq!(grid(&again, table), &expected);
    Ok(())
}

#[test]
fn cell_sources_copy_or_clear_style_without_materializing_empty_cells() -> Result<(), ModelError> {
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let paragraph = model.insert(Object::Paragraph("one".into()))?;
    let table = model.insert(Object::Table(Table::new(1, 3).unwrap()))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let source = EditTarget::Cell(at(table, 0, 0));
    let target = EditTarget::Object(paragraph);
    let blank = EditTarget::Cell(at(table, 0, 1));
    let initial = session.apply_style(start.version(), Some(style), &[source])?;
    let copy = session.paint_format(initial.version(), source, &[source, target])?;
    assert_eq!(copy.model().object_style(paragraph)?, Some(style));
    let clear = session.paint_format(copy.version(), blank, &[target, source, blank])?;
    assert_eq!(clear.model().object_style(paragraph)?, None);
    assert_eq!(grid(&clear, table).cell(0, 0).unwrap().style, None);
    assert_eq!(grid(&clear, table).cell(0, 1), None);
    assert_eq!(grid(&clear, table).cell(0, 2), None);
    let same = session.apply_style(clear.version(), None, &[target, source, blank])?;
    assert!(same.changes().is_empty());
    assert_eq!(same.content_id(), clear.content_id());
    assert_eq!(doc.undo(same.version())?.content_id(), copy.content_id());
    Ok(())
}

#[test]
fn rejects_empty_repeated_covered_and_invalid_targets() -> Result<(), ModelError> {
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let text = model.insert(Object::Paragraph("x".into()))?;
    let mut merged = Table::new(3, 3).unwrap();
    merged
        .set(
            0,
            0,
            Cell {
                row_span: 2,
                column_span: 2,
                ..Cell::default()
            },
        )
        .unwrap();
    let table = model.insert(Object::Table(merged))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let version = doc.snapshot()?.version();
    let object = EditTarget::Object(text);
    let anchor = at(table, 0, 0);
    let cell = EditTarget::Cell(anchor);
    let reject = |targets: &[EditTarget], error| {
        assert_eq!(session.selection_format(version, targets), Err(error));
        assert_eq!(
            session.apply_style(version, Some(style), targets).err(),
            Some(error)
        );
        assert_eq!(
            session.paint_format(version, cell, targets).err(),
            Some(error)
        );
    };
    reject(&[], ModelError::InvalidLocation);
    reject(&[object, cell, object], ModelError::InvalidLocation);
    reject(&[cell, object, cell], ModelError::DuplicateCell(anchor));
    for address in [
        at(table, 0, 1),
        at(table, 1, 0),
        at(table, 1, 1),
        at(table, 3, 0),
        at(table, 0, u32::MAX),
        at(text, 0, 0),
    ] {
        let invalid = EditTarget::Cell(address);
        let error = ModelError::InvalidCell(address);
        reject(&[object, cell, invalid], error);
        assert_eq!(
            session.paint_format(version, invalid, &[object]).err(),
            Some(error)
        );
    }
    assert_eq!(doc.snapshot()?.version(), version);
    assert_eq!(doc.undo(version).err(), Some(ModelError::NothingToUndo));
    Ok(())
}

#[test]
fn locked_last_target_rolls_back_the_batch_even_if_its_style_already_matches()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let text = model.insert(Object::Paragraph("target".into()))?;
    model.set_style(text, Some(style))?;
    let table = model.insert(Object::Table(Table::new(1, 999).unwrap()))?;
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(CellRange {
            table,
            first_row: 0,
            first_column: 998,
            row_count: 1,
            column_count: 1,
        }),
    )?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let version = start.version();
    let targets: Vec<_> = (0..999)
        .map(|column| EditTarget::Cell(at(table, 0, column)))
        .collect();
    let denied = Some(ModelError::Restricted {
        object: Some(table),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    });
    let object = EditTarget::Object(text);
    assert_eq!(
        session.paint_format(version, object, &targets).err(),
        denied
    );
    assert_eq!(
        session
            .apply_style(version, None, &[object, targets[998]])
            .err(),
        denied
    );
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), version);
    assert_eq!(unchanged.content_id(), start.content_id());
    assert_eq!(unchanged.model().object_style(text)?, Some(style));
    assert_eq!(grid(&unchanged, table).cells().count(), 0);
    assert!(!doc.is_modified()?);
    let allowed = session.paint_format(version, object, &targets[..998])?;
    assert_eq!(allowed.changes().cells.len(), 998);
    assert_eq!(grid(&allowed, table).cell(0, 998), None);
    assert_eq!(
        doc.undo(allowed.version())?.content_id(),
        start.content_id()
    );
    Ok(())
}

#[test]
fn read_only_documents_allow_inspection_but_reject_writes() -> Result<(), ModelError> {
    let mut model = Model::default();
    let p = EditTarget::Object(model.insert(Object::Paragraph("a".into()))?);
    let mut session = Session::default();
    let account = session.ledger().document();
    let id = session.attach(account, Document::new_read_only(model)?, None, None)?;
    let doc = session.document(id)?;
    let version = doc.snapshot()?.version();
    assert_eq!(
        session.selection_format(version, &[p])?,
        SelectionFormat::from(Format::default())
    );
    assert_eq!(
        session.paint_format(version, p, &[p]).err(),
        Some(ModelError::ReadOnly)
    );
    assert_eq!(
        session.apply_style(version, None, &[p]).err(),
        Some(ModelError::ReadOnly)
    );
    assert_eq!(doc.snapshot()?.version(), version);
    Ok(())
}

#[test]
fn stale_calculation_and_external_versions_reject_queries_and_formatting() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let source = model.insert(Object::Paragraph("source".into()))?;
    model.set_style(source, Some(style))?;
    let table = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let address = at(table, 0, 0);
    let targets = [EditTarget::Cell(address)];
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?.version();
    let reject = |version, error| {
        assert_eq!(session.selection_format(version, &targets), Err(error));
        assert_eq!(
            session
                .paint_format(version, EditTarget::Object(source), &targets)
                .err(),
            Some(error)
        );
        assert_eq!(
            session.apply_style(version, Some(style), &targets).err(),
            Some(error)
        );
    };
    let result = doc.publish_calculation(
        doc.begin_calculation(start)?,
        [(address, CalculatedValue::Number(5.0))],
    )?;
    reject(
        start,
        ModelError::StaleCalculation {
            expected: start.calculation,
            actual: result.version().calculation,
        },
    );
    assert_eq!(
        doc.snapshot()?.result(address),
        Some(&CalculatedValue::Number(5.0))
    );
    let next = doc.invalidate_external(result.version())?;
    reject(
        result.version(),
        ModelError::StaleExternal {
            expected: result.version().external,
            actual: next.version().external,
        },
    );
    assert_eq!(doc.snapshot()?.version(), next.version());
    assert_eq!(grid(&next, table).cell(0, 0), None);
    Ok(())
}

#[test]
fn foreign_targets_styles_and_stale_or_closed_versions_cannot_change_documents()
-> Result<(), ModelError> {
    let mut first = Model::default();
    let style = first.insert_style(Style::default())?;
    let local = EditTarget::Object(first.insert(Object::Paragraph("first".into()))?);
    let mut second = Model::default();
    let foreign = second.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let other_style = second.insert_style(Style::default())?;
    let mut session = Session::default();
    let id = session.add_document(first, None)?;
    let other = session.add_document(second, None)?;
    let doc = session.document(id)?;
    let version = doc.snapshot()?.version();
    let other_version = session.document(other)?.snapshot()?.version();
    for target in [
        EditTarget::Object(foreign),
        EditTarget::Cell(at(foreign, 0, 0)),
    ] {
        let error = ModelError::MissingObject(foreign);
        assert_eq!(session.selection_format(version, &[target]), Err(error));
        assert_eq!(
            session.paint_format(version, target, &[local]).err(),
            Some(error)
        );
        assert_eq!(
            session
                .apply_style(version, Some(style), &[local, target])
                .err(),
            Some(error)
        );
    }
    assert_eq!(
        session
            .apply_style(version, Some(other_style), &[local])
            .err(),
        Some(ModelError::MissingStyle(other_style))
    );
    assert_eq!(doc.snapshot()?.version(), version);
    assert_eq!(
        session.document(other)?.snapshot()?.version(),
        other_version
    );
    let current = session.apply_style(version, Some(style), &[local])?;
    let stale = ModelError::StaleRevision {
        expected: version.revision,
        actual: current.version().revision,
    };
    assert_eq!(session.selection_format(version, &[local]), Err(stale));
    assert_eq!(
        session.paint_format(version, local, &[local]).err(),
        Some(stale)
    );
    assert_eq!(
        session.apply_style(version, None, &[local]).err(),
        Some(stale)
    );
    assert_eq!(doc.snapshot()?.version(), current.version());
    session.close(id)?;
    assert_eq!(
        session.selection_format(current.version(), &[local]),
        Err(ModelError::WrongDocument)
    );
    assert_eq!(
        session.apply_style(current.version(), None, &[local]).err(),
        Some(ModelError::WrongDocument)
    );
    Ok(())
}
