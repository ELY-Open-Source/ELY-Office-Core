use eoc_model::*;

fn shape(value: Shape) -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 360_000,
        height_emu: 180_000,
        shape: value,
    }
}

fn page() -> Result<(Model, SlideId, ObjectId, ObjectId), ModelError> {
    let mut m = Model::default();
    let slide = m.begin_slide()?;
    m.set_slide_size(SlideSize {
        width_emu: 10_000_000,
        height_emu: 5_000_000,
    })?;
    let title = m.insert_on_slide(slide, shape(Shape::TextBox("EOC\n27".into())))?;
    let button = m.insert_on_slide(slide, shape(Shape::Rectangle))?;
    Ok((m, slide, title, button))
}

#[test]
fn every_preset_edits_without_changing_older_frames() -> Result<(), ModelError> {
    let (m, s, t, b) = page()?;
    let doc = Document::new(m)?;
    let start = doc.snapshot()?;
    let values = AnimationEffect::PRESETS
        .into_iter()
        .enumerate()
        .map(|(i, kind)| {
            let mut item = SlideAnimation::new(t, kind);
            item.delay_ms = 20 * i as u32;
            item
        })
        .collect::<Vec<_>>();
    let shown = doc.edit(start.version(), |tx| {
        for (i, item) in values.iter().enumerate() {
            tx.insert_animation(s, i, item.clone())?;
        }
        Ok(())
    })?;
    assert_eq!(shown.model().slide_animations(s)?, values);
    assert_eq!(shown.changes().slides, [s].into());
    let mut last = values[13].clone();
    last.duration_ms = 375;
    last.direction = Some(AnimationDirection::Right);
    last.start = AnimationStart::Object(b);
    last.auto_reverse = true;
    last.repeat = Some(2.5);
    let moved = doc.edit(shown.version(), |tx| {
        tx.move_animation(s, 13, 0)?;
        tx.replace_animation(s, 0, last.clone())?;
        assert_eq!(tx.remove_animation(s, 1)?, values[0]);
        Ok(())
    })?;
    assert_eq!(moved.model().slide_animations(s)?[0], last);
    assert_eq!(&moved.model().slide_animations(s)?[1..], &values[1..13]);
    assert!(start.model().slide_animations(s)?.is_empty());
    let undone = doc.undo(moved.version())?;
    assert_eq!(undone.model().slide_animations(s)?, values);
    let redone = doc.redo(undone.version())?;
    assert_eq!(moved.content_id(), redone.content_id());
    let result = doc.edit(redone.version(), |tx| {
        tx.remove_animation(s, 1)?;
        tx.move_animation(s, 0, 12)
    });
    assert_eq!(
        result.err(),
        Some(ModelError::InvalidPosition { index: 12, len: 12 })
    );
    assert_eq!(doc.snapshot()?.version(), redone.version());
    Ok(())
}

#[test]
fn copies_have_distinct_click_and_media_targets_and_scoped_issues() -> Result<(), ModelError> {
    let (mut m, s, t, b) = page()?;
    let mut media = SlideMedia::new(MediaKind::Video, MediaSource::local("sync.mp4".into())?);
    media.bookmarks.push(MediaBookmark {
        name: "27".into(),
        position_ms: 200,
    });
    let video = m.insert_slide_media(s, shape(Shape::Rectangle), media)?;
    let mut click = SlideAnimation::new(t, AnimationEffect::FadeIn);
    click.start = AnimationStart::Object(b);
    let mut bookmark = SlideAnimation::new(b, AnimationEffect::Blink);
    bookmark.start = AnimationStart::Bookmark {
        media: video,
        name: "27".into(),
    };
    let other = m.begin_slide()?;
    let location = Location::Source {
        part: "content.xml".into(),
        bytes: 1..3,
        object: None,
    };
    m.report_slide(s, DiagnosticKind::UnknownLayoutOption, location)?;
    assert_eq!(
        m.report_slide(
            other,
            DiagnosticKind::UnknownLayoutOption,
            Location::Source {
                part: "content.xml".into(),
                bytes: 1..3,
                object: Some(t)
            }
        ),
        Err(ModelError::InvalidLocation)
    );
    let doc = Document::new(m)?;
    let original = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.set_slide_animations(s, vec![click.clone(), bookmark.clone()])
    })?;
    let copied = doc.edit(original.version(), |tx| tx.duplicate_slide(s).map(|_| ()))?;
    let model = copied.model();
    let dest = model.slides()[1];
    let [title, button, movie] = model.page_objects()?[&dest][..] else {
        panic!()
    };
    assert_ne!(title, t);
    assert_ne!(button, b);
    assert_ne!(movie, video);
    assert_eq!(model.slide_animations(s)?, [click, bookmark]);
    let seq = model.slide_animations(dest)?;
    assert_eq!(seq[0].target, title);
    assert_eq!(seq[0].start, AnimationStart::Object(button));
    assert_eq!(seq[1].target, button);
    assert_eq!(
        seq[1].start,
        AnimationStart::Bookmark {
            media: movie,
            name: "27".into()
        }
    );
    assert_eq!(
        model
            .diagnostics()
            .map(|d| d.source_slide)
            .collect::<Vec<_>>(),
        [Some(s), Some(dest)]
    );
    let invalid = doc.edit(copied.version(), |tx| tx.set_slide_media(movie, None));
    assert_eq!(invalid.err(), Some(ModelError::InvalidAnimation));
    let removed = doc.edit(copied.version(), |tx| tx.remove_slide(s))?;
    assert_eq!(removed.model().slide_animations(dest)?, seq);
    assert_eq!(
        removed
            .model()
            .diagnostics()
            .map(|d| d.source_slide)
            .collect::<Vec<_>>(),
        [Some(dest)]
    );
    Ok(())
}

#[test]
fn transactions_refuse_lost_paragraphs_targets_and_foreign_triggers() -> Result<(), ModelError> {
    let (mut m, s, t, b) = page()?;
    let other = m.begin_slide()?;
    let different = m.insert_on_slide(other, shape(Shape::Ellipse))?;
    let mut item = SlideAnimation::new(t, AnimationEffect::Appear);
    item.build = AnimationBuild::Paragraph(1);
    item.start = AnimationStart::Object(b);
    m.set_slide_animations(s, vec![item.clone()])?;
    let doc = Document::new(m)?;
    let initial = doc.snapshot()?;
    let version = initial.version();
    assert_eq!(
        doc.edit(version, |tx| tx.remove(b).map(|_| ())).err(),
        Some(ModelError::MissingObject(b))
    );
    assert_eq!(
        doc.edit(version, |tx| tx
            .replace(t, Object::Drawing(shape(Shape::TextBox("27".into())))))
            .err(),
        Some(ModelError::InvalidAnimation)
    );
    item.start = AnimationStart::Object(different);
    assert_eq!(
        doc.edit(version, |tx| tx.replace_animation(s, 0, item))
            .err(),
        Some(ModelError::InvalidAnimation)
    );
    assert_eq!(doc.snapshot()?.version(), version);
    let next = doc.edit(version, |tx| {
        tx.remove_animation(s, 0)?;
        tx.remove(b)?;
        Ok(())
    })?;
    assert!(next.model().slide_animations(s)?.is_empty());
    Ok(())
}

#[test]
fn manual_breaks_do_not_create_or_replace_paragraph_targets() -> Result<(), ModelError> {
    let (mut model, slide, _, _) = page()?;
    let target = model.insert_on_slide(slide, shape(Shape::TextBox("EOC\n\n形式\n7".into())))?;
    let mut design = BoxDesign {
        soft_breaks: [1, 2].into(),
        ..BoxDesign::default()
    };
    model.set_box_design(target, design.clone())?;
    let mut effect = SlideAnimation::new(target, AnimationEffect::Appear);
    effect.build = AnimationBuild::Paragraph(1);
    model.set_slide_animations(slide, vec![effect.clone()])?;
    assert_eq!(
        model.animation_paragraphs(target)?.collect::<Vec<_>>(),
        [(0..11, 0), (12..13, 0)]
    );
    for index in [2, u32::MAX] {
        let mut invalid = effect.clone();
        invalid.build = AnimationBuild::Paragraph(index);
        assert_eq!(
            model.set_slide_animations(slide, vec![invalid]),
            Err(ModelError::InvalidAnimation)
        );
    }
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    design.soft_breaks.insert(3);
    let merged = doc.edit(before.version(), |tx| tx.set_box_design(target, design));
    assert_eq!(merged.err(), Some(ModelError::InvalidAnimation));
    let deleted = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(target), &[(11..12, "")])
    });
    assert_eq!(deleted.err(), Some(ModelError::InvalidAnimation));
    assert_eq!(doc.snapshot()?.version(), before.version());
    let changed = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(target), &[(3..4, "")])
    })?;
    assert_eq!(changed.model().slide_animations(slide)?, [effect]);
    assert_eq!(
        changed
            .model()
            .animation_paragraphs(target)?
            .collect::<Vec<_>>(),
        [(0..10, 0), (11..12, 0)]
    );
    Ok(())
}

#[test]
fn direction_easing_repeat_and_target_are_checked_before_publish() -> Result<(), ModelError> {
    let (mut m, s, t, b) = page()?;
    let base = SlideAnimation::new(t, AnimationEffect::Blink);
    m.set_slide_animations(s, vec![base.clone()])?;
    for item in [
        SlideAnimation {
            direction: Some(AnimationDirection::Up),
            ..base.clone()
        },
        SlideAnimation {
            direction: Some(AnimationDirection::DownLeft),
            effect: AnimationEffect::WipeOut,
            ..base.clone()
        },
        SlideAnimation {
            interval_ms: 500,
            ..base.clone()
        },
        SlideAnimation {
            accelerate: 0.4,
            decelerate: 0.7,
            ..base.clone()
        },
        SlideAnimation {
            decelerate: f64::NAN,
            ..base.clone()
        },
        SlideAnimation {
            repeat: Some(f64::INFINITY),
            ..base.clone()
        },
        SlideAnimation {
            repeat: Some(-1.),
            ..base.clone()
        },
        SlideAnimation {
            repeat: None,
            duration_ms: 0,
            ..base.clone()
        },
        SlideAnimation {
            target: b,
            build: AnimationBuild::Words,
            ..base.clone()
        },
        SlideAnimation {
            build: AnimationBuild::Series(0),
            ..base.clone()
        },
        SlideAnimation {
            start: AnimationStart::Bookmark {
                media: t,
                name: "27".into(),
            },
            ..base.clone()
        },
    ] {
        assert_eq!(
            m.set_slide_animations(s, vec![base.clone(), item]),
            Err(ModelError::InvalidAnimation)
        );
        assert_eq!(m.slide_animations(s)?, std::slice::from_ref(&base));
    }
    Ok(())
}

#[test]
fn absolute_relative_and_closed_motion_paths_are_in_slide_units() -> Result<(), ModelError> {
    let size = SlideSize {
        width_emu: 1_000,
        height_emu: 500,
    };
    let d = VectorPath::motion("M.1,.2 L 3e-1 .3 l-.15 .1 c 0 1 .2 .3 .4 .2 Z E", size)?;
    assert_eq!(
        d.segments,
        [
            Segment::Move([100, 100]),
            Segment::Line([300, 150]),
            Segment::Line([150, 200]),
            Segment::Cubic([150, 700], [350, 350], [550, 300]),
            Segment::Close,
        ]
    );
    assert_eq!(
        VectorPath::motion("m0 0 1 1 E L 1 0", size)?.segments,
        [Segment::Move([0, 0]), Segment::Line([1_000, 500])]
    );
    for text in [
        "",
        "M0 1",
        "M0 0 C 0 1",
        "L0 0 Z",
        "M1 2 L 1e9999 0",
        "M0 0 L0 0 @",
        "M0 1 Z Z",
        "M0 0 LNaN -0",
    ] {
        assert_eq!(
            VectorPath::motion(text, size),
            Err(ModelError::InvalidAnimation)
        );
    }
    Ok(())
}

#[test]
fn a_removed_target_cannot_be_published_as_an_initial_snapshot() -> Result<(), ModelError> {
    let (mut draft, slide, title, button) = page()?;
    let mut effect = SlideAnimation::new(title, AnimationEffect::Appear);
    effect.start = AnimationStart::Object(button);
    draft.set_slide_animations(slide, vec![effect])?;
    draft.remove(button)?;
    assert_eq!(
        Document::new(draft).err(),
        Some(ModelError::MissingObject(button))
    );
    let (mut draft, slide, title, _) = page()?;
    draft.set_slide_animations(
        slide,
        vec![SlideAnimation::new(title, AnimationEffect::FadeIn)],
    )?;
    draft.remove(title)?;
    assert_eq!(
        Document::new_read_only(draft).err(),
        Some(ModelError::MissingObject(title))
    );
    Ok(())
}
