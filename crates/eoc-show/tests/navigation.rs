use eoc_model::*;
use eoc_show::media::tracks::Tracks;
use eoc_show::session::{Audience, Command, Error, Mode, Show, Start, Status, Targets};
use eoc_show::timeline::Part;

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

type Result<T> = std::result::Result<T, Error>;

struct Deck {
    model: Model,
    pages: Vec<SlideId>,
    objects: Vec<ObjectId>,
}

fn deck(count: usize) -> Result<Deck> {
    let mut model = Model::default();
    let mut pages = Vec::new();
    let mut objects = Vec::new();
    for _ in 0..count {
        let page = model.begin_slide()?;
        if pages.is_empty() {
            model.set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })?;
        }
        objects.push(model.insert_on_slide(
            page,
            Drawing {
                left_emu: 500,
                top_emu: 500,
                width_emu: 100_000,
                height_emu: 150_000,
                shape: Shape::Rectangle,
            },
        )?);
        pages.push(page);
    }
    Ok(Deck {
        model,
        pages,
        objects,
    })
}

fn timed(wait: u32) -> SlideTransition {
    SlideTransition {
        advance_after_ms: Some(wait),
        ..Default::default()
    }
}

fn start(model: Model) -> Result<Show> {
    let snapshot = Document::new(model)?.snapshot()?;
    Show::new(&snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0)
}

fn visible(show: &Show, object: ObjectId) -> bool {
    let Audience::Slide(page) = show.audience(2).unwrap().1 else {
        panic!("no page")
    };
    page.layers[&(object, Part::Object)].visible
}

#[test]
fn a_returning_custom_show_resumes_its_caller_with_steps_history_and_remaining_time() -> Result<()>
{
    let mut d = deck(5)?;
    let [a, b, c, e, f] = d.pages[..] else {
        panic!()
    };
    d.model.set_custom_shows(vec![
        CustomShow {
            name: "in".into(),
            slides: vec![e, f, e],
        },
        CustomShow {
            name: "deep".into(),
            slides: vec![f],
        },
    ])?;
    let custom = |name: &str, returns| ShowAction::Custom {
        name: name.into(),
        returns,
    };
    d.model
        .set_show_action(d.objects[1], Some(custom("in", true)))?;
    d.model
        .set_show_action(d.objects[3], Some(custom("deep", true)))?;
    d.model.set_slide_animations(
        b,
        vec![
            SlideAnimation::new(d.objects[1], AnimationEffect::Appear),
            SlideAnimation::new(d.objects[1], AnimationEffect::FadeOut),
        ],
    )?;
    let snapshot = Document::new(d.model)?.snapshot()?;
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0)?;
    show.command(Command::NextPage, 100)?;
    show.command(Command::Advance, 200)?;
    assert!(visible(&show, d.objects[1]));
    show.command(Command::Object(d.objects[1]), 300)?;
    assert_eq!((show.current()?, show.returning()?), (Some(e), 1));
    assert_eq!(show.presenter(1)?.1.next.unwrap().slide, f);
    show.command(Command::Object(d.objects[3]), 400)?;
    assert_eq!((show.current()?, show.returning()?), (Some(f), 2));
    let next = show.presenter(1)?.1.next.unwrap();
    assert_eq!(next.slide, e);
    show.command(Command::Advance, 500)?;
    assert_eq!((show.current()?, show.returning()?), (Some(e), 1));
    show.command(Command::Advance, 600)?;
    show.command(Command::Advance, 700)?;
    assert_eq!(show.current()?, Some(e));
    // The next page of the last member is the caller, with its finished step still shown.
    let next = show.presenter(1)?.1.next.unwrap();
    assert_eq!(next.slide, b);
    assert!(next.layers[&(d.objects[1], Part::Object)].visible);
    show.command(Command::Advance, 800)?;
    assert_eq!((show.current()?, show.returning()?), (Some(b), 0));
    assert!(visible(&show, d.objects[1]));
    show.command(Command::PreviousStep, 900)?;
    assert!(!visible(&show, d.objects[1]));
    show.command(Command::PreviousPage, 1000)?;
    assert_eq!(show.current()?, Some(a));

    show.command(Command::Action(&custom("in", false)), 1100)?;
    assert_eq!(show.returning()?, 0);
    assert!(!show.command(Command::Return, 1150)?);
    for at in [1200, 1300, 1400] {
        show.command(Command::NextPage, at)?;
    }
    assert_eq!(show.status(), Status::End);

    let mut early = Show::new(&snapshot, Start::Current(c), Mode::Window, SCREENS, 0)?;
    early.command(Command::Action(&custom("in", true)), 10)?;
    assert!(early.command(Command::Return, 20)?);
    assert_eq!(early.current()?, Some(c));
    assert_eq!(
        early.command(Command::Action(&custom("gone", true)), 30),
        Err(Error::UnknownShow)
    );
    assert_eq!(early.current()?, Some(c));
    Ok(())
}

#[test]
fn time_spent_before_a_custom_show_counts_once_after_returning() -> Result<()> {
    let mut d = deck(3)?;
    d.model.set_custom_shows(vec![CustomShow {
        name: "in".into(),
        slides: vec![d.pages[2]],
    }])?;
    d.model.record_slide_transition(d.pages[0], timed(1000))?;
    let mut show = start(d.model)?;
    let action = ShowAction::Custom {
        name: "in".into(),
        returns: true,
    };
    show.command(Command::Action(&action), 400)?;
    show.command(Command::Return, 5000)?;
    assert_eq!(show.next_turn_ms()?, Some(5600));
    show.command(Command::Tick, 5599)?;
    assert_eq!(show.current()?, Some(d.pages[0]));
    show.command(Command::Tick, 5600)?;
    assert_eq!(show.current()?, Some(d.pages[1]));
    Ok(())
}

#[test]
fn relative_actions_follow_the_path_and_the_end_stays_closed_until_a_step_back() -> Result<()> {
    let mut d = deck(4)?;
    d.model.set_slide_hidden(d.pages[0], true)?;
    d.model.set_slide_hidden(d.pages[3], true)?;
    d.model.set_show_setup(ShowSetup {
        repeat: true,
        ..Default::default()
    })?;
    let p = d.pages.clone();
    let mut show = start(d.model)?;
    assert_eq!(show.current()?, Some(p[1]));
    assert!(!show.command(Command::Action(&ShowAction::LastViewed), 1)?);
    show.command(Command::Action(&ShowAction::Last), 2)?;
    assert_eq!(show.current()?, Some(p[2]));
    show.command(Command::Action(&ShowAction::LastViewed), 3)?;
    assert_eq!(show.current()?, Some(p[1]));
    show.command(Command::Jump(p[3]), 4)?;
    show.command(Command::Action(&ShowAction::First), 5)?;
    assert_eq!(show.current()?, Some(p[1]));
    // Stepping back skips the hidden page that was opened by number.
    show.command(Command::Action(&ShowAction::Previous), 6)?;
    assert_eq!(show.current()?, Some(p[1]));
    show.command(Command::Action(&ShowAction::Next), 7)?;
    show.command(Command::Action(&ShowAction::Next), 8)?;
    assert_eq!(
        show.current()?,
        Some(p[1]),
        "a loop wraps to the first visible page"
    );
    show.command(Command::Action(&ShowAction::End), 9)?;
    assert_eq!(show.status(), Status::End);
    assert_eq!(show.command(Command::Advance, 10), Err(Error::Ended));
    show.command(Command::Tick, 1_000_000)?;
    assert_eq!(show.status(), Status::End);
    show.command(Command::PreviousPage, 1_000_001)?;
    assert_eq!(show.current()?, Some(p[1]));
    Ok(())
}

#[test]
fn ranges_repeats_and_the_nearest_repeated_page_keep_their_place() -> Result<()> {
    let mut d = deck(4)?;
    let p = d.pages.clone();
    d.model.set_custom_shows(vec![CustomShow {
        name: "twice".into(),
        slides: vec![p[0], p[1], p[0], p[2]],
    }])?;
    d.model.set_show_setup(ShowSetup {
        pages: ShowPages::Range {
            first: 2,
            last: Some(3),
        },
        ..Default::default()
    })?;
    let snapshot = Document::new(d.model)?.snapshot()?;
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    assert_eq!(show.current()?, Some(p[1]));
    show.command(Command::Advance, 1)?;
    assert_eq!(show.presenter(1)?.1.next, None);
    show.command(Command::Advance, 2)?;
    assert_eq!(show.status(), Status::End);
    assert!(matches!(
        Show::new(&snapshot, Start::Current(p[0]), Mode::Window, SCREENS, 0),
        Err(Error::WrongPage)
    ));
    let mut twice = Show::new(&snapshot, Start::Custom("twice"), Mode::Window, SCREENS, 0)?;
    twice.command(Command::Advance, 1)?;
    twice.command(Command::Jump(p[0]), 2)?;
    twice.command(Command::Advance, 3)?;
    assert_eq!(twice.current()?, Some(p[2]));
    Ok(())
}

#[test]
fn a_loop_of_zero_waits_moves_on_and_a_long_sleep_lands_where_steady_ticks_do() -> Result<()> {
    let build = |waits: [u32; 3], pause_ms| -> Result<(Show, Vec<SlideId>)> {
        let mut d = deck(3)?;
        for (&page, wait) in d.pages.iter().zip(waits) {
            d.model.record_slide_transition(page, timed(wait))?;
        }
        d.model.set_show_setup(ShowSetup {
            repeat: true,
            pause_ms,
            ..Default::default()
        })?;
        Ok((start(d.model)?, d.pages))
    };
    let (mut spin, _) = build([0; 3], 0)?;
    spin.command(Command::Tick, 4_000_000_000_000)?;
    assert_eq!(spin.status(), Status::Playing);
    for pause in [0, 250] {
        let (mut slow, a) = build([100, 0, 70], pause)?;
        let (mut fast, b) = build([100, 0, 70], pause)?;
        for at in 1..=5_003 {
            slow.command(Command::Tick, at)?;
        }
        fast.command(Command::Tick, 5_003)?;
        let index = |show: &Show, pages: &[SlideId]| {
            let page = show.current().unwrap();
            page.map(|id| pages.iter().position(|&p| p == id))
        };
        assert_eq!(index(&slow, &a), index(&fast, &b));
        assert_eq!(slow.next_turn_ms()?, fast.next_turn_ms()?);
    }
    let (mut rest, pages) = build([10, 10, 10], 500)?;
    rest.command(Command::Tick, 30)?;
    assert_eq!(rest.status(), Status::End);
    assert_eq!(rest.next_turn_ms()?, Some(530));
    rest.command(Command::Tick, 530)?;
    assert_eq!(rest.current()?, Some(pages[0]));
    Ok(())
}

#[test]
fn a_kiosk_takes_only_authored_links_and_restarts_after_idling() -> Result<()> {
    let mut d = deck(3)?;
    d.model.set_slide_link(d.objects[0], Some(d.pages[2]))?;
    d.model.set_show_setup(ShowSetup {
        kind: ShowKind::Kiosk { restart_ms: 1000 },
        ..Default::default()
    })?;
    let mut show = start(d.model)?;
    assert!(!show.command(Command::Advance, 10)?);
    for command in [
        Command::NextPage,
        Command::PreviousPage,
        Command::Jump(d.pages[1]),
        Command::Black(true),
        Command::Pause,
    ] {
        assert_eq!(show.command(command, 10), Err(Error::Restricted));
    }
    assert_eq!(show.current()?, Some(d.pages[0]));
    show.command(Command::Object(d.objects[0]), 900)?;
    assert_eq!(show.current()?, Some(d.pages[2]));
    show.command(Command::Tick, 1899)?;
    assert_eq!(show.current()?, Some(d.pages[2]));
    show.command(Command::Tick, 1900)?;
    assert_eq!(show.current()?, Some(d.pages[0]));
    show.command(Command::Exit, 1901)?;
    assert_eq!(show.status(), Status::Exited);
    Ok(())
}

#[test]
fn ignoring_timings_or_animations_changes_the_session_and_not_the_document() -> Result<()> {
    let mut d = deck(2)?;
    let rule = SlideTransition {
        advance_click: Some(false),
        ..timed(100)
    };
    d.model.record_slide_transition(d.pages[0], rule)?;
    let hidden = SlideAnimation::new(d.objects[0], AnimationEffect::FadeIn);
    d.model.set_slide_animations(d.pages[0], vec![hidden])?;
    let voice = d.model.insert_slide_media(
        d.pages[0],
        Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 100,
            height_emu: 100,
            shape: Shape::Rectangle,
        },
        SlideMedia {
            track: MediaTrack::Narration,
            start: MediaStart::Automatic,
            ..SlideMedia::new(MediaKind::Audio, MediaSource::Relative("1.mp3".into()))
        },
    )?;
    let doc = Document::new(d.model)?;
    let snapshot = doc.snapshot()?;
    let setup = ShowSetup {
        timings: false,
        animations: false,
        narration: false,
        ..Default::default()
    };
    let mut show = Show::with_setup(&snapshot, Start::Beginning, setup, Mode::Window, SCREENS, 0)?;
    let Audience::Slide(page) = show.audience(2)?.1 else {
        panic!()
    };
    assert!(page.layers.is_empty());
    let mut silent = Tracks::new(&snapshot, 0);
    assert_eq!(silent.follow(&mut show, 0)?.start, []);
    assert_eq!(show.next_turn_ms()?, None);
    show.command(Command::Tick, 10_000)?;
    assert_eq!(show.current()?, Some(d.pages[0]));
    show.command(Command::Advance, 10_001)?;
    assert_eq!(show.current()?, Some(d.pages[1]));
    let saved = doc.snapshot()?;
    assert_eq!(saved.version(), snapshot.version());
    assert_eq!(saved.model().slide_transition(d.pages[0])?, &rule);
    let mut plain = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    let mut tracks = Tracks::new(&snapshot, 0);
    assert_eq!(tracks.follow(&mut plain, 0)?.start, [voice]);
    assert!(!visible(&plain, d.objects[0]));
    Ok(())
}

#[test]
fn a_turn_during_a_transition_revokes_its_frame_and_never_reuses_its_sound() -> Result<()> {
    let mut d = deck(3)?;
    for &page in &d.pages {
        d.model.record_slide_transition(
            page,
            SlideTransition {
                effect: TransitionEffect::PushLeft,
                duration_ms: Some(500),
                ..timed(200)
            },
        )?;
    }
    let mut show = start(d.model)?;
    let entry = |show: &Show| {
        let (surface, Audience::Slide(page)) = show.audience(2).unwrap() else {
            panic!()
        };
        (surface, page.transition)
    };
    assert_eq!(entry(&show).1, None);
    show.command(Command::NextPage, 100)?;
    let (surface, first) = entry(&show);
    assert_eq!(first.unwrap().from, d.pages[0]);
    show.command(Command::NextPage, 150)?;
    assert!(!show.accepts(&surface, 2));
    let second = entry(&show).1.unwrap();
    assert_eq!((second.from, second.progress_ms), (d.pages[1], 0));
    assert_ne!(first.unwrap().visit, second.visit);
    show.command(Command::PreviousPage, 200)?;
    assert_eq!(entry(&show).1, None);
    assert_eq!(show.next_turn_ms()?, Some(400));
    show.command(Command::Tick, 400)?;
    let third = entry(&show).1.unwrap();
    assert!(third.visit > second.visit);
    assert_eq!(show.next_turn_ms()?, Some(1100));
    Ok(())
}

#[test]
fn media_clicks_made_before_a_custom_show_are_not_asked_for_again() -> Result<()> {
    use eoc_model::MediaCall;
    use eoc_show::session::MediaCue;
    let mut d = deck(2)?;
    let clip = |name: &str| SlideMedia {
        start: MediaStart::InSequence,
        ..SlideMedia::new(MediaKind::Video, MediaSource::Relative(name.into()))
    };
    let area = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 100,
        height_emu: 100,
        shape: Shape::Rectangle,
    };
    let one = d
        .model
        .insert_slide_media(d.pages[0], area.clone(), clip("1.mp4"))?;
    let two = d
        .model
        .insert_slide_media(d.pages[0], area, clip("2.mp4"))?;
    d.model.set_custom_shows(vec![CustomShow {
        name: "in".into(),
        slides: vec![d.pages[1]],
    }])?;
    let action = ShowAction::Custom {
        name: "in".into(),
        returns: true,
    };
    let mut show = start(d.model)?;
    show.command(Command::Advance, 10)?;
    show.command(Command::Action(&action), 20)?;
    show.command(Command::Advance, 30)?;
    show.command(Command::Advance, 40)?;
    let turn = |page: usize, reverse| MediaCue::Turn {
        page: Some(d.pages[page]),
        reverse,
    };
    let play = |object| MediaCue::Call {
        object,
        call: MediaCall::PlayFrom(0),
        rewind: false,
        ago_ms: 0,
    };
    assert_eq!(
        show.take_media_cues()?,
        [
            turn(0, false),
            play(one),
            turn(1, false),
            turn(0, true),
            play(two),
        ]
    );
    Ok(())
}

#[test]
fn a_timed_page_waits_for_clicks_only_where_someone_can_click() -> Result<()> {
    let build = |kind| -> Result<(Show, Vec<SlideId>)> {
        let mut d = deck(2)?;
        d.model.record_slide_transition(d.pages[0], timed(300))?;
        let endless = SlideAnimation {
            start: AnimationStart::WithPrevious,
            repeat: None,
            ..SlideAnimation::new(d.objects[0], AnimationEffect::GrowShrink)
        };
        let clicked = SlideAnimation::new(d.objects[0], AnimationEffect::Blink);
        d.model
            .set_slide_animations(d.pages[0], vec![endless, clicked])?;
        d.model.set_show_setup(ShowSetup {
            kind,
            ..Default::default()
        })?;
        Ok((start(d.model)?, d.pages))
    };
    let (mut manual, pages) = build(ShowKind::Presenter)?;
    assert_eq!(manual.next_turn_ms()?, None);
    manual.command(Command::Tick, 5_000)?;
    assert_eq!(manual.current()?, Some(pages[0]));
    manual.command(Command::Advance, 5_000)?;
    assert_eq!(manual.next_turn_ms()?, Some(5_800));

    let (mut kiosk, pages) = build(ShowKind::Kiosk { restart_ms: 90_000 })?;
    assert_eq!(kiosk.next_turn_ms()?, Some(300));
    kiosk.command(Command::Tick, 300)?;
    assert_eq!(kiosk.current()?, Some(pages[1]));
    Ok(())
}
