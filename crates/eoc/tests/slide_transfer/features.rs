use eoc::model::{
    BoxDesign, BoxOverflow, BoxProperties, CustomShow, Format, MorphMode, ShowAction,
    SlideTransition, TransitionEffect, TransitionSound,
};
use eoc::{Action, ActionState};

use super::*;

const SHOW: &str = "746184030";
const NAME: &str = "!!746184031";
const FONT: &str = "EOC 746184032";

fn sound(source: MediaSource) -> TransitionSound {
    TransitionSound::Play {
        name: "1.wav".into(),
        source,
        looped: true,
    }
}

fn wave() -> TransitionSound {
    sound(MediaSource::Embedded {
        mime: "audio/wav".into(),
        bytes: Arc::from(b"RIFF\x04\0\0\0WAVE".as_slice()),
    })
}

fn has(report: &SlidePaste, test: impl Fn(&SlideLossKind) -> bool) -> bool {
    report.losses.iter().any(|loss| test(&loss.kind))
}

// Objects: a clipped text box, a shape with a relative action, a shape that opens a show.
fn rich(
    session: &mut Session<'_>,
    format: FileFormat,
) -> Result<(DocumentId, Snapshot), FileError> {
    let odp = matches!(format, Odp(_));
    let id = session.create(format)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let page = start.model().slides()[0];
    let edited = document.edit(start.version(), |tx| {
        tx.insert_slide(1)?;
        let text = tx.insert_on_slide(page, drawing(0, Shape::TextBox(TEXT[0].into())))?;
        let next = tx.insert_on_slide(page, drawing(1_800_000, Shape::Ellipse))?;
        let show = tx.insert_on_slide(page, drawing(3_600_000, Shape::Rectangle))?;
        let mut settings = tx.model().slide_object_settings(text)?.clone();
        settings.name = NAME.into();
        tx.set_slide_object_settings(text, settings)?;
        let (vertical, horizontal) = if odp {
            (BoxOverflow::Clip, Some(true))
        } else {
            (BoxOverflow::Ellipsis, None)
        };
        tx.set_box_design(
            text,
            BoxDesign {
                properties: BoxProperties {
                    vertical_overflow: Some(vertical),
                    clip_horizontal: horizontal,
                    ..Default::default()
                },
                ..Default::default()
            },
        )?;
        tx.set_show_action(next, Some(ShowAction::Next))?;
        if !odp {
            tx.set_custom_shows(vec![CustomShow {
                name: SHOW.into(),
                slides: vec![page],
            }])?;
            let name = SHOW.into();
            tx.set_show_action(
                show,
                Some(ShowAction::Custom {
                    name,
                    returns: true,
                }),
            )?;
        }
        let effect = if odp {
            TransitionEffect::PushUp
        } else {
            TransitionEffect::Morph(MorphMode::Word)
        };
        tx.set_all_slide_transitions(SlideTransition {
            effect,
            duration_ms: Some(700),
            advance_click: Some(false),
            advance_after_ms: Some(3_000),
            ..Default::default()
        })?;
        tx.set_slide_sound(page, Some(wave()))?;
        let mut first = SlideAnimation::new(text, AnimationEffect::GrowShrink);
        first.repeat = None;
        first.repeat_for_ms = Some(1_250);
        let mut block = SlideAnimation::new(next, AnimationEffect::GrowShrink);
        block.start = AnimationStart::WithPrevious;
        block.delay_ms = 200;
        block.repeat = None;
        block.stop_on_click = true;
        let mut last = SlideAnimation::new(show, AnimationEffect::FadeIn);
        last.start = AnimationStart::WithBlock;
        last.delay_ms = 100;
        tx.set_slide_animations(page, vec![first, block, last])
    })?;
    let bytes = session.encode(&edited, eoc::SaveTarget::NewFile)?;
    let id = session.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok((id, snapshot))
}

#[test]
fn show_features_travel_or_are_reported() -> Test {
    for source in [Pptx(Transitional), Odp(V1_4)] {
        for target in FORMATS {
            for theme in [KeepSource, UseDestination] {
                let mut session = Session::default();
                let (_, donor) = rich(&mut session, source)?;
                let host = sample(&mut session, target)?;
                let old = donor.model();
                let page = old.slides()[0];
                let (pasted, report) = session.paste_slides(
                    host.snapshot.version(),
                    &donor,
                    &paste(&[page], 1),
                    theme,
                )?;
                let saved = reopen(&mut session, &pasted)?;
                let odp = matches!(target, Odp(_));
                let pptx = matches!(source, Pptx(_));
                for (model, to) in [
                    (pasted.model(), report.slides[0]),
                    (saved.model(), saved.model().slides()[1]),
                ] {
                    let new = layers(model, to);
                    let transition = model.slide_transition(to)?;
                    let expected = old.slide_transition(page)?.effect;
                    if pptx && odp {
                        assert_eq!(transition.effect, TransitionEffect::FadeSmoothly);
                    } else {
                        assert_eq!(transition.effect, expected);
                    }
                    assert_eq!(transition.duration_ms, Some(700));
                    assert_eq!(transition.advance_after_ms, Some(3_000));
                    assert_eq!(transition.on_click(), odp);
                    assert_eq!(model.slide_sound(to)?, old.slide_sound(page)?);
                    assert_eq!(model.slide_object_settings(new[0])?.name, NAME);
                    let value = model.effective_box(new[0])?;
                    let overflow = match (pptx, odp) {
                        (true, true) => (BoxOverflow::Visible, false),
                        (true, false) => (BoxOverflow::Ellipsis, false),
                        (false, _) => (BoxOverflow::Clip, true),
                    };
                    assert_eq!((value.vertical_overflow, value.clip_horizontal), overflow);
                    assert_eq!(model.show_action(new[1])?, Some(&ShowAction::Next));
                    assert_eq!(model.show_action(new[2])?, None);
                    let effects = model.slide_animations(to)?;
                    assert_eq!(effects.len(), 3);
                    assert_eq!(effects[0].repeat_for_ms, Some(1_250));
                    assert!(effects[1].stop_on_click);
                    assert_eq!(
                        (&effects[2].start, effects[2].delay_ms),
                        (&AnimationStart::WithBlock, 100)
                    );
                }
                use SlideLossKind::*;
                assert_eq!(
                    has(&report, |kind| matches!(
                        kind,
                        Transition(TransitionEffect::Morph(_))
                    )),
                    pptx && odp
                );
                assert_eq!(has(&report, |kind| *kind == Overflow), pptx && odp);
                assert_eq!(has(&report, |kind| *kind == AdvanceClick(false)), odp);
                assert_eq!(
                    has(&report, |kind| *kind == CustomShowAction(SHOW.into())),
                    pptx
                );
                assert_eq!(has(&report, |kind| *kind == CustomShow(SHOW.into())), pptx);
                assert!(!has(&report, |kind| matches!(
                    kind,
                    SoundLink(_) | AnimationSequence
                )));
                // The model already names the show action, so the markup does not repeat it.
                assert!(!has(
                    &report,
                    |kind| matches!(kind, Markup { name, .. } if name == "hlinkClick")
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn copied_objects_keep_actions_names_overflow_and_a_valid_first_step() -> Test {
    for target in FORMATS {
        for theme in [KeepSource, UseDestination] {
            let mut session = Session::default();
            let (_, donor) = rich(&mut session, Pptx(Strict))?;
            let host = sample(&mut session, target)?;
            let page = donor.model().slides()[0];
            let ids = layers(donor.model(), page);
            // The page already has effects, so the copies must not join its last step.
            let (pasted, report) = session.paste_slides(
                host.snapshot.version(),
                &donor,
                &SlidePasteTarget::Objects {
                    selection: donor.model().select_objects(page, &ids[1..])?,
                    slide: host.slides[0],
                },
                theme,
            )?;
            let saved = reopen(&mut session, &pasted)?;
            for (model, to) in [
                (pasted.model(), host.slides[0]),
                (saved.model(), saved.model().slides()[0]),
            ] {
                let new = layers(model, to);
                let copies = &new[new.len() - 2..];
                assert_eq!(model.show_action(copies[0])?, Some(&ShowAction::Next));
                assert_eq!(model.show_action(copies[1])?, None);
                let effects: Vec<_> = model
                    .slide_animations(to)?
                    .iter()
                    .filter(|effect| copies.contains(&effect.target))
                    .collect();
                assert_eq!(effects.len(), 2);
                assert_eq!(effects[0].start, AnimationStart::Click);
                assert!(effects[0].stop_on_click);
                assert_eq!(effects[1].start, AnimationStart::WithBlock);
                assert_eq!(model.slide_animations(to)?.len(), 5);
            }
            assert!(has(&report, |kind| *kind
                == SlideLossKind::CustomShowAction(SHOW.into())));
            assert!(has(&report, |kind| *kind == SlideLossKind::AnimationSequence));
        }
    }
    Ok(())
}

#[test]
fn linked_and_missing_sounds_are_named_when_they_stay_behind() -> Test {
    for (target, link, kept) in [
        (Odp(V1_4), "/eoc/1.wav", true),
        (Pptx(Transitional), "/eoc/1.wav", false),
        (Odp(V1_2), "eoc/1.wav", false),
    ] {
        let mut session = Session::default();
        let base = sample(&mut session, Odp(V1_4))?;
        let source = session
            .document(base.id)?
            .edit(base.snapshot.version(), |tx| {
                tx.set_slide_sound(
                    base.slides[2],
                    Some(sound(MediaSource::from_link(link.into())?)),
                )
            })?;
        let host = sample(&mut session, target)?;
        let (pasted, report) = session.paste_slides(
            host.snapshot.version(),
            &source,
            &paste(&base.slides[2..], 0),
            KeepSource,
        )?;
        assert_eq!(
            has(&report, |kind| *kind
                == SlideLossKind::SoundLink(link.into())),
            !kept
        );
        let saved = reopen(&mut session, &pasted)?;
        let model = saved.model();
        assert_eq!(model.slide_sound(model.slides()[0])?.is_some(), kept);
    }
    // The sound part is gone from the source file. The rest of the page still travels.
    for theme in [KeepSource, UseDestination] {
        let mut session = Session::default();
        let (_, donor) = rich(&mut session, Pptx(Transitional))?;
        let bytes = session.encode(&donor, eoc::SaveTarget::NewFile)?;
        let bytes = rewrite(&bytes, |name, text| {
            if name.starts_with("ppt/slides/_rels/") {
                text.replace(".wav\"", ".lost.wav\"")
            } else {
                text
            }
        });
        let id = session.open_bytes(&bytes)?;
        let source = session.document(id)?.snapshot()?;
        let host = sample(&mut session, Pptx(Transitional))?;
        let (pasted, report) = session.paste_slides(
            host.snapshot.version(),
            &source,
            &paste(&source.model().slides()[..1], 0),
            theme,
        )?;
        assert!(has(&report, |kind| matches!(
            kind,
            SlideLossKind::SoundLink(_)
        )));
        let saved = reopen(&mut session, &pasted)?;
        let model = saved.model();
        assert_eq!(model.slide_sound(model.slides()[0])?, None);
        assert!(matches!(
            model.slide_transition(model.slides()[0])?.effect,
            TransitionEffect::Morph(_)
        ));
    }
    Ok(())
}

#[test]
fn only_embedded_fonts_of_the_copied_text_are_reported() -> Test {
    for (family, expected) in [(FONT, true), ("EOC", false)] {
        let mut session = Session::default();
        let base = sample(&mut session, Pptx(Transitional))?;
        let edited = session
            .document(base.id)?
            .edit(base.snapshot.version(), |tx| {
                let id = layers(tx.model(), base.slides[0])[0];
                let format = Format {
                    font_family: Some(family.into()),
                    ..Default::default()
                };
                tx.set_text_format(id, 0..TEXT[0].len(), format)
            })?;
        let bytes = session.encode(&edited, eoc::SaveTarget::NewFile)?;
        let list = format!(
            r#"<p:embeddedFontLst><p:embeddedFont><p:font typeface="{FONT}"/></p:embeddedFont></p:embeddedFontLst></p:presentation>"#
        );
        let bytes = rewrite(&bytes, |name, text| {
            if name == "ppt/presentation.xml" {
                text.replace("</p:presentation>", &list)
            } else {
                text
            }
        });
        let id = session.open_bytes(&bytes)?;
        let source = session.document(id)?.snapshot()?;
        for target in [Pptx(Transitional), Odp(V1_4)] {
            let host = sample(&mut session, target)?;
            let (_, report) = session.preview_slide_paste(
                host.snapshot.version(),
                &source,
                &paste(&source.model().slides()[..1], 0),
                KeepSource,
            )?;
            assert_eq!(
                has(&report, |kind| *kind
                    == SlideLossKind::EmbeddedFont(FONT.into())),
                expected
            );
        }
    }
    Ok(())
}

#[test]
fn the_clipboard_object_is_pasted_selected_and_undone_as_one_step() -> Test {
    let mut session = Session::default();
    let (id, donor) = rich(&mut session, Pptx(Transitional))?;
    let page = donor.model().slides()[0];
    let text = layers(donor.model(), page)[0];
    let host = sample(&mut session, Odp(V1_4))?;
    let side = std::num::NonZeroU64::new(952_500).unwrap();
    let layout = eoc::Layout {
        content_width_emu: side,
        content_height_emu: side,
    };
    let mut view = session.attach_view(host.id, layout)?;
    let start = host.snapshot.version();
    let state = |session: &Session<'_>, view: &_, version| {
        session.action_state(view, version, Action::Paste)
    };
    assert!(matches!(
        state(&session, &view, start),
        ActionState::Disabled(_)
    ));
    assert_eq!(
        session
            .paste_clipboard(&mut view, start, host.slides[1], KeepSource)
            .err(),
        Some(FileError::Model(ModelError::InvalidLocation))
    );
    session.set_clipboard_source(id, text)?;
    assert_eq!(state(&session, &view, start), ActionState::Available);
    let (outcome, report) =
        session.paste_clipboard(&mut view, start, host.slides[1], KeepSource)?;
    assert_eq!(view.selection(), Some(report.objects[&text]));
    assert_eq!(outcome.action(Action::Undo), Some(ActionState::Available));
    assert!(has(&report, |kind| *kind == SlideLossKind::Overflow));
    let undone = session.document(host.id)?.undo(outcome.version())?;
    assert_eq!(undone.model().order(), host.snapshot.model().order());
    assert!(!session.document(host.id)?.can_undo(undone.version())?);
    Ok(())
}

#[test]
fn a_picture_that_leaves_its_placeholder_is_reported() -> Test {
    for (theme, expected) in [(KeepSource, false), (UseDestination, true)] {
        let mut session = Session::default();
        let base = sample(&mut session, Pptx(Transitional))?;
        let bytes = session.encode(&base.snapshot, eoc::SaveTarget::NewFile)?;
        let first = slide_parts(&bytes)[0].clone();
        let bytes = rewrite(&bytes, |name, text| {
            if name != first {
                return text;
            }
            let at = text.find("<p:pic").unwrap();
            let (head, tail) = text.split_at(at);
            head.to_owned()
                + &tail.replacen(
                    "<p:nvPr/>",
                    r#"<p:nvPr><p:ph type="pic" idx="7"/></p:nvPr>"#,
                    1,
                )
        });
        let id = session.open_bytes(&bytes)?;
        let source = session.document(id)?.snapshot()?;
        let host = sample(&mut session, Pptx(Transitional))?;
        let (pasted, report) = session.paste_slides(
            host.snapshot.version(),
            &source,
            &paste(&source.model().slides()[..1], 0),
            theme,
        )?;
        let lost = report.losses.iter().any(|loss| {
            loss.object.is_some()
                && matches!(&loss.kind, SlideLossKind::Markup { name, .. } if name == "ph")
        });
        assert_eq!(lost, expected);
        reopen(&mut session, &pasted)?;
    }
    Ok(())
}
