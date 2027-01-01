use std::collections::BTreeSet;

use eoc_model::{
    AnimationEffect, DiagnosticKind, Document, Drawing, Location, Model, ModelError, Object, Shape,
    SlideAnimation, SlideTransition, TransitionEffect, TransitionSpeed,
};

type Result<T> = std::result::Result<T, ModelError>;

fn sample() -> SlideTransition {
    SlideTransition {
        effect: TransitionEffect::CoverLeft,
        speed: Some(TransitionSpeed::Fast),
        duration_ms: Some(0),
        advance_click: Some(true),
        advance_after_ms: Some(0),
    }
}

#[test]
fn a_timer_does_not_clear_manual_advance_or_supply_an_effect_duration() {
    let default = SlideTransition::default();
    assert!(default.on_click());
    assert_eq!(default.effective_duration_ms(), Some(0));
    assert_eq!(default.advance_after_ms, None);
    let timed = SlideTransition {
        effect: TransitionEffect::PushLeft,
        speed: Some(TransitionSpeed::Slow),
        advance_after_ms: Some(542),
        ..default
    };
    assert!(timed.on_click());
    assert_eq!(timed.effective_duration_ms(), Some(1000));
    assert_eq!(timed.duration_ms, None);
    let neither = SlideTransition {
        advance_click: Some(false),
        ..default
    };
    assert!(!neither.on_click());
    assert_eq!(neither.advance_after_ms, None);
    assert_eq!(sample().effective_duration_ms(), Some(0));
    assert!(sample().on_click());
}

#[test]
fn individual_and_deck_edits_invalidate_only_changed_slides_and_share_one_history_entry()
-> Result<()> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    let target = model.insert(Object::Drawing(Drawing {
        shape: Shape::Rectangle,
        left_emu: 0,
        top_emu: 0,
        width_emu: 12700,
        height_emu: 12700,
    }))?;
    let mut animation = SlideAnimation::new(target, AnimationEffect::FadeIn);
    animation.delay_ms = 231;
    model.set_slide_animations(a, vec![animation.clone()])?;
    let b = model.begin_slide()?;
    let c = model.begin_slide()?;
    model.set_slide_hidden(c, true)?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let single = doc.edit(initial.version(), |tx| tx.set_slide_transition(b, sample()))?;
    assert_eq!(single.changes().slides, BTreeSet::from([b]));
    let applied = doc.edit(single.version(), |tx| {
        tx.set_all_slide_transitions(sample())
    })?;
    assert_eq!(applied.changes().slides, BTreeSet::from([a, c]));
    for id in [a, b, c] {
        assert_eq!(
            initial.model().slide_transition(id)?,
            &SlideTransition::default()
        );
        assert_eq!(applied.model().slide_transition(id)?, &sample());
    }
    assert!(applied.model().slide_hidden(c)?);
    assert_eq!(
        applied.model().slide_animations(a)?,
        std::slice::from_ref(&animation)
    );
    let undo = doc.undo(applied.version())?;
    assert_eq!(undo.content_id(), single.content_id());
    assert_eq!(undo.model().slide_transition(b)?, &sample());
    assert_eq!(
        undo.model().slide_transition(c)?,
        &SlideTransition::default()
    );
    let redo = doc.redo(undo.version())?;
    assert_eq!(redo.content_id(), applied.content_id());
    let reset = doc.edit(redo.version(), |tx| {
        tx.set_all_slide_transitions(SlideTransition::default())
    })?;
    for &id in reset.model().slides() {
        assert_eq!(
            reset.model().slide_transition(id)?,
            &SlideTransition::default()
        );
    }
    assert_eq!(reset.model().slide_animations(a)?, [animation]);
    Ok(())
}

#[test]
fn duplicate_move_delete_and_undo_keep_transition_ownership_independent() -> Result<()> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let source = model.begin_slide()?;
    model.record_slide_transition(source, sample())?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let reordered = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate_slide(source)?;
        tx.move_slide(copy, 0)?;
        tx.set_slide_transition(source, SlideTransition::default())
    })?;
    let copy = reordered.model().slides()[0];
    assert_ne!(copy, source);
    assert_eq!(reordered.model().slides(), [copy, first, source]);
    assert_eq!(reordered.model().slide_transition(copy)?, &sample());
    assert_eq!(
        reordered.model().slide_transition(source)?,
        &SlideTransition::default()
    );
    let removed = doc.edit(reordered.version(), |tx| tx.remove_slide(copy))?;
    assert_eq!(
        removed.model().slide_transition(copy),
        Err(ModelError::MissingSlide(copy))
    );
    let restored = doc.undo(removed.version())?;
    assert_eq!(restored.model().slide_transition(copy)?, &sample());
    assert_eq!(
        restored.model().slide_transition(source)?,
        &SlideTransition::default()
    );
    Ok(())
}

#[test]
fn opaque_effects_block_bulk_replacement_before_the_first_page_changes_but_allow_timing_edits()
-> Result<()> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let last = model.begin_slide()?;
    let foreign = Model::default().begin_slide()?;
    let unknown = SlideTransition {
        effect: TransitionEffect::Unknown,
        ..sample()
    };
    assert_eq!(unknown.effective_duration_ms(), None);
    model.record_slide_transition(last, unknown)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let timing = SlideTransition {
        advance_after_ms: Some(u32::MAX),
        advance_click: Some(false),
        ..unknown
    };
    let edited = doc.edit(start.version(), |tx| {
        assert_eq!(
            tx.set_slide_transition(foreign, sample()),
            Err(ModelError::MissingSlide(foreign))
        );
        assert_eq!(
            tx.set_slide_transition(first, unknown),
            Err(ModelError::InvalidTransition)
        );
        assert_eq!(
            tx.set_all_slide_transitions(sample()),
            Err(ModelError::InvalidTransition)
        );
        assert_eq!(
            tx.model().slide_transition(first)?,
            &SlideTransition::default()
        );
        assert_eq!(
            tx.set_slide_transition(
                last,
                SlideTransition {
                    duration_ms: None,
                    ..unknown
                }
            ),
            Err(ModelError::InvalidTransition)
        );
        tx.set_slide_transition(last, timing)
    })?;
    assert_eq!(edited.changes().slides, BTreeSet::from([last]));
    assert_eq!(edited.model().slide_transition(last)?, &timing);
    assert_eq!(doc.undo(edited.version())?.content_id(), start.content_id());
    Ok(())
}

#[test]
fn an_incomplete_deck_never_receives_a_partial_apply_all() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let error = doc
        .edit(start.version(), |tx| tx.set_all_slide_transitions(sample()))
        .err();
    assert!(matches!(
        error,
        Some(ModelError::Restricted {
            reason: DiagnosticKind::Loading,
            ..
        })
    ));
    assert_eq!(doc.snapshot()?.version(), start.version());
    Ok(())
}
