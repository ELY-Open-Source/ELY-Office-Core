//! Media calls are steps of the animation list, and `SlideMedia::start` sums them up.
use eoc_model::{
    AnimationEffect, AnimationEnd, AnimationStart, Document, Drawing, MediaCall, MediaKind,
    MediaSource, MediaStart, Model, ModelError, ObjectId, Shape, SlideAnimation, SlideId,
    SlideMedia, SlideSize,
};

type Result<T> = std::result::Result<T, ModelError>;

fn area() -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 640_000,
        height_emu: 360_000,
        shape: Shape::Rectangle,
    }
}

fn clip(start: MediaStart) -> SlideMedia {
    SlideMedia {
        start,
        duration_ms: Some(2000),
        ..SlideMedia::new(
            MediaKind::Video,
            MediaSource::Embedded {
                mime: "video/mp4".into(),
                bytes: [1u8].as_slice().into(),
            },
        )
    }
}

fn deck() -> Result<(Document, SlideId, ObjectId)> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let shape = model.insert_on_slide(page, area())?;
    model.set_slide_size(SlideSize {
        width_emu: 12_192_000,
        height_emu: 6_858_000,
    })?;
    Ok((Document::new(model)?, page, shape))
}

fn effect(target: ObjectId, start: AnimationStart) -> SlideAnimation {
    SlideAnimation {
        start,
        ..SlideAnimation::new(target, AnimationEffect::FadeIn)
    }
}

fn call(target: ObjectId, call: MediaCall, start: AnimationStart) -> SlideAnimation {
    SlideAnimation {
        start,
        duration_ms: 1,
        ..SlideAnimation::new(target, AnimationEffect::Media(call))
    }
}

fn play(target: ObjectId, start: AnimationStart) -> SlideAnimation {
    SlideAnimation {
        duration_ms: 2000,
        ..call(target, MediaCall::PlayFrom(0), start)
    }
}

fn start(model: &Model, id: ObjectId) -> Result<MediaStart> {
    Ok(model
        .slide_media(id)?
        .ok_or(ModelError::InvalidMedia)?
        .start)
}

#[test]
fn a_start_mode_becomes_a_call_at_its_place_and_undo_takes_it_back() -> Result<()> {
    use AnimationStart::{AfterPrevious, Click, Object, WithPrevious};
    let (doc, page, shape) = deck()?;
    let list = vec![
        effect(shape, AfterPrevious),
        effect(shape, Click),
        effect(shape, Object(shape)),
    ];
    let plain = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.set_slide_animations(page, list.clone())
    })?;
    let mut ids = Vec::new();
    let state = doc.edit(plain.version(), |tx| {
        for mode in [
            MediaStart::Automatic,
            MediaStart::Automatic,
            MediaStart::InSequence,
            MediaStart::OnClick,
        ] {
            ids.push(tx.insert_slide_media(page, area(), clip(mode))?);
        }
        Ok(())
    })?;
    let [first, second, third, idle] = ids[..] else {
        panic!()
    };
    // The page effect came first and waited for nothing, so it still begins with the page.
    let expected = [
        play(first, WithPrevious),
        play(second, WithPrevious),
        effect(shape, WithPrevious),
        effect(shape, Click),
        play(third, Click),
        effect(shape, Object(shape)),
    ];
    assert_eq!(state.model().slide_animations(page)?, expected);
    assert_eq!(start(state.model(), idle)?, MediaStart::OnClick);

    let mut short = clip(MediaStart::InSequence);
    short.trim_start_ms = 500;
    let changed = doc.edit(state.version(), |tx| {
        tx.set_slide_media(first, Some(short))?;
        tx.set_slide_media(second, Some(clip(MediaStart::OnClick)))
    })?;
    let list = changed.model().slide_animations(page)?;
    assert_eq!(list.len(), 5);
    assert_eq!(list[0], effect(shape, WithPrevious));
    assert_eq!(list[2], play(third, Click));
    assert_eq!(
        list[3],
        SlideAnimation {
            duration_ms: 1500,
            ..play(first, Click)
        }
    );
    let undone = doc.undo(changed.version())?;
    assert_eq!(undone.model().slide_animations(page)?, expected);
    assert_eq!(start(undone.model(), first)?, MediaStart::Automatic);
    Ok(())
}

#[test]
fn editing_the_list_updates_the_start_mode() -> Result<()> {
    use AnimationStart::{AfterPrevious, Click, Object, WithPrevious};
    let (doc, page, shape) = deck()?;
    let mut id = shape;
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        id = tx.insert_slide_media(page, area(), clip(MediaStart::OnClick))?;
        Ok(())
    })?;
    assert!(state.model().slide_animations(page)?.is_empty());
    let cases = [
        (vec![play(id, WithPrevious)], MediaStart::Automatic),
        (
            vec![effect(shape, Click), play(id, AfterPrevious)],
            MediaStart::InSequence,
        ),
        (
            vec![play(id, Object(shape)), call(id, MediaCall::Stop, Click)],
            MediaStart::OnClick,
        ),
        (
            vec![call(id, MediaCall::Pause, WithPrevious)],
            MediaStart::OnClick,
        ),
        (
            vec![effect(shape, Click), call(id, MediaCall::Toggle, Click)],
            MediaStart::InSequence,
        ),
    ];
    for (list, expected) in cases {
        let state = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.set_slide_animations(page, list.clone())
        })?;
        assert_eq!(state.model().slide_animations(page)?, list);
        assert_eq!(start(state.model(), id)?, expected, "{list:?}");
    }
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.remove_animation(page, 1).map(drop)
    })?;
    assert_eq!(start(state.model(), id)?, MediaStart::OnClick);
    Ok(())
}

#[test]
fn copies_get_their_own_calls_and_removed_media_leaves_the_step_to_what_follows() -> Result<()> {
    use AnimationStart::{Click, WithPrevious};
    let (doc, page, shape) = deck()?;
    let mut id = shape;
    doc.edit(doc.snapshot()?.version(), |tx| {
        id = tx.insert_slide_media(page, area(), clip(MediaStart::InSequence))?;
        let mut late = effect(shape, WithPrevious);
        late.delay_ms = 300;
        tx.insert_animation(page, 1, late)
    })?;
    let (mut twin, mut other) = (id, page);
    let copied = doc.edit(doc.snapshot()?.version(), |tx| {
        twin = tx.duplicate(id)?;
        other = tx.duplicate_slide(page)?;
        Ok(())
    })?;
    let targets = |page| -> Result<Vec<_>> {
        let list = copied.model().slide_animations(page)?.iter();
        Ok(list
            .filter(|item| item.effect.media_call().is_some())
            .map(|item| item.target)
            .collect())
    };
    assert_eq!(targets(page)?, [id, twin]);
    let there = targets(other)?;
    assert_eq!(there.len(), 2);
    for id in there {
        assert_eq!(copied.model().slide_of(id)?, Some(other));
        assert_eq!(start(copied.model(), id)?, MediaStart::InSequence);
    }
    let gone = doc.edit(copied.version(), |tx| {
        tx.set_slide_media(id, None)?;
        tx.remove(twin).map(drop)
    })?;
    let [kept] = gone.model().slide_animations(page)? else {
        panic!()
    };
    assert_eq!((kept.target, &kept.start), (shape, &Click));
    let back = doc.undo(gone.version())?;
    assert_eq!(back.model().slide_animations(page)?.len(), 3);
    Ok(())
}

#[test]
fn a_call_needs_media_and_only_play_calls_repeat_or_rewind() -> Result<()> {
    use AnimationStart::Click;
    let (doc, page, shape) = deck()?;
    let mut id = shape;
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        id = tx.insert_slide_media(page, area(), clip(MediaStart::OnClick))?;
        Ok(())
    })?;
    let thrice = SlideAnimation {
        repeat: Some(3.),
        exit: AnimationEnd::Reset,
        ..play(id, Click)
    };
    let refused = [
        play(shape, Click),
        SlideAnimation {
            effect: AnimationEffect::Media(MediaCall::Pause),
            ..thrice.clone()
        },
        SlideAnimation {
            exit: AnimationEnd::Hide,
            ..play(id, Click)
        },
        SlideAnimation {
            auto_reverse: true,
            ..play(id, Click)
        },
        SlideAnimation {
            accelerate: 0.5,
            ..play(id, Click)
        },
    ];
    for item in refused {
        assert_eq!(
            doc.edit(state.version(), |tx| tx
                .set_slide_animations(page, vec![item.clone()]))
                .err(),
            Some(ModelError::InvalidAnimation),
            "{item:?}"
        );
    }
    let state = doc.edit(state.version(), |tx| {
        tx.set_slide_animations(page, vec![thrice.clone()])
    })?;
    assert_eq!(state.model().slide_animations(page)?, [thrice]);
    Ok(())
}
