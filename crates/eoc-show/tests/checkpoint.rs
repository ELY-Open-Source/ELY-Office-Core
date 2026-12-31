use eoc_model::*;
use eoc_show::media::tracks::{Tracks, Turn};
use eoc_show::media::{self, Failure, Player, State, Voice};
use eoc_show::session::{
    Audience, AudiencePage, Checkpoint, CheckpointError, Command, Error, Mode, Restored,
    ScorePlace, ScoreReport, Show, Start, Status, Targets,
};

const MP4: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");
const NOTE: &str = "note-7F";
const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

struct Deck {
    model: Model,
    pages: [SlideId; 3],
    first: ObjectId,
    second: ObjectId,
    movie: ObjectId,
}

fn deck() -> Result<Deck, ModelError> {
    let mut model = Model::default();
    let pages = [
        model.begin_slide()?,
        model.begin_slide()?,
        model.begin_slide()?,
    ];
    let [a, b, c] = pages;
    model.set_slide_size(SlideSize {
        width_emu: 12_192_000,
        height_emu: 6_858_000,
    })?;
    let mut add = |page| {
        model.insert_on_slide(
            page,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 640_000,
                height_emu: 360_000,
                shape: Shape::Rectangle,
            },
        )
    };
    let first = add(a)?;
    let second = add(a)?;
    let movie = add(c)?;
    let mut video = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: MP4.into(),
        },
    );
    video.duration_ms = Some(2000);
    video.bookmarks = vec![MediaBookmark {
        name: "M".into(),
        position_ms: 300,
    }];
    model.record_slide_media(movie, video)?;
    model.set_slide_hidden(b, true)?;
    model.set_slide_notes(a, NOTE.into())?;
    model.set_slide_animations(
        a,
        vec![
            SlideAnimation {
                duration_ms: 400,
                ..SlideAnimation::new(first, AnimationEffect::FadeIn)
            },
            SlideAnimation {
                start: AnimationStart::Object(second),
                duration_ms: 700,
                ..SlideAnimation::new(second, AnimationEffect::FadeOut)
            },
        ],
    )?;
    model.record_slide_transition(
        c,
        SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(500),
            advance_after_ms: Some(400),
            ..Default::default()
        },
    )?;
    model.set_slide_settings(
        a,
        SlideSettings {
            score: Some(Scoreboard {
                path: Some("book-7F.xlsx".into()),
                name: "book-7F".into(),
                sheet: "S".into(),
            }),
            timer: Some(Countdown {
                id: 5,
                seconds: 60,
                spot: TimerSpot::Top,
                at: None,
                ahead: true,
                ending: TimerEnding::Flash,
                sound: TimerSound::Bell,
            }),
        },
    )?;
    Ok(Deck {
        model,
        pages,
        first,
        second,
        movie,
    })
}

fn begin(snapshot: &Snapshot) -> Result<Show, Error> {
    Show::new(snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0)
}

fn reload(snapshot: &Snapshot, record: &Checkpoint, now: u64) -> Result<Restored, Error> {
    let bytes = record.encode();
    let decoded = Checkpoint::decode(&bytes).unwrap();
    assert_eq!(&decoded, record);
    Show::restore(snapshot, &decoded, now)
}

fn same(a: &Show, b: &Show) -> Result<(), Error> {
    assert_eq!(a.status(), b.status());
    assert_eq!(a.current()?, b.current()?);
    assert_eq!(a.elapsed_ms()?, b.elapsed_ms()?);
    assert_eq!(a.audience(2)?.1, b.audience(2)?.1);
    let (a, b) = (a.presenter(1)?.1, b.presenter(1)?.1);
    assert_eq!((a.current, a.next), (b.current, b.next));
    Ok(())
}

fn same_route(a: &Show, b: &Show) -> Result<(), Error> {
    same(a, b)?;
    assert_eq!(a.setup()?, b.setup()?);
    assert_eq!(a.returning()?, b.returning()?);
    assert_eq!(a.next_turn_ms()?, b.next_turn_ms()?);
    let (x, y) = (a.describe()?, b.describe()?);
    assert_eq!((x.visit, x.next, x.timeline), (y.visit, y.next, y.timeline));
    let shown = a.presenter(1)?.1.next.map(|frame| frame.slide);
    assert_eq!(x.next, shown);
    assert_eq!(a.transition_frames()?, b.transition_frames()?);
    Ok(())
}

const TRIP: &str = "trip-7F";

fn looping() -> Result<Deck, ModelError> {
    let mut deck = deck()?;
    let [a, _, c] = deck.pages;
    deck.model.set_custom_shows(vec![
        CustomShow {
            name: "other".into(),
            slides: vec![a],
        },
        CustomShow {
            name: TRIP.into(),
            slides: vec![c, a, c],
        },
    ])?;
    deck.model.set_show_setup(ShowSetup {
        repeat: true,
        pause_ms: 200,
        ..Default::default()
    })?;
    Ok(deck)
}

fn trip() -> ShowAction {
    ShowAction::Custom {
        name: TRIP.into(),
        returns: true,
    }
}

#[test]
fn a_linked_show_returns_and_a_loop_continues_from_every_cut() -> Result<(), Error> {
    let deck = looping()?;
    let [a, _, c] = deck.pages;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let trip = trip();
    let script = [
        (50, Command::Advance),
        (150, Command::Action(&trip)),
        (400, Command::Tick),
        (700, Command::Advance),
        (720, Command::Advance),
        (800, Command::Action(&trip)),
        (900, Command::Action(&ShowAction::LastViewed)),
        (950, Command::Return),
        (990, Command::Tick),
        (1_000, Command::Return),
        (1_050, Command::Tick),
        (1_100, Command::NextPage),
        (1_350, Command::Tick),
        (1_999, Command::Tick),
        (2_000, Command::Tick),
        (2_000, Command::Advance),
        (2_199, Command::Tick),
        (2_200, Command::Tick),
        (2_300, Command::NextPage),
        (9_000, Command::Tick),
        (9_100, Command::Action(&ShowAction::End)),
        (9_900, Command::Tick),
        (10_000, Command::PreviousPage),
        (10_100, Command::PreviousPage),
    ];
    let mut path = Vec::new();
    for cut in 0..script.len() {
        let mut original = begin(&snapshot)?;
        for &(at, command) in &script[..=cut] {
            original.command(command, at)?;
        }
        path.push((original.current()?, original.returning()?));
        let now = 5_000_000 + script[cut].0;
        let mut copy = reload(&snapshot, &original.checkpoint(&[])?, now)?.show;
        copy.command(Command::Bind(SCREENS), now)?;
        copy.command(Command::Resume, now)?;
        same_route(&original, &copy)?;
        for &(at, command) in &script[cut + 1..] {
            assert_eq!(
                original.command(command, at),
                copy.command(command, 5_000_000 + at),
                "cut {cut} at {at}"
            );
            same_route(&original, &copy)?;
        }
    }
    let first = [
        (Some(a), 0),
        (Some(c), 1),
        (Some(c), 1),
        (Some(a), 1),
        (Some(a), 1),
        (Some(c), 2),
        (Some(a), 2),
        (Some(a), 1),
        (Some(a), 1),
        (Some(a), 0),
        (Some(a), 0),
        (Some(c), 0),
        (Some(c), 0),
        (Some(c), 0),
        (None, 0),
        (None, 0),
        (None, 0),
        (Some(a), 0),
    ];
    assert_eq!(path[..first.len()], first);
    assert_eq!(path[20..22], [(None, 0), (None, 0)], "a closed show stays");
    Ok(())
}

#[test]
fn a_route_record_names_no_show_and_refuses_a_changed_route() -> Result<(), Error> {
    let deck = looping()?;
    let [a, _, c] = deck.pages;
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let trip = trip();
    let mut show = begin(&snapshot)?;
    show.command(Command::Action(&trip), 100)?;
    show.command(Command::Tick, 200)?;
    let record = show.checkpoint(&[])?;
    let bytes = record.encode();
    assert!(!bytes.windows(TRIP.len()).any(|w| w == TRIP.as_bytes()));

    type Edit = Box<dyn Fn(&mut Transaction<'_>) -> Result<(), ModelError>>;
    let push = *snapshot.model().slide_transition(c)?;
    let edits: [Edit; 4] = [
        Box::new(move |tx| {
            tx.set_slide_transition(
                c,
                SlideTransition {
                    effect: TransitionEffect::PushUp,
                    ..push
                },
            )
        }),
        Box::new(move |tx| tx.set_slide_link(deck.first, Some(c))),
        Box::new(move |tx| tx.set_show_action(deck.first, Some(ShowAction::End))),
        Box::new(move |tx| {
            tx.set_custom_shows(vec![CustomShow {
                name: TRIP.into(),
                slides: vec![a, c],
            }])
        }),
    ];
    for edit in edits {
        let changed = snapshot.preview_edit(|tx| edit(tx))?;
        assert_eq!(
            Show::restore(&changed, &record, 0).err(),
            Some(Error::WrongCheckpoint)
        );
    }
    // The options of the running show come from its record.
    let plain = snapshot.preview_edit(|tx| tx.set_show_setup(ShowSetup::default()))?;
    let resumed = Show::restore(&plain, &record, 0)?.show;
    assert_eq!(resumed.setup()?, show.setup()?);
    Ok(())
}

#[test]
fn a_forged_record_is_refused_or_harmless() -> Result<(), Error> {
    let snapshot = Document::new(looping()?.model)?.snapshot()?;
    let trip = trip();
    let mut show = begin(&snapshot)?;
    show.command(Command::Advance, 50)?;
    show.command(Command::Action(&trip), 100)?;
    show.command(Command::Tick, 200)?;
    let bytes = show.checkpoint(&[])?.encode();
    let words = bytes.len() / 8 - 1;
    let mut refused = 0;
    for word in 1..words {
        for value in [0, 1, 2, 7, u64::MAX] {
            let mut bad = bytes.clone();
            bad[word * 8..][..8].copy_from_slice(&value.to_le_bytes());
            let sum = bad[..words * 8]
                .iter()
                .fold(0xcbf2_9ce4_8422_2325, |sum: u64, &byte| {
                    (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
                });
            bad[words * 8..].copy_from_slice(&sum.to_le_bytes());
            let restored = Checkpoint::decode(&bad)
                .ok()
                .and_then(|record| Show::restore(&snapshot, &record, 0).ok());
            let Some(Restored { mut show, .. }) = restored else {
                refused += 1;
                continue;
            };
            for command in [
                Command::Bind(SCREENS),
                Command::Resume,
                Command::Tick,
                Command::Return,
                Command::NextPage,
                Command::PreviousPage,
            ] {
                let _ = show.command(command, 10);
            }
            let _ = (show.audience(2), show.transition_frames());
        }
    }
    assert!(refused > words);
    Ok(())
}

#[test]
fn a_restored_show_matches_the_original_through_every_later_step() -> Result<(), Error> {
    let deck = deck()?;
    let [a, b, _] = deck.pages;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let script = [
        (0, Command::ToggleTimer),
        (100, Command::Advance),
        (300, Command::Object(deck.second)),
        (600, Command::Black(true)),
        (700, Command::Tick),
        (800, Command::Black(false)),
        (900, Command::Advance),
        (1_100, Command::Tick),
        (1_700, Command::PreviousStep),
        (1_800, Command::PreviousStep),
        (1_900, Command::Jump(b)),
        (2_100, Command::PreviousPage),
        (2_200, Command::PlaceScores(ScorePlace::Corner)),
        (2_300, Command::FocusTimer(false)),
        (59_900, Command::Tick),
        (60_100, Command::Tick),
        (60_200, Command::NextPage),
        (60_300, Command::NextPage),
        (60_400, Command::PreviousPage),
        (60_900, Command::Tick),
        (61_100, Command::PreviousPage),
        (61_500, Command::Tick),
        (61_500, Command::Advance),
        (61_600, Command::Jump(a)),
        (61_700, Command::Pause),
        (61_800, Command::Tick),
        (61_900, Command::Resume),
        (62_000, Command::Tick),
    ];
    assert!(follows(&snapshot, &script)? > 0);

    let (snapshot, button) = steps()?;
    let script = [
        (120, Command::Tick),
        (250, Command::Advance),
        (300, Command::Advance),
        (420, Command::Object(button)),
        (500, Command::PreviousStep),
        (640, Command::Tick),
        (700, Command::Advance),
        (760, Command::Object(button)),
        (900, Command::Advance),
        (950, Command::Advance),
        (1_000, Command::PreviousStep),
        (1_100, Command::PreviousStep),
        (1_300, Command::Pause),
        (1_400, Command::Resume),
        (2_900, Command::Advance),
        (3_000, Command::Advance),
        (3_100, Command::Advance),
        (3_200, Command::NextPage),
        (3_300, Command::PreviousPage),
        (3_400, Command::PreviousStep),
        (3_500, Command::Object(button)),
        (3_600, Command::Tick),
    ];
    follows(&snapshot, &script)?;
    Ok(())
}

/// A page with endless, blocked, hidden, reset, reversed and branch effects.
fn steps() -> Result<(Snapshot, ObjectId), Error> {
    use AnimationStart::*;
    let mut deck = deck()?;
    let (first, second) = (deck.first, deck.second);
    let item = |target, effect, start| SlideAnimation {
        start,
        duration_ms: 400,
        ..SlideAnimation::new(target, effect)
    };
    let mut items = vec![
        item(first, AnimationEffect::GrowShrink, WithPrevious),
        item(second, AnimationEffect::Blink, AfterPrevious),
        item(second, AnimationEffect::Appear, Click),
        item(first, AnimationEffect::FadeIn, WithBlock),
        item(first, AnimationEffect::FlyOut, AfterPrevious),
        item(second, AnimationEffect::ZoomOut, Click),
        item(first, AnimationEffect::Appear, Click),
        item(first, AnimationEffect::GrowShrink, Object(second)),
    ];
    items[0].repeat = None;
    items[0].stop_on_click = true;
    items[2].delay_ms = 90;
    items[2].exit = AnimationEnd::HideOnClick;
    items[4].exit = AnimationEnd::Reset;
    items[5].auto_reverse = true;
    items[5].repeat = None;
    items[5].repeat_for_ms = Some(1_100);
    items[6].exit = AnimationEnd::HideOnClick;
    items[7].repeat = None;
    items[7].stop_on_click = true;
    deck.model.set_slide_animations(deck.pages[0], items)?;
    deck.model.record_slide_transition(
        deck.pages[0],
        SlideTransition {
            advance_click: Some(false),
            ..Default::default()
        },
    )?;
    Ok((Document::new(deck.model)?.snapshot()?, second))
}

#[test]
fn every_timing_input_that_changes_playback_refuses_an_older_record() -> Result<(), Error> {
    let source = deck()?;
    let page = source.pages[0];
    let doc = Document::new(source.model)?;
    let base = doc.snapshot()?;
    let record = begin(&base)?.checkpoint(&[])?;
    let changes: [fn(&mut SlideAnimation); 12] = [
        |item| item.effect = AnimationEffect::WipeIn,
        |item| item.repeat = None,
        |item| item.repeat = Some(2.5),
        |item| item.repeat_for_ms = Some(300),
        |item| item.stop_on_click = true,
        |item| item.auto_reverse = true,
        |item| item.exit = AnimationEnd::Hide,
        |item| item.exit = AnimationEnd::HideOnClick,
        |item| item.exit = AnimationEnd::Reset,
        |item| item.build = AnimationBuild::Background,
        |item| item.accelerate = 0.5,
        |item| item.start = AnimationStart::WithPrevious,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut item = base.model().slide_animations(page)?[0].clone();
        change(&mut item);
        let version = doc.snapshot()?.version();
        let edited = doc.edit(version, |tx| tx.replace_animation(page, 0, item))?;
        assert_eq!(
            Show::restore(&edited, &record, 0).err(),
            Some(Error::WrongCheckpoint),
            "change {index}"
        );
    }
    let mut item = base.model().slide_animations(page)?[0].clone();
    item.stop_on_click = false;
    let version = doc.snapshot()?.version();
    let same = doc.edit(version, |tx| tx.replace_animation(page, 0, item))?;
    assert!(Show::restore(&same, &record, 0).is_ok());
    Ok(())
}

/// Restores after every command and compares each later step. Returns the bells that rang.
fn follows(snapshot: &Snapshot, script: &[(u64, Command<'_>)]) -> Result<usize, Error> {
    let mut rang = 0;
    for cut in 0..script.len() {
        let mut original = begin(snapshot)?;
        for &(at, command) in &script[..=cut] {
            original.command(command, at)?;
            original.ring()?;
        }
        const SHIFT: u64 = 7_000_000;
        let now = SHIFT + script[cut].0;
        let playing = original.status() != Status::Paused;
        let mut copy = reload(snapshot, &original.checkpoint(&[])?, now)?.show;
        assert_eq!(copy.status(), Status::Paused);
        assert_eq!(copy.targets()?, None);
        assert_eq!(copy.audience(2).unwrap_err(), Error::WrongDisplay);
        assert_eq!(copy.interrupted()?, playing);
        assert_eq!(copy.ring()?, []);
        copy.command(Command::Bind(SCREENS), now)?;
        if playing {
            copy.command(Command::Resume, now)?;
        }
        same(&original, &copy)?;
        for &(at, command) in &script[cut + 1..] {
            assert_eq!(
                original.command(command, at),
                copy.command(command, SHIFT + at),
                "cut {cut} at {at}"
            );
            let bells = original.ring()?;
            rang += bells.len();
            assert_eq!(bells, copy.ring()?, "cut {cut} at {at}");
            same(&original, &copy)?;
        }
    }
    Ok(rang)
}

/// A bookmark reveals an object whose own trigger enlarges the movie.
fn branches() -> Result<(Snapshot, Deck, ObjectId), Error> {
    let mut deck = deck()?;
    let last = deck.pages[2];
    let shape = Drawing {
        left_emu: 0,
        top_emu: 720_000,
        width_emu: 640_000,
        height_emu: 360_000,
        shape: Shape::Rectangle,
    };
    let note = deck.model.insert_on_slide(last, shape)?;
    let item = |target, effect, start| SlideAnimation {
        start,
        duration_ms: 400,
        ..SlideAnimation::new(target, effect)
    };
    let mark = AnimationStart::Bookmark {
        media: deck.movie,
        name: "M".into(),
    };
    deck.model.set_slide_animations(
        last,
        vec![
            item(note, AnimationEffect::FadeIn, mark),
            item(
                deck.movie,
                AnimationEffect::GrowShrink,
                AnimationStart::Object(note),
            ),
            item(note, AnimationEffect::FadeOut, AnimationStart::Click),
        ],
    )?;
    deck.model
        .record_slide_transition(last, SlideTransition::default())?;
    let snapshot = Document::new(std::mem::take(&mut deck.model))?.snapshot()?;
    Ok((snapshot, deck, note))
}

#[test]
fn started_triggers_and_bookmarks_are_restored_without_running_again() -> Result<(), Error> {
    let (snapshot, deck, note) = branches()?;
    let (last, movie) = (deck.pages[2], deck.movie);
    let mark = Command::Bookmark {
        media: movie,
        name: "M",
    };
    let script = [
        (10, Command::Jump(last)),
        (100, mark),
        (250, Command::Tick),
        (300, Command::Object(note)),
        (450, Command::Tick),
        (700, Command::Advance),
        (800, Command::PreviousStep),
        (900, mark),
        (1_000, Command::Object(note)),
        (1_100, Command::Tick),
    ];
    follows(&snapshot, &script)?;

    let mut show = begin(&snapshot)?;
    let mut tracks = Tracks::new(&snapshot, 0);
    show.command(Command::Jump(last), 0)?;
    tracks.follow(&mut show, 0)?;
    let open = || Player::open(&snapshot, last, movie, 2000, None).unwrap();
    tracks.play(open(), 0).unwrap();
    let reached = tracks.tick(400).unwrap();
    assert!(show.pass_bookmarks(&reached, 400)?);
    let players: Vec<_> = tracks.players().collect();
    let Restored {
        show: mut copy,
        media,
    } = reload(&snapshot, &show.checkpoint(&players)?, 9_000)?;
    let mut again = Tracks::restore(&snapshot, &copy, 9_000)?;
    again.recall(open(), &media[0].1, 9_000).unwrap();
    copy.command(Command::Bind(SCREENS), 9_000)?;
    copy.command(Command::Resume, 9_000)?;
    assert_eq!(again.follow(&mut copy, 9_000)?, Turn::default());
    same(&show, &copy)?;
    for ms in [50, 200, 900] {
        let old = tracks.tick(400 + ms).unwrap();
        let new = again.tick(9_000 + ms).unwrap();
        assert!(!show.pass_bookmarks(&old, 400 + ms)?);
        assert!(!copy.pass_bookmarks(&new, 9_000 + ms)?);
        same(&show, &copy)?;
    }
    Ok(())
}

#[test]
fn a_half_played_sequence_is_restored_at_its_step_and_only_with_its_rules() -> Result<(), Error> {
    let mut deck = deck()?;
    let (first, second) = (deck.first, deck.second);
    let page = deck.pages[0];
    let step = |effect, branch| SlideAnimation {
        start: AnimationStart::Object(second),
        branch,
        duration_ms: 400,
        ..SlideAnimation::new(first, effect)
    };
    let items = vec![
        step(AnimationEffect::GrowShrink, AnimationBranch::Standard),
        step(AnimationEffect::Blink, AnimationBranch::Continued),
        step(AnimationEffect::FadeOut, AnimationBranch::Continued),
    ];
    deck.model.set_slide_animations(page, items)?;
    let doc = Document::new(deck.model)?;
    let base = doc.snapshot()?;
    let click = Command::Object(second);
    let script = [
        (50, click),
        (150, click),
        (300, Command::Tick),
        (700, click),
        (800, click),
        (900, click),
        (1_000, Command::Tick),
        (1_100, click),
    ];
    follows(&base, &script)?;
    let record = begin(&base)?.checkpoint(&[])?;
    let rules = |restart, next| AnimationBranch::Custom { restart, next };
    for (index, branch) in [
        (0, rules(AnimationRestart::Never, AnimationNext::Seek)),
        (
            0,
            rules(AnimationRestart::WhenNotActive, AnimationNext::Keep),
        ),
        (1, AnimationBranch::Standard),
    ] {
        let mut item = base.model().slide_animations(page)?[index].clone();
        item.branch = branch;
        let version = doc.snapshot()?.version();
        let edited = doc.edit(version, |tx| tx.replace_animation(page, index, item))?;
        assert_eq!(
            Show::restore(&edited, &record, 0).err(),
            Some(Error::WrongCheckpoint)
        );
        doc.undo(edited.version())?;
    }
    Ok(())
}

#[test]
fn another_path_origin_refuses_an_older_record() -> Result<(), Error> {
    let mut source = deck()?;
    let page = source.pages[0];
    let line = AnimationEffect::Path("M 0 0 L 0.1 0 E".into());
    let mut item = SlideAnimation::new(source.first, line);
    source
        .model
        .set_slide_animations(page, vec![item.clone()])?;
    let doc = Document::new(source.model)?;
    let base = doc.snapshot()?;
    let record = begin(&base)?.checkpoint(&[])?;
    item.motion.origin = MotionOrigin::Parent;
    let edited = doc.edit(base.version(), |tx| tx.replace_animation(page, 0, item))?;
    let restored = Show::restore(&edited, &record, 0);
    assert_eq!(restored.err(), Some(Error::WrongCheckpoint));
    Ok(())
}

#[test]
fn the_refresh_rate_does_not_change_the_state_at_a_given_time() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let run = |step: u64| {
        let mut show = begin(&snapshot)?;
        let mut now = 0;
        for (at, command) in [
            (0, Command::ToggleTimer),
            (130, Command::Advance),
            (250, Command::Object(deck.second)),
            (900, Command::NextPage),
            (1_111, Command::Tick),
        ] {
            while now + step < at {
                now += step;
                show.command(Command::Tick, now)?;
            }
            show.command(command, at)?;
            now = at;
        }
        Ok::<_, Error>(show)
    };
    let reference = run(10_000)?;
    for step in [7, 16, 33, 41] {
        same(&reference, &run(step)?)?;
    }
    Ok(())
}

#[test]
fn a_record_fits_only_matching_pages_and_holds_no_text() -> Result<(), Error> {
    let source = deck()?;
    let doc = Document::new(source.model)?;
    let snapshot = doc.snapshot()?;
    let mut show = begin(&snapshot)?;
    show.allow_scores(source.pages[0])?;
    let request = show.request_scores(source.pages[0])?;
    let rows = vec![vec!["score-7F".into()]];
    show.report_scores(
        &request,
        ScoreReport::Rows {
            rows,
            settled: true,
        },
    )?;
    show.command(Command::Advance, 100)?;
    show.command(Command::Tick, 250)?;
    let record = show.checkpoint(&[])?;
    let bytes = record.encode();
    for private in [NOTE, "book-7F", "score-7F"] {
        assert!(
            !bytes
                .windows(private.len())
                .any(|w| w == private.as_bytes())
        );
    }

    // The same pages in another process have other identifiers.
    let twin = deck()?;
    let other = Document::new(twin.model)?.snapshot()?;
    let mut copy = reload(&other, &record, 0)?.show;
    copy.command(Command::Bind(SCREENS), 0)?;
    let page = |show: &Show| match show.audience(2).unwrap().1 {
        Audience::Slide(page) => page,
        output => panic!("{output:?}"),
    };
    let (old, new) = (page(&show), page(&copy));
    assert_eq!(new.slide, twin.pages[0]);
    assert_eq!(new.scores, None, "permission is not restored");
    let pose = |page: &AudiencePage, id| {
        let layer = page.layers.iter().find(|((object, _), _)| *object == id);
        *layer.unwrap().1
    };
    assert_eq!(pose(&old, source.first), pose(&new, twin.first));
    assert!((0.01..0.99).contains(&pose(&new, twin.first).opacity));

    let edited = doc.edit(snapshot.version(), |tx| {
        tx.set_slide_notes(source.pages[2], "changed".into())
    })?;
    assert_eq!(
        Show::restore(&edited, &record, 0).err(),
        Some(Error::WrongCheckpoint)
    );
    for at in 0..bytes.len() {
        let mut bad = bytes.clone();
        bad[at] ^= 0x40;
        let expected = if at < 8 {
            CheckpointError::UnknownFormat
        } else {
            CheckpointError::Damaged
        };
        assert_eq!(Checkpoint::decode(&bad), Err(expected), "byte {at}");
        assert!(Checkpoint::decode(&bytes[..at]).is_err(), "length {at}");
    }
    Ok(())
}

#[test]
fn media_returns_to_its_position_without_playing_or_counting_bookmarks() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let mut show = begin(&snapshot)?;
    show.command(Command::NextPage, 10)?;
    let open = || Player::open(&snapshot, deck.pages[2], deck.movie, 2000, None).unwrap();
    let mut player = open();
    player.command(media::Command::Play, 0).unwrap();
    let passed = player.command(media::Command::Tick, 450).unwrap();
    assert_eq!(passed.crossings.len(), 1);
    let stale = player.request();
    let restored = reload(&snapshot, &show.checkpoint(&[&player])?, 0)?;
    let [(id, ref point)] = restored.media[..] else {
        panic!("{:?}", restored.media)
    };
    assert_eq!((id, point.position_ms), (deck.movie, 450));
    assert_eq!(point.state, State::Playing);

    let mut fresh = open();
    fresh.recall(point, 9_000).unwrap();
    let status = fresh.status();
    assert_eq!((status.state, status.position_ms), (State::Paused, 450));
    assert_eq!(status.gain, 0.);
    assert!(fresh.presentation_offset_us(&stale, 450_000, 0).is_err());
    let quiet = fresh.command(media::Command::Tick, 9_500).unwrap();
    assert_eq!((quiet.position_ms, quiet.crossings.len()), (450, 0));
    let resumed = fresh.command(media::Command::Play, 9_500).unwrap();
    assert!(resumed.crossings.is_empty());
    let later = fresh.command(media::Command::Tick, 9_600).unwrap();
    assert_eq!((later.position_ms, later.crossings.len()), (550, 0));

    let past = media::Point {
        position_ms: 2_001,
        ..point.clone()
    };
    let pages = media::Point {
        pages_left: 2,
        ..point.clone()
    };
    let marks = media::Point {
        passed: vec![1],
        ..point.clone()
    };
    let loud = media::Point {
        volume: 100_001,
        ..point.clone()
    };
    let before = fresh.status();
    for (bad, reason) in [
        (past, Failure::InvalidTime),
        (pages, Failure::InvalidTime),
        (marks, Failure::InvalidTime),
        (loud, Failure::InvalidVolume),
    ] {
        assert_eq!(fresh.recall(&bad, 10_000).unwrap_err().reason, reason);
        assert_eq!(fresh.status(), before);
    }
    let request = fresh.request();
    fresh.fail(&request, Failure::DeviceUnavailable).unwrap();
    assert_eq!(fresh.point().state, State::Paused);
    assert_eq!(fresh.point().position_ms, 550);
    tracks_continue_after_a_rebuild()
}

fn tracks_continue_after_a_rebuild() -> Result<(), Error> {
    let mut deck = deck()?;
    let [first, hidden, last] = deck.pages;
    let movie = deck.movie;
    let mut clip = deck.model.slide_media(movie)?.unwrap().clone();
    clip.start = MediaStart::InSequence;
    deck.model.set_slide_media(movie, Some(clip))?;
    deck.model
        .record_slide_transition(last, SlideTransition::default())?;
    let music = deck.model.insert_on_slide(
        first,
        Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 640_000,
            height_emu: 360_000,
            shape: Shape::Rectangle,
        },
    )?;
    let mut sound = SlideMedia::new(
        MediaKind::Audio,
        MediaSource::Embedded {
            mime: "audio/wav".into(),
            bytes: [1u8].as_slice().into(),
        },
    );
    sound.start = MediaStart::Automatic;
    sound.track = MediaTrack::Across(2);
    sound.bookmarks = vec![MediaBookmark {
        name: "M".into(),
        position_ms: 100,
    }];
    deck.model.record_slide_media(music, sound)?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let open = |id| {
        let page = snapshot.model().slide_of(id).unwrap().unwrap();
        Player::open(&snapshot, page, id, 2000, None).unwrap()
    };

    let mut show = begin(&snapshot)?;
    let mut tracks = Tracks::new(&snapshot, 0);
    assert_eq!(tracks.follow(&mut show, 0)?.start, [music]);
    tracks.play(open(music), 0).unwrap();
    tracks
        .command(music, media::Command::Volume(50_000), 200)
        .unwrap();
    show.command(Command::NextPage, 300)?;
    assert_eq!(tracks.follow(&mut show, 300)?.stopped, []);
    show.command(Command::Advance, 400)?;
    assert_eq!(tracks.follow(&mut show, 400)?.start, [movie]);
    tracks.play(open(movie), 400).unwrap();
    tracks
        .command(movie, media::Command::Mute(true), 400)
        .unwrap();
    let stale = tracks.request(Voice::Object(music)).unwrap();
    show.command(Command::Detach, 500)?;
    tracks.follow(&mut show, 500)?;
    let players: Vec<_> = tracks.players().collect();
    let record = show.checkpoint(&players)?;

    for (command, page) in [
        (Command::Jump(hidden), Some(hidden)),
        (Command::Advance, None),
    ] {
        let Restored { mut show, media } = reload(&snapshot, &record, 9_000)?;
        let ids: Vec<_> = media.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [movie, music]);
        assert_eq!(media[1].1.passed, [0]);
        assert_eq!(media[1].1.pages_left, 1);
        let mut tracks = Tracks::restore(&snapshot, &show, 9_000)?;
        for (id, point) in &media {
            assert_eq!(point.state, State::Playing);
            let status = tracks.recall(open(*id), point, 9_000).unwrap();
            assert_eq!((status.state, status.gain), (State::Paused, 0.));
            assert!(tracks.recall(open(*id), point, 9_000).is_err());
        }
        assert_eq!(tracks.follow(&mut show, 9_100)?, Turn::default());
        for (_, status) in tracks.tick(9_200).unwrap() {
            assert_eq!(status.state, State::Paused);
            assert!(status.crossings.is_empty());
        }
        assert_eq!(
            tracks
                .presentation_offset_us(Voice::Object(music), &stale, 500_000, 0)
                .unwrap_err()
                .reason,
            Failure::Stale
        );
        // A second loss before the show resumes keeps both tracks waiting.
        let players: Vec<_> = tracks.players().collect();
        assert_eq!(show.checkpoint(&players)?, record);

        show.command(Command::Bind(SCREENS), 9_300)?;
        show.command(Command::Resume, 9_300)?;
        assert_eq!(tracks.follow(&mut show, 9_300)?, Turn::default());
        let playing: Vec<_> = tracks
            .tick(9_400)
            .unwrap()
            .into_iter()
            .map(|(voice, s)| {
                assert!(s.crossings.is_empty());
                (voice, s.state, s.position_ms, s.gain)
            })
            .collect();
        assert_eq!(
            playing,
            [
                (Voice::Object(movie), State::Playing, 200, 0.),
                (Voice::Object(music), State::Playing, 600, 0.5),
            ]
        );
        show.command(command, 9_500)?;
        let turn = tracks.follow(&mut show, 9_500)?;
        assert_eq!(show.current()?, page);
        assert_eq!(turn.start, []);
        assert_eq!(turn.stopped, [Voice::Object(movie), Voice::Object(music)]);
    }
    Ok(())
}

#[test]
fn a_checkpoint_refuses_pages_whose_effects_have_other_targets() -> Result<(), Error> {
    let mut deck = deck()?;
    let page = deck.pages[0];
    let text = deck.model.insert_on_slide(
        page,
        Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 640_000,
            height_emu: 360_000,
            shape: Shape::TextBox("ab cd\nef\ngh".into()),
        },
    )?;
    let base = SlideAnimation {
        build: AnimationBuild::Paragraph(0),
        split: AnimationSplit::Words,
        interval_ms: 50,
        ..SlideAnimation::new(text, AnimationEffect::Appear)
    };
    deck.model.set_slide_animations(page, vec![base.clone()])?;
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let record = begin(&snapshot)?.checkpoint(&[])?;
    assert!(reload(&snapshot, &record, 0).is_ok());
    let build = |build| SlideAnimation {
        build,
        ..base.clone()
    };
    for changed in [
        build(AnimationBuild::Paragraph(1)),
        build(AnimationBuild::ParagraphRange { first: 0, last: 1 }),
        build(AnimationBuild::ParagraphRange { first: 0, last: 2 }),
        build(AnimationBuild::TextRange { start: 0, end: 2 }),
        build(AnimationBuild::ListLevel(0)),
        SlideAnimation {
            split: AnimationSplit::Characters,
            ..base.clone()
        },
        SlideAnimation {
            backwards: true,
            ..base.clone()
        },
        SlideAnimation {
            interval_ms: 60,
            ..base.clone()
        },
    ] {
        let edited = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.replace_animation(page, 0, changed.clone())
        })?;
        assert_eq!(
            reload(&edited, &record, 0).err(),
            Some(Error::WrongCheckpoint),
            "{changed:?}"
        );
        let undone = doc.undo(edited.version())?;
        assert!(reload(&undone, &record, 0).is_ok());
    }
    Ok(())
}
