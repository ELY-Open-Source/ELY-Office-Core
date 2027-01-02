use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::slide::Deck;
use crate::{
    AnimationEffect, AnimationStart, CommentThread, Countdown, CustomShow, MorphMode, PageDesign,
    SlideAnimation, SlideDesign, SlideGuide, SlideLayer, SlideLayout, SlideMaster, SlidePaint,
    SlidePaper, SlideSection, SlideSettings, Theme, ThemeColor, TimerEnding, TimerSound, TimerSpot,
};

fn design() -> SlideDesign {
    use ThemeColor::*;
    let slots = [
        Dark1,
        Light1,
        Dark2,
        Light2,
        Accent1,
        Accent2,
        Accent3,
        Accent4,
        Accent5,
        Accent6,
        Hyperlink,
        FollowedHyperlink,
    ];
    let theme = Theme {
        major: "1".into(),
        minor: "1".into(),
        colors: slots.map(|slot| (slot, [1, 2, 3])).into(),
    };
    let mut design = SlideDesign::default();
    design.themes.insert("theme1.xml".into(), theme);
    design.masters.insert(
        "master1.xml".into(),
        SlideMaster {
            theme: Some("theme1.xml".into()),
            layer: SlideLayer::default(),
        },
    );
    design.layouts.insert(
        "layout1.xml".into(),
        SlideLayout {
            master: "master1.xml".into(),
            layer: SlideLayer::default(),
        },
    );
    design
}

fn sound(source: MediaSource) -> TransitionSound {
    TransitionSound::Play {
        name: "1".into(),
        source,
        looped: true,
    }
}

// Every page-level field of the only page differs from its default.
fn full() -> Result<(Model, SlideId, ObjectId)> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    model.set_slide_design(design())?;
    let mut local = PageDesign {
        layout: Some("layout1.xml".into()),
        ..Default::default()
    };
    local.layer.background = Some(SlidePaint::Theme(ThemeColor::Accent1));
    model.set_page_design(page, local)?;
    let shape = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 100,
        height_emu: 100,
        shape: Shape::Rectangle,
    };
    let id = model.insert(Object::Drawing(shape))?;
    model.set_slide_animations(page, vec![SlideAnimation::new(id, AnimationEffect::FadeIn)])?;
    model.set_slide_hidden(page, true)?;
    model.set_slide_guides(page, vec![SlideGuide::Vertical(1)])?;
    model.set_slide_notes(page, "2".into())?;
    model.set_slide_settings(
        page,
        SlideSettings {
            score: None,
            timer: Some(Countdown {
                id: 7,
                seconds: 5,
                spot: TimerSpot::Top,
                at: None,
                ahead: false,
                ending: TimerEnding::None,
                sound: TimerSound::None,
            }),
        },
    )?;
    model.record_slide_transition(
        page,
        SlideTransition {
            effect: TransitionEffect::Morph(MorphMode::Word),
            advance_click: Some(false),
            ..Default::default()
        },
    )?;
    model.record_slide_sound(
        page,
        Some(sound(MediaSource::Embedded {
            mime: "audio/wav".into(),
            bytes: Arc::from([1].as_slice()),
        })),
    )?;
    model.record_notes_layout(
        page,
        Arc::new(SlidePaper {
            background: Some([4, 5, 6]),
            ..Default::default()
        }),
    )?;
    model.record_comment(
        crate::Comment {
            target: CommentTarget::Slide {
                slide: page,
                x_emu: 1,
                y_emu: 1,
            },
            author: "EOC".into(),
            created_unix_ms: 0,
            text: "3".into(),
        },
        CommentThread::default(),
    )?;
    model.set_slide_sections(vec![SlideSection {
        name: "4".into(),
        first: page,
    }])?;
    model.set_custom_shows(vec![CustomShow {
        name: "5".into(),
        slides: vec![page],
    }])?;
    model.set_show_action(
        id,
        Some(ShowAction::Custom {
            name: "5".into(),
            returns: true,
        }),
    )?;
    model.deck.sources.insert(page, page);
    Ok((model, page, id))
}

#[test]
fn every_page_field_is_copied_or_reported() -> Result<()> {
    let (source, page, id) = full()?;
    for theme in [SlideThemeMode::KeepSource, SlideThemeMode::UseDestination] {
        let mut host = Model::default();
        host.begin_slide()?;
        host.set_slide_design(design())?;
        // The same name must not stand in for the show of the source file.
        host.set_custom_shows(vec![CustomShow {
            name: "5".into(),
            slides: host.slides().to_vec(),
        }])?;
        let own = host.deck.clone();
        let how = SlideTransfer {
            theme,
            ..Default::default()
        };
        let report = host.paste_slides(&source, &[page], 1, &how)?;
        let to = report.slides[0];
        let has = |kind| {
            report
                .losses
                .iter()
                .any(|loss| loss.slide == page && loss.kind == kind)
        };
        // A new field stops this pattern from compiling. Copy it or add a loss, then check it here.
        let Deck {
            origin,
            order,
            cache: _,
            settings,
            transitions,
            sounds,
            notes,
            animations,
            timers,
            guides: _,
            design,
            page_designs,
            hidden,
            size,
            setup,
            notes_master,
            handout_master,
            notes_layouts,
            sections,
            shows,
            show,
            sources,
        } = &host.deck;
        assert_eq!(order.len(), 2);
        let timer = settings[&to].timer.unwrap();
        assert_eq!(timer.seconds, 5);
        assert_eq!(timers.get(&timer.id), Some(&to));
        assert_eq!(transitions.get(&to), source.deck.transitions.get(&page));
        assert_eq!(sounds.get(&to), source.deck.sounds.get(&page));
        assert_eq!(notes.get(&to), source.deck.notes.get(&page));
        assert_eq!(animations[&to][0].target, report.objects[&id]);
        assert_eq!(
            page_designs[&to].layer.background,
            Some(SlidePaint::Theme(ThemeColor::Accent1))
        );
        assert!(hidden.contains(&to));
        assert!(has(SlideLossKind::Guides));
        assert!(notes_layouts.is_empty() && has(SlideLossKind::NotesLayout));
        assert!(has(SlideLossKind::Section("4".into())));
        assert!(has(SlideLossKind::CustomShow("5".into())));
        assert!(has(SlideLossKind::CustomShowAction("5".into())));
        assert_eq!(host.show_action(report.objects[&id])?, None);
        assert!(!sources.contains_key(&to));
        assert_eq!(host.comments().count(), 1);
        // The rest describes the destination file and stays as it was.
        assert_eq!(*origin, own.origin);
        assert_eq!(*design, own.design);
        assert_eq!((*size, *setup), (own.size, own.setup));
        assert_eq!(*notes_master, own.notes_master);
        assert_eq!(*handout_master, own.handout_master);
        assert_eq!(
            (sections, shows, show),
            (&own.sections, &own.shows, &own.show)
        );
    }
    Ok(())
}

#[test]
fn every_object_field_has_a_decision() -> Result<()> {
    let (source, page, id) = full()?;
    let mut model = source.fork();
    model.set_slide_object_settings(
        id,
        crate::SlideObjectSettings {
            name: "!!1".into(),
            ..Default::default()
        },
    )?;
    model.set_drawing_style(
        id,
        crate::DrawingStyle {
            angle: 60_000,
            ..Default::default()
        },
    )?;
    model.set_show_action(id, Some(ShowAction::Next))?;
    model.set_slide_media(
        id,
        Some(crate::SlideMedia::new(
            crate::MediaKind::Audio,
            MediaSource::Absolute("/1.wav".into()),
        )),
    )?;
    for theme in [SlideThemeMode::KeepSource, SlideThemeMode::UseDestination] {
        let how = SlideTransfer {
            theme,
            ..Default::default()
        };
        let mut host = Model::default();
        let first = host.begin_slide()?;
        host.set_slide_design(design())?;
        let whole = host.paste_slides(&model, &[page], 1, &how)?;
        let selected = model.select_objects(page, &[id])?;
        let single = host.paste_slide_objects(&model, &selected, first, &how)?;
        for (copy, to) in [
            (whole.objects[&id], whole.slides[0]),
            (single.objects[&id], first),
        ] {
            // A new field stops this pattern from compiling, as in the page test.
            let Entry {
                object,
                style,
                source,
                runs: _,
                paragraph: _,
                properties,
                revisions,
                decided,
                joined,
                divided,
                formats,
                slide,
                slide_object,
                box_design,
                slide_link,
                show_action,
                slide_frame,
                slide_media,
                drawing_style,
                picture_layout,
                picture_anchor,
                picture_layer,
                equation_sizes,
                equation_alignment,
                fitted,
            } = host.entry(copy)?;
            let old = model.entry(id)?;
            assert_eq!(*object, old.object);
            assert_eq!(*slide_object, old.slide_object);
            assert_eq!(*show_action, old.show_action);
            assert_eq!(*slide_media, old.slide_media);
            assert_eq!(*drawing_style, old.drawing_style);
            assert_eq!(*slide, Some(to));
            assert!(source.is_none() && slide_link.is_none() && slide_frame.is_none());
            assert!(formats.is_none() && box_design.is_none());
            // Word structures are refused before anything is copied.
            assert!(style.is_none() && properties.is_none() && revisions.is_none());
            assert!(decided.is_none() && joined.is_none() && divided.is_none());
            assert!(picture_layout.is_none() && picture_anchor.is_none());
            assert!(picture_layer.is_none() && fitted.is_none());
            assert!(equation_sizes.is_none() && equation_alignment.is_none());
        }
    }
    Ok(())
}

#[test]
fn format_limits_become_losses() -> Result<()> {
    let (mut source, page, id) = full()?;
    source.record_slide_sound(page, Some(sound(MediaSource::Absolute("/1.wav".into()))))?;
    let how = SlideTransfer {
        limits: SlideLimits {
            no_morph: true,
            no_custom_show_actions: true,
            embedded_sounds_only: true,
            uniform_click: true,
            joined_overflow: true,
            effects: BTreeSet::from([(page, 0)]),
        },
        ..Default::default()
    };
    let mut host = Model::default();
    host.begin_slide()?;
    host.set_slide_design(design())?;
    let report = host.paste_slides(&source, &[page], 0, &how)?;
    let to = report.slides[0];
    let transition = host.slide_transition(to)?;
    assert_eq!(transition.effect, TransitionEffect::FadeSmoothly);
    assert_eq!(transition.advance_click, None);
    assert_eq!(host.slide_sound(to)?, None);
    assert!(host.slide_animations(to)?.is_empty());
    for (object, kind) in [
        (
            None,
            SlideLossKind::Transition(TransitionEffect::Morph(MorphMode::Word)),
        ),
        (None, SlideLossKind::AdvanceClick(false)),
        (None, SlideLossKind::SoundLink("/1.wav".into())),
        (Some(id), SlideLossKind::Animation(0)),
    ] {
        assert!(
            report
                .losses
                .iter()
                .any(|loss| loss.object == object && loss.kind == kind)
        );
    }
    Ok(())
}

type Step = (char, AnimationStart, u32);

fn steps(empty: bool, list: &[Step], kept: &str) -> Result<(Vec<Step>, usize)> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let mut ids = BTreeMap::new();
    for &(name, ..) in list {
        let shape = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 100,
            height_emu: 100,
            shape: Shape::Rectangle,
        };
        ids.insert(name, model.insert(Object::Drawing(shape))?);
    }
    let effects = list
        .iter()
        .map(|(name, start, delay)| {
            let mut effect = SlideAnimation::new(ids[name], AnimationEffect::FadeIn);
            effect.start = start.clone();
            effect.delay_ms = *delay;
            effect.repeat_for_ms = Some(900);
            effect.stop_on_click = true;
            effect
        })
        .collect();
    model.set_slide_animations(page, effects)?;
    let mut host = Model::default();
    let to = host.begin_slide()?;
    if !empty {
        let shape = Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 1,
            height_emu: 1,
            shape: Shape::Ellipse,
        });
        let own = host.insert(shape)?;
        host.set_slide_animations(to, vec![SlideAnimation::new(own, AnimationEffect::FadeIn)])?;
    }
    let chosen: Vec<_> = kept.chars().map(|name| ids[&name]).collect();
    let selected = model.select_objects(page, &chosen)?;
    let report = host.paste_slide_objects(&model, &selected, to, &Default::default())?;
    let result = host.slide_animations(to)?[usize::from(!empty)..]
        .iter()
        .map(|effect| {
            assert_eq!(effect.repeat_for_ms, Some(900));
            assert!(effect.stop_on_click);
            let name = chosen
                .iter()
                .position(|id| report.objects[id] == effect.target)
                .unwrap();
            (
                kept.chars().nth(name).unwrap(),
                effect.start.clone(),
                effect.delay_ms,
            )
        })
        .collect();
    let lost = report
        .losses
        .iter()
        .filter(|loss| loss.kind == SlideLossKind::AnimationSequence)
        .count();
    Ok((result, lost))
}

#[test]
fn copied_effects_keep_their_time_or_report_the_change() -> Result<()> {
    use AnimationStart::*;
    let list = [
        ('a', Click, 0),
        ('b', WithPrevious, 200),
        ('c', WithPrevious, 300),
        ('d', WithBlock, 100),
        ('e', AfterPrevious, 40),
        ('f', WithPrevious, 50),
    ];
    // The missing effect only supplied an offset, which the copy now holds itself.
    assert_eq!(
        steps(true, &list, "acd")?,
        (
            vec![
                ('a', Click, 0),
                ('c', WithBlock, 500),
                ('d', WithBlock, 100)
            ],
            0
        )
    );
    // Without its first effect a step waits for a click of its own.
    assert_eq!(
        steps(true, &list, "bd")?,
        (vec![('b', Click, 200), ('d', WithBlock, 100)], 1)
    );
    // The end of another effect now decides the begin.
    assert_eq!(
        steps(true, &list, "ae")?,
        (vec![('a', Click, 0), ('e', AfterPrevious, 40)], 1)
    );
    assert_eq!(
        steps(true, &list, "af")?,
        (vec![('a', Click, 0), ('f', AfterPrevious, 90)], 1)
    );
    // Effects that start with the page still do so on an empty page only.
    let opening = [('a', WithPrevious, 10), ('b', WithPrevious, 20)];
    assert_eq!(steps(true, &opening, "b")?, (vec![('b', WithBlock, 30)], 0));
    assert_eq!(steps(false, &opening, "a")?, (vec![('a', Click, 10)], 1));
    Ok(())
}

#[test]
fn a_split_group_hands_its_action_to_members_without_one() -> Result<()> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let ids = [0, 200].map(|left_emu| {
        let shape = Drawing {
            left_emu,
            top_emu: 0,
            width_emu: 100,
            height_emu: 100,
            shape: Shape::Rectangle,
        };
        model.insert(Object::Drawing(shape)).unwrap()
    });
    model.set_show_action(ids[0], Some(ShowAction::End))?;
    let document = crate::Document::new(model)?;
    let start = document.snapshot()?;
    let split = document.edit(start.version(), |tx| {
        let selected = tx.model().select_objects(page, &ids)?;
        let group = tx.group_objects(&selected)?;
        tx.set_show_action(group, Some(ShowAction::Next))?;
        let selected = tx.model().select_objects(page, &[group])?;
        assert!(tx.split_groups(&selected)?.losses.is_empty());
        Ok(())
    })?;
    assert_eq!(split.model().show_action(ids[0])?, Some(&ShowAction::End));
    assert_eq!(split.model().show_action(ids[1])?, Some(&ShowAction::Next));
    Ok(())
}

#[test]
fn splitting_an_animated_group_reports_the_effects_that_end_with_it() -> Result<()> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let ids = [0, 200].map(|left_emu| {
        let shape = Drawing {
            left_emu,
            top_emu: 0,
            width_emu: 100,
            height_emu: 100,
            shape: Shape::Rectangle,
        };
        model.insert(Object::Drawing(shape)).unwrap()
    });
    let document = crate::Document::new(model)?;
    let mut group = None;
    let grouped = document.edit(document.snapshot()?.version(), |tx| {
        let selected = tx.model().select_objects(page, &ids)?;
        let id = tx.group_objects(&selected)?;
        group = Some(id);
        let effects = [id, ids[0]].map(|id| SlideAnimation::new(id, AnimationEffect::Appear));
        tx.set_slide_animations(page, effects.to_vec())
    })?;
    let group = group.unwrap();
    let split = document.edit(grouped.version(), |tx| {
        let selected = tx.model().select_objects(page, &[group])?;
        let result = tx.split_groups(&selected)?;
        assert_eq!(result.objects, ids);
        assert_eq!(
            result.losses,
            [SlideLoss {
                slide: page,
                object: Some(group),
                kind: SlideLossKind::AnimationTarget(group),
            }]
        );
        Ok(())
    })?;
    let kept = split.model().slide_animations(page)?;
    assert_eq!(kept.iter().map(|e| e.target).collect::<Vec<_>>(), [ids[0]]);
    Ok(())
}
