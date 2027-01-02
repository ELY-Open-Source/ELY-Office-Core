use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    CalculatedValue, Capability, Cell, CellAddress, CellRange, Chart, ChartKind, DiagnosticAction,
    DiagnosticKind, Document, Drawing, EditTarget, Format, Location, Model, ModelError, Object,
    ObjectId, ParagraphProperties, Series, Shape, Style, Table,
};

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: 1,
        top_emu: 1,
        width_emu: 10,
        height_emu: 10,
        shape,
    })
}

fn connector(start: ObjectId, end: ObjectId) -> Object {
    drawing(Shape::Connector { start, end })
}

fn paragraph(value: &str) -> Object {
    Object::Paragraph(value.into())
}

#[test]
fn the_strictest_dependency_wins_for_both_directions_and_cycles() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Ellipse))?;
    let first = model.insert(connector(a, b))?;
    let second = model.insert(connector(first, b))?;
    model.replace(first, connector(a, second))?;
    let last = model.insert(connector(second, b))?;
    let other = model.insert(paragraph("0"))?;
    model.report(DiagnosticKind::UnsupportedObject, Location::Object(first))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(second))?;
    model.report(DiagnosticKind::UnresolvedDependency, Location::Object(last))?;
    let doc = Document::new(model)?;
    let snapshot = doc.snapshot()?;
    assert_eq!(snapshot.model().capability(a)?, Capability::Reject);
    assert_eq!(snapshot.model().capability(other)?, Capability::Editable);
    let denied = doc.edit(snapshot.version(), |tx| {
        tx.replace(other, paragraph("1"))?;
        tx.replace(a, drawing(Shape::Ellipse))
    });
    assert_eq!(
        denied.err(),
        Some(ModelError::Restricted {
            object: Some(last),
            level: Capability::Reject,
            reason: DiagnosticKind::UnresolvedDependency,
        })
    );
    let live = doc.snapshot()?;
    assert_eq!(live.version(), snapshot.version());
    assert_eq!(live.model().object(other)?, &paragraph("0"));
    assert_eq!(
        doc.undo(live.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let changed = doc.edit(live.version(), |tx| tx.replace(other, paragraph("1")))?;
    assert!(doc.mark_saved(&changed).is_err());
    assert!(doc.is_modified()?);
    Ok(())
}

#[test]
fn old_and_new_targets_are_both_checked_before_a_link_change() -> Result<(), ModelError> {
    for old in [true, false] {
        let mut model = Model::default();
        let fixed = model.insert(drawing(Shape::Rectangle))?;
        let left = model.insert(drawing(Shape::Rectangle))?;
        let right = model.insert(drawing(Shape::Ellipse))?;
        let start = model.insert(connector(left, fixed))?;
        let end = model.insert(connector(right, fixed))?;
        let edge = model.insert(connector(start, fixed))?;
        let affected = if old { left } else { right };
        model.report(
            DiagnosticKind::UnsupportedObject,
            Location::Object(affected),
        )?;
        let doc = Document::new(model)?;
        let snap = doc.snapshot()?;
        assert_eq!(
            snap.model().capability(edge)?,
            if old {
                Capability::Preserve
            } else {
                Capability::Editable
            }
        );
        let change = doc.edit(snap.version(), |tx| tx.replace(edge, connector(end, fixed)));
        assert_eq!(
            change.err(),
            Some(ModelError::Restricted {
                object: Some(affected),
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
            })
        );
        assert_eq!(doc.snapshot()?.version(), snap.version());
        doc.mark_saved(&snap)?;
    }
    Ok(())
}

fn cell_range(table: ObjectId, column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: column,
        row_count: 2,
        column_count: 1,
    }
}

#[test]
fn local_edits_and_calculations_check_intersecting_ranges_only() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut grid = Table::new(4, 3).unwrap();
    let table = model.insert(Object::Table(grid.clone()))?;
    let range = cell_range(table, 0);
    let chart = model.insert(Object::Chart(Chart::new(
        String::new(),
        vec![Series::new(String::new(), ChartKind::Bar, range)],
    )))?;
    model.report(DiagnosticKind::UnsupportedObject, Location::Object(chart))?;
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(cell_range(table, 1)),
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let address = |column| CellAddress {
        table,
        row: 1,
        column,
    };
    assert_eq!(start.model().capability(table)?, Capability::ReadOnly);
    assert_eq!(start.model().capability(chart)?, Capability::Preserve);
    let mut version = start.version();
    for (col, level) in [
        (0, Capability::Preserve),
        (1, Capability::ReadOnly),
        (2, Capability::Editable),
    ] {
        let at = address(col);
        assert_eq!(start.model().cell_capability(at)?, level);
        if col < 2 {
            let mut unsafe_edit = grid.clone();
            unsafe_edit.set(1, col, Cell::default()).unwrap();
            let change = doc.edit(start.version(), |tx| {
                tx.replace(table, Object::Table(unsafe_edit))
            });
            assert!(matches!(change,Err(ModelError::Restricted{level:actual,..}) if actual==level));
            let pending = doc.begin_calculation(version)?;
            let result = doc.publish_calculation(
                pending,
                [
                    (address(2), CalculatedValue::Number(2.)),
                    (at, CalculatedValue::Number(3.)),
                ],
            );
            if level == Capability::ReadOnly {
                // The lock of a sheet stops typing, not the results of its formulas.
                let calculated = result?;
                assert_eq!(calculated.result(at), Some(&CalculatedValue::Number(3.)));
                version = calculated.version();
            } else {
                assert!(
                    matches!(result,Err(ModelError::Restricted{level:actual,..}) if actual==level)
                );
                assert_eq!(doc.snapshot()?.result(address(2)), None);
            }
        }
    }
    grid.set(1, 2, Cell::default()).unwrap();
    let new = doc.edit(version, |tx| tx.replace(table, Object::Table(grid)))?;
    let calc = doc.begin_calculation(new.version())?;
    let updated = doc.publish_calculation(calc, [(address(2), CalculatedValue::Number(4.))])?;
    assert_eq!(
        updated.result(address(2)),
        Some(&CalculatedValue::Number(4.))
    );
    Ok(())
}

#[test]
fn inherited_style_edits_cannot_bypass_an_object_lock() -> Result<(), ModelError> {
    let mut m = Model::default();
    let parent = m.insert_style(Style::default())?;
    let child = m.insert_style(Style {
        parent: Some(parent),
        ..Style::default()
    })?;
    let id = m.insert(paragraph("1"))?;
    m.set_style(id, Some(child))?;
    m.report(DiagnosticKind::ProtectedRegion, Location::Object(id))?;
    let doc = Document::new(m)?;
    let s = doc.snapshot()?;
    let update = doc.edit(s.version(), |tx| {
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
    assert_eq!(
        update.err(),
        Some(ModelError::Restricted {
            object: Some(id),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion
        })
    );
    assert_eq!(doc.snapshot()?.model().resolve_style(child)?.bold, None);
    Ok(())
}

#[test]
fn font_and_glyph_ranges_follow_utf8_edits_and_history() -> Result<(), ModelError> {
    let mut m = Model::default();
    let id = m.insert(paragraph("A中文字"))?;
    m.record_font(id, 0..1, "A")?;
    m.record_font(id, 1..10, "B")?;
    assert!(m.record_font(id, 2..3, "B").is_err());
    let doc = Document::new(m)?;
    let s = doc.snapshot()?;
    let fonts = BTreeMap::from([("B".into(), BTreeSet::from(['中', '字']))]);
    let issues = s.diagnostics(&fonts)?;
    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0].kind, DiagnosticKind::MissingFont);
    assert_eq!(
        issues[0].location,
        Location::Text {
            object: id,
            bytes: 0..1,
            family: Arc::from("A")
        }
    );
    assert_eq!(issues[1].kind, DiagnosticKind::MissingGlyph);
    assert_eq!(
        issues[1].location,
        Location::Text {
            object: id,
            bytes: 4..7,
            family: Arc::from("B")
        }
    );
    assert!(
        issues
            .iter()
            .all(|d| !d.blocks_save && d.actions.contains(&DiagnosticAction::Locate))
    );
    let next = doc.edit(s.version(), |tx| tx.replace(id, paragraph("AA中文文中")))?;
    for diagnostic in next.diagnostics(&fonts)? {
        if let Location::Text { bytes, .. } = diagnostic.location {
            assert!("AA中文文中".get(bytes).is_some());
        } else {
            panic!()
        }
    }
    let previous = doc.undo(next.version())?;
    assert_eq!(previous.diagnostics(&fonts)?, issues);
    let changed = doc.edit(previous.version(), |tx| {
        tx.replace(id, paragraph("AA中文字"))
    })?;
    let updated = changed.diagnostics(&fonts)?;
    assert_eq!(
        updated[0].location,
        Location::Text {
            object: id,
            bytes: 0..2,
            family: Arc::from("A")
        }
    );
    assert_eq!(
        updated[1].location,
        Location::Text {
            object: id,
            bytes: 5..8,
            family: Arc::from("B")
        }
    );
    Ok(())
}

#[test]
fn cell_text_locations_rebase_and_inherit_only_outside_explicit_runs() -> Result<(), ModelError> {
    let mut m = Model::default();
    let parent = m.insert_style(Style {
        format: Format {
            font_family: Some("A".into()),
            ..Default::default()
        },
        ..Default::default()
    })?;
    let inherited = m.insert_style(Style {
        parent: Some(parent),
        ..Default::default()
    })?;
    let mut grid = Table::new(2, 2).unwrap();
    let cell = |s: &str| Cell {
        text: s.into(),
        style: Some(inherited),
        ..Default::default()
    };
    grid.set(1, 0, cell("1文")).unwrap();
    grid.set(1, 1, cell("1字")).unwrap();
    let table = m.insert(Object::Table(grid.clone()))?;
    let left = CellAddress {
        table,
        row: 1,
        column: 0,
    };
    let right = CellAddress {
        table,
        row: 1,
        column: 1,
    };
    m.record_cell_font(left, 1..4, "B")?;
    m.record_cell_font(right, 1..4, "C")?;
    assert_eq!(
        m.record_cell_font(right, 2..4, "C"),
        Err(ModelError::InvalidLocation)
    );
    let doc = Document::new(m)?;
    let start = doc.snapshot()?;
    let fonts = BTreeMap::from([
        ("A".into(), BTreeSet::from(['1'])),
        ("B".into(), BTreeSet::from(['文'])),
    ]);
    let issues = start.diagnostics(&fonts)?;
    assert_eq!(issues.len(), 1);
    assert_eq!(
        issues[0].location,
        Location::CellText {
            cell: right,
            bytes: 1..4,
            family: Arc::from("C")
        }
    );
    grid.set(1, 0, cell("11文")).unwrap();
    let moved = doc.edit(start.version(), |t| {
        t.replace(table, Object::Table(grid.clone()))
    })?;
    grid.set(1, 0, cell("11文字")).unwrap();
    grid.remove(1, 1);
    let next = doc.edit(moved.version(), |t| t.replace(table, Object::Table(grid)))?;
    let issues = next.diagnostics(&fonts)?;
    assert_eq!(issues.len(), 1);
    assert_eq!(
        issues[0].location,
        Location::CellText {
            cell: left,
            bytes: 5..8,
            family: Arc::from("B")
        }
    );
    assert_eq!(issues[0].kind, DiagnosticKind::MissingGlyph);
    let restored = doc.undo(next.version())?;
    assert_eq!(restored.diagnostics(&fonts)?, start.diagnostics(&fonts)?);
    let removed = doc.edit(restored.version(), |t| t.remove(table).map(drop))?;
    assert!(removed.diagnostics(&fonts)?.is_empty());
    Ok(())
}

#[test]
fn protected_spans_cover_merged_anchors_before_and_after_replacement() -> Result<(), ModelError> {
    for merged_first in [true, false] {
        let mut m = Model::default();
        let mut grid = Table::new(3, 3).unwrap();
        let span = Cell {
            row_span: 2,
            column_span: 2,
            ..Default::default()
        };
        if merged_first {
            grid.set(0, 0, span.clone()).unwrap();
        }
        let table = m.insert(Object::Table(grid.clone()))?;
        let area = CellRange {
            table,
            first_row: 1,
            first_column: 1,
            row_count: 1,
            column_count: 1,
        };
        m.report(DiagnosticKind::ProtectedRegion, Location::Cells(area))?;
        let doc = Document::new(m)?;
        let start = doc.snapshot()?;
        let at = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        assert_eq!(
            start.model().cell_capability(at)?,
            if merged_first {
                Capability::ReadOnly
            } else {
                Capability::Editable
            }
        );
        if merged_first {
            grid.remove(0, 0);
        } else {
            grid.set(0, 0, span).unwrap();
        }
        assert!(matches!(
            doc.edit(start.version(), |tx| tx.replace(table, Object::Table(grid))),
            Err(ModelError::Restricted {
                reason: DiagnosticKind::ProtectedRegion,
                ..
            })
        ));
        assert_eq!(doc.snapshot()?.version(), start.version());
    }
    Ok(())
}

#[test]
fn series_retargets_check_both_ends_of_horizontal_and_vertical_merges() -> Result<(), ModelError> {
    for (row, column) in [(0, 2), (2, 0)] {
        for protect_anchor in [false, true] {
            for old in [false, true] {
                let mut model = Model::default();
                let mut grid = Table::new(4, 4).unwrap();
                let span = Cell {
                    row_span: row + 1,
                    column_span: column + 1,
                    ..Cell::default()
                };
                grid.set(0, 0, span.clone()).unwrap();
                grid.set(1, 1, span).unwrap();
                let table = model.insert(Object::Table(grid))?;
                let area = |first_row, first_column| CellRange {
                    table,
                    first_row,
                    first_column,
                    row_count: 1,
                    column_count: 1,
                };
                let (locked, shared) = if protect_anchor {
                    (area(0, 0), area(row, column))
                } else {
                    (area(row, column), area(0, 0))
                };
                model.report(DiagnosticKind::ProtectedRegion, Location::Cells(locked))?;
                let chart = |values| {
                    Object::Chart(Chart::new(
                        String::new(),
                        vec![Series::new(String::new(), ChartKind::Bar, values)],
                    ))
                };
                let free = area(row + 1, column + 1);
                let id = model.insert(chart(if old { shared } else { free }))?;
                let other = model.insert(paragraph("0"))?;
                let doc = Document::new(model)?;
                let start = doc.snapshot()?;
                let covered = CellAddress {
                    table,
                    row: row / 2,
                    column: column / 2,
                };
                assert_eq!(
                    start.model().cell_capability(covered)?,
                    Capability::ReadOnly
                );
                assert_eq!(
                    start.model().capability(id)?,
                    if old {
                        Capability::ReadOnly
                    } else {
                        Capability::Editable
                    }
                );
                let change = doc.edit(start.version(), |tx| {
                    tx.replace(other, paragraph("1"))?;
                    tx.replace(id, chart(if old { free } else { shared }))
                });
                assert_eq!(
                    change.err(),
                    Some(ModelError::Restricted {
                        object: Some(table),
                        level: Capability::ReadOnly,
                        reason: DiagnosticKind::ProtectedRegion,
                    })
                );
                let live = doc.snapshot()?;
                assert_eq!(live.version(), start.version());
                assert_eq!(live.model().object(other)?, &paragraph("0"));
                assert!(!doc.is_modified()?);
                if !old {
                    doc.edit(start.version(), |tx| tx.replace(id, chart(area(1, 1))))?;
                }
            }
        }
    }
    Ok(())
}

#[test]
fn final_empty_batch_releases_only_loading_on_every_history_entry() -> Result<(), ModelError> {
    let mut m = Model::default();
    let id = m.insert(paragraph("0"))?;
    m.report(DiagnosticKind::Loading, Location::Document)?;
    m.report(DiagnosticKind::BrokenLink, Location::Object(id))?;
    let (doc, mut loader) = Document::begin_load(m, false)?;
    let initial = doc.snapshot()?;
    let current = doc.edit(initial.version(), |tx| tx.replace(id, paragraph("1")))?;
    doc.undo(current.version())?;
    let base = loader.append(&doc, Model::default())?;
    base.model().check_complete()?;
    let live = doc.snapshot()?;
    live.model().check_save()?;
    let next = doc.redo(live.version())?;
    next.model().check_complete()?;
    assert_eq!(next.model().object(id)?, &paragraph("1"));
    assert_eq!(
        next.model()
            .diagnostics()
            .map(|d| d.kind)
            .collect::<Vec<_>>(),
        [DiagnosticKind::BrokenLink]
    );
    assert!(initial.model().check_complete().is_err());
    doc.mark_saved(&next)?;
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn loading_allows_text_updates_but_keeps_geometry_formats_and_spans_fixed() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let title = model.insert(drawing(Shape::TextBox("0".into())))?;
    let mut grid = Table::new(2, 4).unwrap();
    let initial = Cell {
        column_span: 2,
        ..Cell::default()
    };
    grid.set(0, 0, initial.clone()).unwrap();
    let table = model.insert(Object::Table(grid.clone()))?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let start = doc.snapshot()?;
    let Object::Drawing(mut moved) = drawing(Shape::TextBox("1".into())) else {
        unreachable!()
    };
    moved.left_emu += 1;
    let mut wider = grid.clone();
    wider
        .set(
            0,
            0,
            Cell {
                column_span: 3,
                ..initial.clone()
            },
        )
        .unwrap();
    grid.set(
        0,
        0,
        Cell {
            style: Some(style),
            ..initial.clone()
        },
    )
    .unwrap();
    for (id, value) in [
        (title, Object::Drawing(moved.clone())),
        (table, Object::Table(wider.clone())),
        (table, Object::Table(grid.clone())),
    ] {
        assert!(matches!(
            doc.edit(start.version(), |tx| tx.replace(id, value)),
            Err(ModelError::Restricted {
                reason: DiagnosticKind::Loading,
                ..
            })
        ));
        assert_eq!(doc.snapshot()?.version(), start.version());
    }
    grid.set(
        0,
        0,
        Cell {
            text: "1".into(),
            ..initial
        },
    )
    .unwrap();
    let accepted = doc.edit(start.version(), |tx| {
        tx.replace(title, drawing(Shape::TextBox("1".into())))?;
        tx.replace(table, Object::Table(grid.clone()))
    })?;
    loader.append(&doc, Model::default())?;
    let live = doc.snapshot()?;
    assert_eq!(live.model().object(title)?, accepted.model().object(title)?);
    assert_eq!(live.model().object(table)?, &Object::Table(grid));
    doc.edit(live.version(), |tx| {
        tx.replace(title, Object::Drawing(moved))?;
        tx.replace(table, Object::Table(wider))
    })?;
    Ok(())
}

#[test]
fn only_an_update_passes_the_lock_on_generated_text() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.insert(paragraph("1"))?;
    let last = model.insert(paragraph("2"))?;
    let locked = model.insert(paragraph("3"))?;
    let entry = || ParagraphProperties {
        continues_contents: true,
        ..ParagraphProperties::default()
    };
    model.set_paragraph_properties(last, entry())?;
    assert_eq!(
        model.report_generated(Location::Document).err(),
        Some(ModelError::InvalidLocation)
    );
    for id in [first, last] {
        model.report_generated(Location::Object(id))?;
    }
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(locked))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let refused = |id| {
        Some(ModelError::Restricted {
            object: Some(id),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        })
    };
    let typed = |version, id| {
        doc.edit(version, |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..0, "0")])
        })
        .err()
    };
    let update = |tx: &mut eoc_model::Transaction<'_>, new: &mut Option<ObjectId>| {
        tx.replace_utf8(EditTarget::Object(first), &[(0..1, "4")])?;
        let id = tx.insert(paragraph("5"))?;
        tx.move_to(id, 1)?;
        tx.set_paragraph_properties(id, entry())?;
        *new = Some(id);
        Ok(())
    };
    for id in [first, last, locked] {
        assert_eq!(base.model().capability(id)?, Capability::ReadOnly);
        assert_eq!(typed(base.version(), id), refused(id));
    }
    let denied = doc.edit_generated(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(locked), &[(0..0, "0")])
    });
    assert_eq!(denied.err(), refused(locked));
    assert_eq!(doc.snapshot()?.version(), base.version());

    let mut new = None;
    assert!(base.preview_edit(|tx| update(tx, &mut new)).is_err());
    let preview = base.preview_generated(|tx| update(tx, &mut new))?;
    assert_eq!(preview.model().object(first)?, &paragraph("4"));
    assert_eq!(base.model().object(first)?, &paragraph("1"));

    let next = doc.edit_generated(base.version(), |tx| update(tx, &mut new))?;
    let new = new.ok_or(ModelError::InvalidLocation)?;
    assert_eq!(next.model().order(), [first, new, last, locked]);
    for id in [first, new, last, locked] {
        assert_eq!(typed(next.version(), id), refused(id));
    }
    let back = doc.undo(next.version())?;
    assert_eq!(back.model().object(first)?, &paragraph("1"));
    assert_eq!(typed(back.version(), first), refused(first));
    let again = doc.redo(back.version())?;
    assert_eq!(again.model().object(first)?, &paragraph("4"));
    assert_eq!(typed(again.version(), new), refused(new));
    let shorter = doc.edit_generated(again.version(), |tx| tx.remove(new).map(drop))?;
    assert_eq!(shorter.model().order(), [first, last, locked]);
    assert_eq!(typed(shorter.version(), last), refused(last));
    Ok(())
}

#[test]
fn a_copy_for_a_new_file_changes_what_the_original_only_keeps() -> Result<(), ModelError> {
    let mut model = Model::default();
    let kept = model.insert(Object::Paragraph("a".into()))?;
    let locked = model.insert(Object::Paragraph("b".into()))?;
    model.report(DiagnosticKind::UnsupportedObject, Location::Object(kept))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(locked))?;
    let source = Document::new(model)?.snapshot()?;
    let change = |snapshot: &eoc_model::Snapshot, id| {
        snapshot.preview_edit(|tx| tx.replace(id, Object::Paragraph("c".into())))
    };
    assert!(change(&source, kept).is_err());
    let copy = source.for_new_file()?;
    assert_ne!(copy.content_id(), source.content_id());
    let changed = change(&copy, kept)?;
    assert_eq!(
        changed.model().object(kept)?,
        &Object::Paragraph("c".into())
    );
    assert!(change(&copy, locked).is_err());
    assert!(change(&source, kept).is_err());

    let mut model = Model::default();
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let (loading, _loader) = Document::begin_load(model, false)?;
    assert!(loading.snapshot()?.for_new_file().is_err());
    Ok(())
}
