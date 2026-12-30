#[path = "slides/opaque.rs"]
mod opaque;

use eoc_model::{
    Capability, Countdown, DiagnosticKind, Document, Drawing, Location, Model, ModelError, Object,
    Scoreboard, Shape, SlideSettings, TimerEnding, TimerSound, TimerSpot,
};

fn settings(id: u64) -> SlideSettings {
    SlideSettings {
        score: Some(Scoreboard {
            path: Default::default(),
            name: id.to_string(),
            sheet: "Sheet1".into(),
        }),
        timer: Some(Countdown {
            id,
            seconds: 60,
            spot: TimerSpot::Corner,
            at: Some([0.0, 1.0]),
            ahead: true,
            ending: TimerEnding::Flash,
            sound: TimerSound::Bell,
        }),
    }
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

fn text(value: &str) -> Object {
    drawing(Shape::TextBox(value.into()))
}

#[test]
fn empty_pages_and_settings_have_independent_history_and_save_points() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let second = model.begin_slide()?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    assert_eq!(
        doc.restore_insertions(0, 0, vec![]).err(),
        Some(ModelError::WrongDocument)
    );
    let moved = doc.edit(start.version(), |tx| tx.move_slide(second, 0))?;
    assert_eq!(moved.model().slides(), &[second, first]);
    assert_eq!(moved.changes().slides, [first, second].into());
    assert!(doc.is_modified()?);
    let configured = doc.edit(moved.version(), |tx| {
        tx.set_slide_settings(second, settings(1))
    })?;
    assert_eq!(configured.changes().slides, [second].into());
    let mut revised = settings(1);
    revised.timer.as_mut().unwrap().seconds = 90;
    let changed = doc.edit(configured.version(), |tx| {
        tx.set_slide_settings(second, revised.clone())
    })?;
    doc.mark_saved(&configured)?;
    assert!(doc.is_modified()?);
    assert_eq!(changed.model().slide_settings(second)?, &revised);
    assert_eq!(configured.model().slide_settings(second)?, &settings(1));
    let saved = doc.undo(changed.version())?;
    assert!(!doc.is_modified()?);
    let redo = doc.redo(saved.version())?;
    assert!(doc.is_modified()?);
    let back = doc.edit(redo.version(), |tx| {
        tx.set_slide_settings(second, settings(1))
    })?;
    assert!(!doc.is_modified()?);
    let mut score = settings(1);
    score.score = None;
    let updated = doc.edit(back.version(), |tx| {
        tx.set_slide_settings(second, score.clone())
    })?;
    assert!(doc.is_modified()?);
    let removed = doc.edit(updated.version(), |tx| tx.remove_slide(second))?;
    assert_eq!(removed.changes().slides, [second].into());
    assert_eq!(removed.model().slides(), &[first]);
    assert_eq!(
        removed.model().slide_settings(second),
        Err(ModelError::MissingSlide(second))
    );
    assert_eq!(
        doc.edit(removed.version(), |tx| tx.remove_slide(first))
            .err(),
        Some(ModelError::LastSlide)
    );
    let restored = doc.undo(removed.version())?;
    assert_eq!(restored.model().slide_settings(second)?, &score);
    assert_eq!(start.model().slides(), &[first, second]);
    assert_eq!(
        start.model().slide_settings(second)?,
        &SlideSettings::default()
    );
    Ok(())
}

#[test]
fn object_ownership_survives_copy_move_delete_and_undo() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    model.set_slide_settings(first, settings(1))?;
    let a = model.insert(text("0"))?;
    let b = model.insert(text("1"))?;
    let empty = model.begin_slide()?;
    let last = model.begin_slide()?;
    let c = model.insert(text("2"))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let copied = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate(a)?;
        tx.replace(copy, text("3"))?;
        tx.move_to(copy, 1)
    })?;
    let copy = copied.model().order()[1];
    assert_eq!(copied.model().slide_of(copy)?, Some(first));
    assert_eq!(copied.model().order(), &[a, copy, b, c]);
    let moved = doc.edit(copied.version(), |tx| {
        tx.move_slide(first, 2)?;
        tx.insert(text("4"))?;
        Ok(())
    })?;
    let added = moved.model().order()[4];
    assert_eq!(moved.model().slide_of(added)?, Some(first));
    assert_eq!(moved.model().slides(), &[empty, last, first]);
    assert_eq!(moved.model().order(), &[c, a, copy, b, added]);
    assert_eq!(moved.model().slide_settings(first)?, &settings(1));
    let deleted = doc.edit(moved.version(), |tx| {
        tx.remove_slide(first)?;
        tx.set_slide_settings(empty, settings(1))
    })?;
    assert_eq!(deleted.model().order(), &[c]);
    assert_eq!(deleted.changes().removed, [a, b, copy, added].into());
    assert_eq!(
        deleted.model().slide_of(copy),
        Err(ModelError::MissingObject(copy))
    );
    let restored = doc.undo(deleted.version())?;
    assert_eq!(restored.model().order(), moved.model().order());
    assert_eq!(restored.model().slide_of(copy)?, Some(first));
    let original = doc.undo(restored.version())?;
    assert_eq!(original.model().slides(), &[first, empty, last]);
    assert_eq!(original.model().order(), copied.model().order());
    let crossed = doc.edit(original.version(), |tx| tx.move_to(c, 0))?;
    assert_eq!(crossed.model().slide_of(c)?, Some(last));
    assert_eq!(
        doc.edit(crossed.version(), |tx| tx.move_slide(last, 0))
            .err(),
        Some(ModelError::InvalidLocation)
    );
    Ok(())
}

#[test]
fn invalid_ids_positions_and_coordinates_leave_settings_and_indexes_unchanged()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let second = model.begin_slide()?;
    let foreign = Model::default().begin_slide()?;
    model.set_slide_settings(first, settings(1))?;
    model.set_slide_settings(second, settings(2))?;
    assert_eq!(
        model.move_slide(first, 2),
        Err(ModelError::InvalidPosition { index: 2, len: 2 })
    );
    assert_eq!(
        model.move_slide(foreign, 0),
        Err(ModelError::MissingSlide(foreign))
    );
    assert_eq!(
        model.remove_slide(foreign),
        Err(ModelError::MissingSlide(foreign))
    );
    assert_eq!(
        model.set_slide_settings(foreign, settings(3)),
        Err(ModelError::MissingSlide(foreign))
    );
    for (id, seconds) in [(0, 10), (u64::MAX, 10), (3, 0), (3, 86_401)] {
        let mut bad = settings(id);
        bad.timer.as_mut().unwrap().seconds = seconds;
        assert_eq!(
            model.set_slide_settings(first, bad),
            Err(ModelError::InvalidTimer)
        );
        assert_eq!(model.slide_settings(first)?, &settings(1));
    }
    for at in [
        [f32::NAN, 0.0],
        [0.5, f32::INFINITY],
        [-0.1, 0.5],
        [0.0, 1.1],
    ] {
        let mut bad = settings(3);
        bad.timer.as_mut().unwrap().at = Some(at);
        assert_eq!(
            model.set_slide_settings(first, bad),
            Err(ModelError::InvalidLocation)
        );
    }
    assert_eq!(
        model.set_slide_settings(second, settings(1)),
        Err(ModelError::DuplicateTimer(1))
    );
    assert_eq!(
        model.set_slide_settings(first, settings(2)),
        Err(ModelError::DuplicateTimer(2))
    );
    assert_eq!(model.slides(), &[first, second]);
    assert_eq!(model.slide_settings(first)?, &settings(1));
    assert_eq!(model.slide_settings(second)?, &settings(2));
    model.set_slide_settings(first, settings(3))?;
    model.set_slide_settings(second, settings(1))?;
    Ok(())
}

#[test]
fn deletion_rejects_external_edges_but_detaches_internal_cycles() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Connector { start: a, end: a }))?;
    model.replace(a, drawing(Shape::Connector { start: b, end: b }))?;
    let last = model.begin_slide()?;
    let outer = model.insert(drawing(Shape::Connector { start: b, end: b }))?;
    assert_eq!(
        model.remove_slide(first),
        Err(ModelError::ObjectInUse {
            target: b,
            source: outer
        })
    );
    assert_eq!(model.slides(), &[first, last]);
    assert_eq!(model.order(), &[a, b, outer]);
    model.remove(outer)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let removed = doc.edit(start.version(), |tx| tx.remove_slide(first))?;
    assert!(removed.model().order().is_empty());
    let restored = doc.undo(removed.version())?;
    assert_eq!(restored.model().dependents(a)?.collect::<Vec<_>>(), [b]);
    assert_eq!(restored.model().dependents(b)?.collect::<Vec<_>>(), [a]);
    Ok(())
}

#[test]
fn protected_objects_and_document_locks_reject_page_changes_atomically() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let object = model.insert(text("0"))?;
    let empty = model.begin_slide()?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(object))?;
    let denied = ModelError::Restricted {
        object: Some(object),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    };
    assert_eq!(model.remove_slide(first), Err(denied));
    assert_eq!(model.move_slide(empty, 0), Err(denied));
    assert_eq!(model.slides(), &[first, empty]);
    assert_eq!(model.order(), &[object]);
    model.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let result = doc.edit(start.version(), |tx| {
        tx.insert(text("1"))?;
        tx.set_slide_settings(empty, settings(1))
    });
    assert!(matches!(
        result,
        Err(ModelError::Restricted {
            reason: DiagnosticKind::ProtectedStructure,
            ..
        })
    ));
    assert_eq!(doc.snapshot()?.version(), start.version());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn a_batch_with_only_a_blank_page_is_not_an_empty_refresh() -> Result<(), ModelError> {
    let (doc, mut loader) = Document::begin_load(Model::default(), false)?;
    let mut chunk = Model::default();
    let only = chunk.begin_slide()?;
    let base = loader.append(&doc, chunk)?;
    assert_eq!(base.model().slides(), &[only]);
    let live = doc.snapshot()?;
    assert_eq!(live.model().slides(), &[only]);
    assert_eq!(live.changes().slides, [only].into());
    assert!(!doc.is_modified()?);
    let mut unrelated = Model::default();
    let object = unrelated.insert(text("0"))?;
    assert_eq!(unrelated.slide_of(object)?, None);
    assert_eq!(unrelated.begin_slide(), Err(ModelError::WrongDocument));
    assert_eq!(
        loader.append(&doc, unrelated).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(doc.snapshot()?.version(), live.version());
    Ok(())
}

#[test]
fn empty_and_populated_batches_extend_baseline_save_point_and_both_history_stacks()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let id = model.insert(text("0"))?;
    model.set_slide_settings(first, settings(1))?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let start = doc.snapshot()?;
    for error in [
        doc.edit(start.version(), |tx| {
            tx.set_slide_settings(first, settings(2))
        })
        .err(),
        doc.edit(start.version(), |tx| tx.move_slide(first, 0))
            .err(),
        doc.edit(start.version(), |tx| tx.remove_slide(first)).err(),
    ] {
        assert!(matches!(
            error,
            Some(ModelError::Restricted {
                reason: DiagnosticKind::Loading,
                ..
            })
        ));
    }
    let edit = doc.edit(start.version(), |tx| tx.replace(id, text("1")))?;
    let next = doc.edit(edit.version(), |tx| tx.replace(id, text("2")))?;
    let live = doc.undo(next.version())?;
    let mut conflicting = Model::default();
    let duplicate = conflicting.begin_slide()?;
    conflicting.set_slide_settings(duplicate, settings(1))?;
    assert_eq!(
        loader.append(&doc, conflicting).err(),
        Some(ModelError::DuplicateTimer(1))
    );
    assert_eq!(doc.snapshot()?.version(), live.version());
    let mut chunk = Model::default();
    let empty = chunk.begin_slide()?;
    chunk.set_slide_settings(empty, settings(2))?;
    chunk.report(DiagnosticKind::Loading, Location::Document)?;
    let base = loader.append(&doc, chunk)?;
    assert_eq!(base.changes().slides, [empty].into());
    assert_eq!(doc.snapshot()?.changes().slides, [empty].into());
    let mut final_chunk = Model::default();
    let last = final_chunk.begin_slide()?;
    let added = final_chunk.insert(text("3"))?;
    let original = loader.append(&doc, final_chunk)?;
    let current = doc.snapshot()?;
    assert_eq!(current.model().object(id)?, &text("1"));
    let redone = doc.redo(current.version())?;
    assert_eq!(redone.model().object(id)?, &text("2"));
    let back = doc.undo(redone.version())?;
    let initial = doc.undo(back.version())?;
    assert!(!doc.is_modified()?);
    for snapshot in [&original, &current, &redone, &initial] {
        assert_eq!(snapshot.model().slides(), &[first, empty, last]);
        assert_eq!(snapshot.model().slide_settings(empty)?, &settings(2));
        assert_eq!(snapshot.model().slide_of(added)?, Some(last));
        snapshot.model().check_complete()?;
    }
    assert_eq!(original.model().object(id)?, &text("0"));
    assert_eq!(start.model().slides(), &[first]);
    let changed = doc.edit(initial.version(), |tx| tx.move_slide(last, 0))?;
    assert_eq!(changed.model().order(), &[added, id]);
    Ok(())
}

#[test]
fn slide_insert_hide_navigate_copy_remove_and_restore_remap_stable_references()
-> Result<(), ModelError> {
    use eoc_model::{CustomShow, SlideGuide, SlideSection, SlideSize};
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let button = model.insert(text("示例演示文本"))?;
    let second = model.begin_slide()?;
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Ellipse))?;
    let line = model.insert(drawing(Shape::Connector { start: a, end: b }))?;
    let group = model.insert(drawing(Shape::Group(vec![a, b, line])))?;
    let last = model.begin_slide()?;
    model.set_slide_settings(second, settings(1))?;
    model.set_slide_guides(second, vec![SlideGuide::Horizontal(256)])?;
    model.set_slide_link(button, Some(second))?;
    model.set_slide_link(group, Some(second))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let configured = doc.edit(start.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 6_858_000,
            height_emu: 9_144_000,
        })?;
        tx.set_slide_hidden(second, true)?;
        tx.set_slide_sections(vec![
            SlideSection {
                name: "A".into(),
                first,
            },
            SlideSection {
                name: "B".into(),
                first: second,
            },
        ])?;
        tx.set_custom_shows(vec![CustomShow {
            name: "A".into(),
            slides: vec![last, second, last],
        }])?;
        tx.duplicate_slide(second)?;
        tx.insert_slide(0)?;
        Ok(())
    })?;
    let after = configured.model();
    let new = after.slides()[0];
    let copy = after.slides()[3];
    assert_eq!(after.slides(), [new, first, second, copy, last]);
    assert!(after.slide_hidden(copy)?);
    assert_eq!(after.slide_guides(copy)?, after.slide_guides(second)?);
    assert_ne!(after.slide_settings(copy)?.timer.unwrap().id, 1);
    let members = after.page_objects()?[&copy].clone();
    let [x, y, edge, owner] = members[..] else {
        panic!()
    };
    assert_eq!(after.slide_link(owner)?, Some(copy));
    assert_eq!(
        after.object(edge)?,
        &drawing(Shape::Connector { start: x, end: y })
    );
    assert_eq!(
        after.object(owner)?,
        &drawing(Shape::Group(vec![x, y, edge]))
    );
    assert_eq!(after.copy_source(edge), Some(line));
    assert_eq!(after.slide_source(copy), Some(second));
    assert_eq!(
        doc.edit(configured.version(), |tx| tx.remove_slide(second))
            .err(),
        Some(ModelError::SlideInUse {
            target: second,
            source: button
        })
    );
    assert_eq!(doc.snapshot()?.version(), configured.version());
    let changed = doc.edit(configured.version(), |tx| {
        tx.set_slide_link(button, Some(copy))?;
        tx.remove_slide(second)?;
        tx.move_slide(copy, 0)
    })?;
    assert_eq!(changed.model().slide_link(button)?, Some(copy));
    assert_eq!(changed.model().custom_shows()[0].slides, [last, last]);
    assert_eq!(changed.model().slide_sections()[0].first, copy);
    assert_eq!(changed.model().slides(), [copy, new, first, last]);
    assert_eq!(changed.model().object(edge)?, after.object(edge)?);
    let restored = doc.undo(changed.version())?;
    assert_eq!(restored.model().custom_shows(), after.custom_shows());
    assert_eq!(restored.model().slide_link(button)?, Some(second));
    assert_eq!(restored.model().slides(), after.slides());
    let initial = doc.undo(restored.version())?;
    assert_eq!(initial.model().slides(), [first, second, last]);
    assert!(initial.model().slide_size().is_none());
    assert!(initial.model().custom_shows().is_empty());
    assert_eq!(
        doc.redo(initial.version())?.model().slides(),
        after.slides()
    );
    Ok(())
}

#[test]
fn cloned_chart_and_table_are_bound_to_the_same_new_page_and_comments_follow_it()
-> Result<(), ModelError> {
    use eoc_model::{
        CellAddress, CellRange, Chart, ChartKind, Comment, CommentTarget, Series, Table,
    };
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let tab = model.insert(Object::Table(Table::new(3, 2).unwrap()))?;
    let range = CellRange {
        table: tab,
        first_row: 1,
        first_column: 1,
        row_count: 2,
        column_count: 1,
    };
    let mut series = Series::new("基础系列".into(), ChartKind::Line, range);
    series.categories = Some(CellRange {
        first_column: 0,
        ..range
    });
    series.name_cell = Some(CellAddress {
        table: tab,
        row: 0,
        column: 1,
    });
    let chart = model.insert(Object::Chart(Chart::new(
        "季度营收趋势".into(),
        vec![series],
    )))?;
    model.record_comment(
        Comment {
            target: CommentTarget::Slide {
                slide: first,
                x_emu: 1,
                y_emu: 2,
            },
            author: "A".into(),
            created_unix_ms: 1,
            text: "示例演示文本".into(),
        },
        Default::default(),
    )?;
    let copy = model.duplicate_slide(first)?;
    let [table, copy_chart] = model.page_objects()?[&copy][..] else {
        panic!()
    };
    assert_eq!(model.dependents(tab)?.collect::<Vec<_>>(), vec![chart]);
    assert_eq!(
        model.dependents(table)?.collect::<Vec<_>>(),
        vec![copy_chart]
    );
    assert_eq!(
        model
            .object(copy_chart)?
            .relations()
            .map(|r| r.target())
            .collect::<Vec<_>>(),
        vec![table; 3]
    );
    assert_eq!(model.comments().count(), 2);
    assert!(model.comments().any(|(_,comment)|matches!(comment.target,CommentTarget::Slide{slide,x_emu:1,y_emu:2} if slide==copy)));
    Ok(())
}

#[test]
fn invalid_navigation_does_not_publish_partial_settings_or_cross_document_targets()
-> Result<(), ModelError> {
    use eoc_model::{CustomShow, SlideSection, SlideSize};
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let button = model.insert(drawing(Shape::Rectangle))?;
    let b = model.begin_slide()?;
    let foreign = Model::default().begin_slide()?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?.version();
    assert_eq!(
        doc.edit(start, |tx| {
            tx.set_slide_hidden(b, true)?;
            tx.set_slide_link(button, Some(foreign))
        })
        .err(),
        Some(ModelError::MissingSlide(foreign))
    );
    assert_eq!(
        doc.edit(start, |tx| tx.set_slide_sections(vec![
            SlideSection {
                name: "A".into(),
                first: b
            },
            SlideSection {
                name: "B".into(),
                first: a
            }
        ]))
        .err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(
        doc.edit(start, |tx| tx.set_custom_shows(vec![
            CustomShow {
                name: "A".into(),
                slides: vec![a]
            },
            CustomShow {
                name: "a".into(),
                slides: vec![b]
            }
        ]))
        .err(),
        Some(ModelError::NameConflict)
    );
    assert_eq!(
        doc.edit(start, |tx| tx.set_slide_size(SlideSize {
            width_emu: 0,
            height_emu: 1
        }))
        .err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(doc.snapshot()?.version(), start);
    assert!(!doc.snapshot()?.model().slide_hidden(b)?);
    Ok(())
}
