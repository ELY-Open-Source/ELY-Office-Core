use eoc_model::{
    Capability, Comment, CommentTarget, CommentThread, Countdown, CustomShow, DiagnosticKind,
    Document, Drawing, Location, Model, ModelError, Object, Shape, SlideGuide, SlideId,
    SlideSection, SlideSettings, SlideTransition, TimerEnding, TimerSound, TimerSpot,
    TransitionEffect,
};

type Result<T> = std::result::Result<T, ModelError>;

fn object(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 12_700,
        height_emu: 12_700,
        shape,
    })
}

fn timer(id: u64) -> SlideSettings {
    SlideSettings {
        score: None,
        timer: Some(Countdown {
            id,
            seconds: 60,
            spot: TimerSpot::Corner,
            at: None,
            ahead: false,
            ending: TimerEnding::None,
            sound: TimerSound::None,
        }),
    }
}

fn section(name: &str, first: SlideId) -> SlideSection {
    SlideSection {
        name: name.into(),
        first,
    }
}

fn show(name: &str, slides: &[SlideId]) -> CustomShow {
    CustomShow {
        name: name.into(),
        slides: slides.to_vec(),
    }
}

fn comment(slide: SlideId) -> Comment {
    Comment {
        target: CommentTarget::Slide {
            slide,
            x_emu: 0,
            y_emu: 0,
        },
        text: "形式".into(),
        author: "EOC".into(),
        created_unix_ms: 1_714_000_000_000,
    }
}

#[test]
fn reordered_selection_preserves_layers_resources_and_history_in_one_edit() -> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let discarded = model.insert(object(Shape::Rectangle))?;
    model.set_slide_settings(a, timer(1))?;
    let b = model.begin_slide()?;
    let left = model.insert(object(Shape::Ellipse))?;
    let right = model.insert(object(Shape::Rectangle))?;
    let wire = model.insert(object(Shape::Connector {
        start: left,
        end: right,
    }))?;
    model.set_slide_settings(b, timer(2))?;
    model.set_slide_hidden(b, true)?;
    model.set_slide_guides(b, vec![SlideGuide::Horizontal(12_700)])?;
    model.set_slide_notes(b, "形势".into())?;
    model.record_slide_transition(
        b,
        SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(845),
            ..Default::default()
        },
    )?;
    let empty = model.begin_slide()?;
    let d = model.begin_slide()?;
    let e = model.begin_slide()?;
    let title = model.insert(object(Shape::TextBox("EOC".into())))?;
    model.set_slide_link(title, Some(b))?;
    let f = model.begin_slide()?;
    model.set_slide_sections(vec![
        section("1", a),
        section("2", d),
        section("3", e),
        section("4", f),
    ])?;
    model.set_custom_shows(vec![show("1", &[a, b, e, b, f]), show("2", &[d, f])])?;
    let doc = Document::new(model)?;
    let source = doc.snapshot()?;
    let kept = doc.edit(source.version(), |tx| tx.retain_slides(&[e, empty, b]))?;
    let model = kept.model();
    assert_eq!(model.slides(), [e, empty, b]);
    assert_eq!(model.order(), [title, left, right, wire]);
    assert_eq!(model.page_objects()?[&empty], []);
    assert_eq!(model.slide_link(title)?, Some(b));
    assert_eq!(model.dependents(left)?.collect::<Vec<_>>(), [wire]);
    assert!(model.slide_hidden(b)?);
    assert_eq!(model.slide_guides(b)?, [SlideGuide::Horizontal(12_700)]);
    assert_eq!(model.slide_settings(b)?, &timer(2));
    assert_eq!(model.slide_sections(), [section("3", e), section("1", b)]);
    assert_eq!(model.custom_shows(), [show("1", &[b, e, b])]);
    assert_eq!(model.slide_notes(b)?, "形势");
    assert!(std::ptr::eq(
        model.slide_notes(b)?,
        source.model().slide_notes(b)?
    ));
    assert!(std::ptr::eq(
        model.slide_transition(b)?,
        source.model().slide_transition(b)?
    ));
    for &id in model.order() {
        assert!(std::ptr::eq(model.object(id)?, source.model().object(id)?));
    }
    assert_eq!(kept.changes().removed, [discarded].into());
    assert!(kept.changes().updated.is_empty());
    assert!(kept.changes().inserted.is_empty());
    assert_eq!(source.model().slides(), [a, b, empty, d, e, f]);
    assert_eq!(
        source.model().order(),
        [discarded, left, right, wire, title]
    );
    assert_eq!(source.model().slide_settings(a)?, &timer(1));
    assert!(model.same_presentation(source.model()));
    let restored = doc.undo(kept.version())?;
    assert_eq!(restored.model().slides(), source.model().slides());
    assert_eq!(restored.model().order(), source.model().order());
    assert_eq!(
        restored.model().slide_sections(),
        source.model().slide_sections()
    );
    assert_eq!(
        restored.model().custom_shows(),
        source.model().custom_shows()
    );
    assert!(!doc.is_modified()?);
    assert!(!doc.can_undo(restored.version())?);
    let again = doc.redo(restored.version())?;
    assert_eq!(again.model().order(), model.order());
    assert_eq!(again.model().slides(), model.slides());
    let recycled = doc.edit(again.version(), |tx| tx.set_slide_settings(empty, timer(1)))?;
    assert_eq!(recycled.model().slide_settings(empty)?, &timer(1));
    Ok(())
}

#[test]
fn deleting_interlinked_pages_discards_their_cycles_but_not_outgoing_references_from_survivors()
-> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let x = model.insert(object(Shape::Rectangle))?;
    let b = model.begin_slide()?;
    let y = model.insert(object(Shape::Connector { start: x, end: x }))?;
    model.replace(x, object(Shape::Connector { start: y, end: y }))?;
    model.set_slide_link(x, Some(b))?;
    model.set_slide_link(y, Some(a))?;
    let c = model.begin_slide()?;
    let target = model.insert(object(Shape::Ellipse))?;
    let d = model.begin_slide()?;
    let wire = model.insert(object(Shape::Connector {
        start: y,
        end: target,
    }))?;
    model.set_slide_link(wire, Some(a))?;
    let doc = Document::new(model)?;
    let source = doc.snapshot()?;
    assert_eq!(
        doc.edit(source.version(), |tx| tx.retain_slides(&[d, c]))
            .err(),
        Some(ModelError::SlideInUse {
            target: a,
            source: wire
        })
    );
    assert_eq!(
        doc.edit(source.version(), |tx| {
            tx.set_slide_link(wire, None)?;
            tx.retain_slides(&[d, c])
        })
        .err(),
        Some(ModelError::ObjectInUse {
            target: y,
            source: wire
        })
    );
    assert_eq!(doc.snapshot()?.version(), source.version());
    assert_eq!(doc.snapshot()?.model().slide_link(wire)?, Some(a));
    assert!(!doc.can_undo(source.version())?);
    let kept = doc.edit(source.version(), |tx| tx.retain_slides(&[c]))?;
    assert_eq!(kept.model().slides(), [c]);
    assert_eq!(kept.model().order(), [target]);
    assert_eq!(kept.model().dependents(target)?.next(), None);
    assert_eq!(kept.changes().removed, [x, y, wire].into());
    for id in [x, y, wire] {
        assert_eq!(kept.model().object(id), Err(ModelError::MissingObject(id)));
    }
    let restored = doc.undo(kept.version())?;
    assert_eq!(restored.model().slide_link(x)?, Some(b));
    assert_eq!(restored.model().slide_link(y)?, Some(a));
    assert_eq!(
        restored.model().dependents(y)?.collect::<Vec<_>>(),
        [x, wire]
    );
    Ok(())
}

#[test]
fn slide_comments_must_be_explicitly_removed_and_undo_restores_the_whole_thread() -> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let b = model.begin_slide()?;
    let c = model.begin_slide()?;
    let thread = CommentThread {
        resolved: true,
        replies: Vec::new(),
    };
    let first = model.record_comment(comment(a), thread.clone())?;
    let last = model.record_comment(comment(c), Default::default())?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    assert_eq!(
        doc.edit(start.version(), |tx| tx.retain_slides(&[c])).err(),
        Some(ModelError::CommentInUse(first))
    );
    let kept = doc.edit(start.version(), |tx| {
        tx.remove_comment(first)?;
        tx.retain_slides(&[c, b])
    })?;
    assert!(kept.model().order().is_empty());
    assert_eq!(kept.model().slides(), [c, b]);
    assert_eq!(
        kept.model().comment(first),
        Err(ModelError::MissingComment(first))
    );
    assert_eq!(kept.model().comment(last)?, &comment(c));
    assert_eq!(kept.changes().comments, [first].into());
    let restored = doc.undo(kept.version())?;
    assert_eq!(restored.model().slides(), [a, b, c]);
    assert_eq!(restored.model().comment(first)?, &comment(a));
    assert_eq!(restored.model().comment_thread(first)?, &thread);
    Ok(())
}

#[test]
fn empty_duplicate_and_foreign_ids_cannot_change_the_draft_or_its_saved_revision() -> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let b = model.begin_slide()?;
    let other = Model::default().begin_slide()?;
    let doc = Document::new(model)?;
    let source = doc.snapshot()?;
    let saved = doc.saved_revision()?;
    for (ids, expected) in [
        (vec![], ModelError::LastSlide),
        (vec![b, b], ModelError::InvalidLocation),
        (vec![b, a, b], ModelError::InvalidLocation),
        (vec![b, other], ModelError::MissingSlide(other)),
    ] {
        let result = doc.edit(source.version(), |tx| {
            tx.set_slide_notes(a, "EOC".into())?;
            let rejected = tx.retain_slides(&ids);
            assert_eq!(tx.model().slides(), [a, b]);
            assert_eq!(tx.model().slide_notes(a)?, "EOC");
            rejected
        });
        assert_eq!(result.err(), Some(expected));
    }
    assert_eq!(doc.snapshot()?.version(), source.version());
    assert_eq!(doc.saved_revision()?, saved);
    assert_eq!(doc.snapshot()?.model().slide_notes(a)?, "");
    assert!(!doc.is_modified()?);
    assert!(!doc.can_undo(source.version())?);
    let same = doc.edit(source.version(), |tx| tx.retain_slides(&[a, b]))?;
    assert!(same.changes().is_empty());
    assert!(!doc.can_undo(same.version())?);
    let moved = doc.edit(same.version(), |tx| tx.retain_slides(&[b, a]))?;
    assert_eq!(moved.model().slides(), [b, a]);
    assert!(moved.model().order().is_empty());
    assert_eq!(doc.undo(moved.version())?.model().slides(), [a, b]);
    Ok(())
}

#[test]
fn a_rejected_publish_preserves_all_objects_and_the_callers_earlier_changes() -> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let protected = model.insert(object(Shape::Rectangle))?;
    let b = model.begin_slide()?;
    let plain = model.insert(object(Shape::Ellipse))?;
    let c = model.begin_slide()?;
    model.set_slide_settings(a, timer(3))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(protected))?;
    let blocked = ModelError::Restricted {
        object: Some(protected),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    };
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let edited = doc.edit(original.version(), |tx| {
        tx.set_slide_notes(c, "EOC".into())?;
        for ids in [&[c][..], &[c, b, a]] {
            assert_eq!(tx.retain_slides(ids), Err(blocked));
            assert_eq!(tx.model().order(), [protected, plain]);
            assert_eq!(tx.model().slides(), [a, b, c]);
            assert_eq!(tx.model().slide_settings(a)?, &timer(3));
            assert_eq!(tx.model().capability(protected)?, Capability::ReadOnly);
            assert_eq!(tx.model().slide_notes(c)?, "EOC");
        }
        Ok(())
    })?;
    assert!(edited.changes().removed.is_empty());
    assert_eq!(edited.changes().slides, [c].into());
    assert_eq!(doc.undo(edited.version())?.model().slide_notes(c)?, "");
    let mut locked = Model::default();
    let page = locked.begin_slide()?;
    locked.begin_slide()?;
    locked.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let doc = Document::new(locked)?;
    let start = doc.snapshot()?;
    assert!(matches!(
        doc.edit(start.version(), |tx| tx.retain_slides(&[page])),
        Err(ModelError::Restricted {
            reason: DiagnosticKind::ProtectedStructure,
            ..
        })
    ));
    assert_eq!(doc.snapshot()?.version(), start.version());
    Ok(())
}

#[test]
fn a_sparse_preview_keeps_only_the_selected_pages_objects_and_diagnostics() -> Result<()> {
    let mut model = Model::default();
    let mut pages = Vec::new();
    let mut members = Vec::new();
    for i in 0..1024 {
        let page = model.begin_slide()?;
        pages.push(page);
        let id = if i % 3 == 0 {
            Some(model.insert(object(Shape::TextBox(i.to_string())))?)
        } else {
            None
        };
        members.push(id);
    }
    for index in [0, 1, 2, 3] {
        model.report_slide(
            pages[index],
            DiagnosticKind::UnsupportedObject,
            Location::Source {
                part: format!("ppt/slides/slide{}.xml", index + 1).into(),
                bytes: 120..360,
                object: None,
            },
        )?;
    }
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let selected: Vec<_> = pages.iter().step_by(2).rev().copied().collect();
    let expected: Vec<_> = members.iter().step_by(2).rev().flatten().copied().collect();
    let copy = original.preview_edit(|tx| tx.retain_slides(&selected))?;
    assert_eq!(copy.model().slides(), selected);
    assert_eq!(copy.model().order(), expected);
    assert_eq!(
        copy.model()
            .diagnostics()
            .filter_map(|d| d.source_slide)
            .collect::<Vec<_>>(),
        [pages[0], pages[2]]
    );
    assert_eq!(original.model().diagnostics().count(), 4);
    assert_eq!(doc.snapshot()?.model().slides(), pages);
    assert!(copy.model().same_presentation(original.model()));
    assert!(!doc.can_undo(original.version())?);
    assert!(!doc.is_modified()?);
    Ok(())
}
