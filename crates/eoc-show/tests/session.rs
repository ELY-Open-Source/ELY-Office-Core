use eoc_model::*;
use eoc_show::session::{
    Audience, AudiencePage, Command, Error, Mode, Show, Start, Status, Targets,
};
use eoc_show::timeline::Part;

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

fn deck() -> Result<(Model, [SlideId; 3], ObjectId), ModelError> {
    let mut m = Model::default();
    let a = m.begin_slide()?;
    m.set_slide_size(SlideSize {
        width_emu: 12_192_000,
        height_emu: 6_858_000,
    })?;
    let object = m.insert_on_slide(
        a,
        Drawing {
            left_emu: 500,
            top_emu: 500,
            width_emu: 100_000,
            height_emu: 150_000,
            shape: Shape::Rectangle,
        },
    )?;
    let b = m.begin_slide()?;
    let c = m.begin_slide()?;
    m.set_slide_hidden(b, true)?;
    m.set_slide_notes(a, "初版往返校验文本".into())?;
    m.set_slide_notes(c, "修订后往返校验文本".into())?;
    m.set_slide_link(object, Some(b))?;
    m.record_comment(
        Comment {
            target: CommentTarget::Slide {
                slide: a,
                x_emu: 10,
                y_emu: 20,
            },
            author: "EOC".into(),
            text: "形式".into(),
            created_unix_ms: 10,
        },
        CommentThread {
            replies: vec![CommentReply {
                author: "EOC".into(),
                text: "形势".into(),
                created_unix_ms: 20,
                parent: None,
            }],
            resolved: false,
        },
    )?;
    m.set_custom_shows(vec![CustomShow {
        name: "EOC".into(),
        slides: vec![c, b, a, c],
    }])?;
    m.set_slide_settings(
        a,
        SlideSettings {
            score: Some(Scoreboard {
                path: Some("analysis.xlsx".into()),
                name: "EOC".into(),
                sheet: "Sheet1".into(),
            }),
            timer: Some(Countdown {
                id: 11,
                seconds: 60,
                spot: TimerSpot::Corner,
                at: None,
                ahead: true,
                ending: TimerEnding::Flash,
                sound: TimerSound::Bell,
            }),
        },
    )?;
    Ok((m, [a, b, c], object))
}

fn page(show: &Show, target: u64) -> AudiencePage {
    let Audience::Slide(page) = show.audience(target).unwrap().1 else {
        panic!()
    };
    page
}

#[test]
fn uncommitted_disk_edits_are_frozen_and_the_audience_never_gets_private_overlays()
-> Result<(), Error> {
    let (m, [a, _, c], _) = deck()?;
    let doc = Document::new(m)?;
    let first = doc.snapshot()?;
    let current = doc.edit(first.version(), |tx| {
        tx.set_slide_notes(a, "示例演示文本".into())
    })?;
    let mut show = Show::new(&current, Start::Beginning, Mode::Fullscreen, SCREENS, 100)?;
    let later = doc.edit(current.version(), |tx| tx.set_slide_notes(a, "形势".into()))?;
    assert_eq!(show.version()?, current.version());
    assert_eq!(show.mode()?, Mode::Fullscreen);
    assert_eq!(show.audience(1).unwrap_err(), Error::WrongDisplay);
    assert_eq!(show.presenter(2).unwrap_err(), Error::WrongDisplay);
    let (front, audience) = show.audience(2)?;
    let (back, speaker) = show.presenter(1)?;
    assert!(show.accepts(&front, 2));
    assert!(!show.accepts(&back, 2));
    assert_eq!(speaker.current.unwrap().slide, a);
    assert_eq!(speaker.next.unwrap().slide, c);
    assert_eq!(speaker.notes, "示例演示文本");
    assert_eq!(speaker.comments.len(), 1);
    assert_eq!(speaker.comments[0].comment.text, "形式");
    assert_eq!(speaker.comments[0].thread.replies[0].text, "形势");
    let public = format!("{audience:?}");
    for private in [
        "示例演示文本",
        "形势",
        "形式",
        "EOC",
        "analysis.xlsx",
        "Sheet1",
        "elapsed_ms",
        "created_unix_ms",
    ] {
        assert!(!public.contains(private));
    }
    show.command(Command::NextPage, 200)?;
    assert!(!show.accepts(&front, 2));
    assert_eq!(show.presenter(1)?.1.notes, "修订后往返校验文本");
    assert_eq!(show.presenter(1)?.1.next, None);
    show.command(Command::Exit, 300)?;
    assert_eq!(show.status(), Status::Exited);
    assert_eq!(show.current(), Err(Error::Exited));
    assert!(!show.accepts(&front, 2));
    assert_eq!(show.command(Command::Tick, 400), Err(Error::Exited));
    assert_eq!(doc.snapshot()?.version(), later.version());
    assert_eq!(doc.saved_revision()?, 0);
    assert_eq!(
        doc.undo(later.version())?.model().slide_notes(a)?,
        "示例演示文本"
    );
    Ok(())
}

#[test]
fn black_is_not_pause_and_output_loss_revokes_every_frame_before_rebinding() -> Result<(), Error> {
    let (m, _, _) = deck()?;
    let state = Document::new(m)?.snapshot()?;
    let mut live = Show::new(&state, Start::Beginning, Mode::Window, SCREENS, 1_000)?;
    assert_eq!(live.mode()?, Mode::Window);
    live.command(Command::ToggleTimer, 1_000)?;
    live.command(Command::Pointer(Some([0., 1.])), 1_050)?;
    assert_eq!(page(&live, 2).pointer, Some([0., 1.]));
    assert_eq!(
        live.command(Command::Pointer(Some([f32::NAN, 0.])), 1_050),
        Err(Error::InvalidPointer)
    );
    live.command(Command::Black(true), 1_100)?;
    assert_eq!(live.audience(2)?.1, Audience::Black);
    live.command(Command::Tick, 1_875)?;
    assert_eq!(live.presenter(1)?.1.elapsed_ms, 875);
    live.command(Command::Black(false), 2_000)?;
    assert_eq!(page(&live, 2).countdown.unwrap().remaining_ms, 59_000);
    let old = live.presenter(1)?.0;
    let safe = live.audience(2)?.0;
    live.command(Command::Detach, 2_250)?;
    assert_eq!(live.targets()?, None);
    assert!(!live.accepts(&old, 1));
    assert!(!live.accepts(&safe, 2));
    assert_eq!(live.status(), Status::Paused);
    assert_eq!(live.presenter(1).unwrap_err(), Error::WrongDisplay);
    assert_eq!(live.audience(2).unwrap_err(), Error::WrongDisplay);
    assert_eq!(
        live.command(Command::Resume, 10_000),
        Err(Error::WrongDisplay)
    );
    assert_eq!(live.command(Command::NextPage, 10_000), Err(Error::Paused));
    let mirror = Targets {
        audience: 1,
        presenter: Some(1),
    };
    live.command(Command::Bind(mirror), 12_000)?;
    assert_eq!(live.presenter(1).unwrap_err(), Error::WrongDisplay);
    assert_eq!(live.targets()?.unwrap().presenter, None);
    assert_eq!(page(&live, 1).pointer, None);
    assert!(!page(&live, 1).countdown.unwrap().running);
    assert_eq!(page(&live, 1).countdown.unwrap().remaining_ms, 58_750);
    live.command(
        Command::Bind(Targets {
            audience: 1,
            presenter: Some(2),
        }),
        15_000,
    )?;
    assert!(!live.accepts(&old, 1));
    assert!(live.presenter(2)?.1.paused);
    live.command(Command::Resume, 20_000)?;
    live.command(Command::Tick, 20_330)?;
    assert_eq!(live.presenter(2)?.1.elapsed_ms, 1_580);
    assert_eq!(page(&live, 1).countdown.unwrap().remaining_ms, 58_420);
    live.command(Command::ToggleTimer, 20_330)?;
    live.command(Command::Tick, 21_000)?;
    assert_eq!(page(&live, 1).countdown.unwrap().remaining_ms, 58_420);
    live.command(Command::ToggleTimer, 21_000)?;
    live.command(Command::Tick, 80_000)?;
    assert_eq!(page(&live, 1).countdown.unwrap().remaining_ms, 0);
    live.command(Command::ToggleTimer, 80_000)?;
    assert!(page(&live, 1).countdown.unwrap().running);
    live.command(Command::ResetTimer, 80_800)?;
    let timer = page(&live, 1).countdown.unwrap();
    assert!(!timer.running);
    assert_eq!(timer.remaining_ms, 60_000);
    assert_eq!(
        live.command(Command::Detach, 79_999),
        Err(Error::InvalidTime)
    );
    assert_eq!(live.targets()?, None);
    assert_eq!(live.status(), Status::Paused);
    Ok(())
}

#[test]
fn hidden_pages_are_skipped_or_explicitly_addressed_and_repeats_keep_their_place()
-> Result<(), Error> {
    let (m, [a, b, c], object) = deck()?;
    let state = Document::new_read_only(m)?.snapshot()?;
    let mut live = Show::new(&state, Start::Current(b), Mode::Fullscreen, SCREENS, 0)?;
    assert_eq!(live.current()?, Some(b));
    assert_eq!(live.presenter(1)?.1.next.unwrap().slide, c);
    live.command(Command::PreviousPage, 1)?;
    assert_eq!(live.current()?, Some(a));
    live.command(Command::Object(object), 2)?;
    assert_eq!(live.current()?, Some(b));
    assert_eq!(
        live.command(Command::Object(object), 3),
        Err(Error::WrongPage)
    );
    live.command(Command::Advance, 4)?;
    assert_eq!(live.current()?, Some(c));
    assert_eq!(live.command(Command::ToggleTimer, 4), Err(Error::NoTimer));
    live.command(Command::Advance, 5)?;
    assert_eq!(live.status(), Status::End);
    assert_eq!(live.audience(2)?.1, Audience::End);
    assert_eq!(live.presenter(1)?.1.notes, "");
    live.command(Command::PreviousStep, 6)?;
    assert_eq!(live.current()?, Some(c));
    assert!(matches!(
        Show::new(&state, Start::Custom("X"), Mode::Window, SCREENS, 0),
        Err(Error::UnknownShow)
    ));
    let mut custom = Show::new(&state, Start::Custom("EOC"), Mode::Window, SCREENS, 0)?;
    assert_eq!(custom.current()?, Some(c));
    assert_eq!(custom.presenter(1)?.1.next.unwrap().slide, a);
    for (i, page) in [Some(a), Some(c), None].into_iter().enumerate() {
        custom.command(Command::Advance, i as u64)?;
        assert_eq!(custom.current()?, page);
    }
    custom.command(Command::Jump(b), 4)?;
    assert_eq!(custom.current()?, Some(b));
    let (mut m, ids, _) = deck()?;
    for id in ids {
        m.set_slide_hidden(id, true)?;
    }
    let hidden = Document::new(m)?.snapshot()?;
    assert!(matches!(
        Show::new(&hidden, Start::Beginning, Mode::Window, SCREENS, 0),
        Err(Error::NoPages)
    ));
    Ok(())
}

#[test]
fn clicks_consume_one_group_and_auto_advance_at_a_tie_consumes_only_one_turn() -> Result<(), Error>
{
    let (mut m, [a, _, c], object) = deck()?;
    m.set_slide_animations(
        a,
        vec![SlideAnimation {
            duration_ms: 200,
            ..SlideAnimation::new(object, AnimationEffect::FadeIn)
        }],
    )?;
    m.record_slide_transition(
        a,
        SlideTransition {
            advance_after_ms: Some(300),
            ..Default::default()
        },
    )?;
    m.record_slide_transition(
        c,
        SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(500),
            advance_after_ms: Some(500),
            advance_click: Some(false),
            ..Default::default()
        },
    )?;
    let snapshot = Document::new(m)?.snapshot()?;
    let run = || Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 1_000);
    let mut show = run()?;
    let key = (object, Part::Object);
    assert!(!page(&show, 2).layers[&key].visible || page(&show, 2).layers[&key].opacity == 0.);
    show.command(Command::Advance, 1_800)?;
    show.command(Command::Tick, 1_900)?;
    let mid = page(&show, 2).layers[&key].opacity;
    assert!(mid > 0. && mid < 1.);
    show.command(Command::PreviousStep, 1_901)?;
    assert_eq!(show.current()?, Some(a));
    show.command(Command::Advance, 2_000)?;
    show.command(Command::Advance, 2_500)?;
    assert_eq!(show.current()?, Some(c));
    assert!(!show.command(Command::Advance, 2_750)?);
    assert_eq!(page(&show, 2).transition.unwrap().progress_ms, 250);
    let mut tie = run()?;
    tie.command(Command::Advance, 2_000)?;
    tie.command(Command::Tick, 2_500)?;
    assert_eq!(tie.current()?, Some(c));
    assert!(tie.command(Command::NextPage, 2_500)?);
    assert_eq!(tie.current()?, Some(c));
    assert!(tie.command(Command::NextPage, 2_500)?);
    assert_eq!(tie.status(), Status::End);
    let mut other = run()?;
    other.command(Command::Advance, 2_000)?;
    other.command(Command::Tick, 2_750)?;
    assert_eq!(page(&show, 2), page(&other, 2));
    show.command(Command::Tick, 3_000)?;
    assert!(page(&show, 2).transition.is_none());
    show.command(Command::Tick, 3_500)?;
    assert_eq!(show.status(), Status::End);
    show.command(Command::PreviousPage, 3_501)?;
    show.command(Command::PreviousPage, 3_502)?;
    assert_eq!(show.current()?, Some(a));
    assert_eq!(page(&show, 2).layers[&key].opacity, 1.);
    assert_eq!(show.command(Command::Tick, 2_000), Err(Error::InvalidTime));
    Ok(())
}

#[test]
fn a_later_keypress_survives_delayed_delivery_of_the_automatic_turn() -> Result<(), Error> {
    let (mut model, [a, _, c], _) = deck()?;
    model.record_slide_transition(
        a,
        SlideTransition {
            advance_after_ms: Some(300),
            ..Default::default()
        },
    )?;
    let snapshot = Document::new(model)?.snapshot()?;
    for frame_at_deadline in [false, true] {
        let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 30)?;
        if frame_at_deadline {
            show.command(Command::Tick, 330)?;
            assert_eq!(show.current()?, Some(c));
        }
        assert!(show.command(Command::NextPage, 331)?);
        assert_eq!(show.status(), Status::End);
        show.command(Command::PreviousPage, 332)?;
        assert_eq!(show.current()?, Some(c));
        show.command(Command::PreviousPage, 333)?;
        assert_eq!(show.current()?, Some(a));
    }
    Ok(())
}
