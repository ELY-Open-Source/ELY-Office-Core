//! Media calls of the time tree, followed by the tracks at several refresh rates.
use std::sync::Arc;

use eoc_model::{
    AnimationBranch, AnimationEffect, AnimationFault, AnimationStart, Document, Drawing,
    MediaBookmark, MediaCall, MediaKind, MediaSource, MediaStart, MediaTrack, Model, ObjectId,
    Shape, SlideAnimation, SlideId, SlideMedia, SlideSize, SlideTransition, Snapshot,
};
use eoc_show::media::tracks::Tracks;
use eoc_show::media::{Player, State, Voice};
use eoc_show::session::{
    Audience, Checkpoint, Command, Error, Input, MediaCue, Mode, Response, Restored, Show, Start,
    Targets,
};
use eoc_show::timeline::Part;

type Test = Result<(), Error>;

const TARGETS: Targets = Targets {
    audience: 1,
    presenter: None,
};

struct Deck {
    model: Model,
    pages: [SlideId; 2],
    clip: ObjectId,
    text: ObjectId,
}

fn area(shape: Shape) -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 640_000,
        height_emu: 360_000,
        shape,
    }
}

fn sound(track: MediaTrack) -> SlideMedia {
    SlideMedia {
        track,
        bookmarks: vec![MediaBookmark {
            name: "A".into(),
            position_ms: 1000,
        }],
        ..SlideMedia::new(
            MediaKind::Audio,
            MediaSource::Embedded {
                mime: "audio/wav".into(),
                bytes: Arc::from([1u8].as_slice()),
            },
        )
    }
}

fn deck(track: MediaTrack) -> Result<Deck, Error> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let clip = model.insert_slide_media(first, area(Shape::Rectangle), sound(track))?;
    let text = model.insert_on_slide(first, area(Shape::TextBox("ab".into())))?;
    let last = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 12_192_000,
        height_emu: 6_858_000,
    })?;
    Ok(Deck {
        model,
        pages: [first, last],
        clip,
        text,
    })
}

impl Deck {
    fn with(mut self, items: Vec<SlideAnimation>) -> Result<(Snapshot, Self), Error> {
        self.model.set_slide_animations(self.pages[0], items)?;
        let model = std::mem::take(&mut self.model);
        Ok((Document::new(model)?.snapshot()?, self))
    }

    fn call(&self, call: MediaCall, start: AnimationStart, delay_ms: u32) -> SlideAnimation {
        SlideAnimation {
            start,
            delay_ms,
            duration_ms: 1,
            ..SlideAnimation::new(self.clip, AnimationEffect::Media(call))
        }
    }

    fn fade(&self, start: AnimationStart) -> SlideAnimation {
        SlideAnimation {
            start,
            ..SlideAnimation::new(self.text, AnimationEffect::FadeIn)
        }
    }
}

/// A host that opens at once whatever it is asked for.
struct Stage {
    snapshot: Snapshot,
    show: Show,
    tracks: Tracks,
    opened: usize,
}

impl Stage {
    fn new(snapshot: &Snapshot) -> Result<Self, Error> {
        let mut stage = Self {
            snapshot: snapshot.clone(),
            show: Show::new(snapshot, Start::Beginning, Mode::Window, TARGETS, 0)?,
            tracks: Tracks::new(snapshot, 0),
            opened: 0,
        };
        stage.follow(0)?;
        Ok(stage)
    }

    fn follow(&mut self, now: u64) -> Test {
        let turn = self.tracks.follow(&mut self.show, now)?;
        self.show.pass_bookmarks(&turn.passed, now)?;
        for id in turn.start {
            let page = self.snapshot.model().slide_of(id)?.unwrap();
            let player = Player::open(&self.snapshot, page, id, 60_000, None).unwrap();
            let status = self.tracks.play(player, now).unwrap();
            self.opened += 1;
            if let Some(status) = status {
                let voice = Voice::Object(id);
                self.show.pass_bookmarks(&[(voice, status)], now)?;
            }
        }
        let reached = self.tracks.tick(now).unwrap();
        if self.show.pass_bookmarks(&reached, now)? {
            self.tracks.follow(&mut self.show, now)?;
        }
        Ok(())
    }

    fn send(&mut self, command: Command<'_>, now: u64) -> Test {
        self.show.command(command, now)?;
        self.follow(now)
    }

    /// Runs from one moment to another in steps of a refresh rate.
    fn run(&mut self, from: u64, to: u64, step: u64) -> Test {
        let mut now = from;
        while now < to {
            now = (now + step).min(to);
            self.send(Command::Tick, now)?;
        }
        Ok(())
    }

    fn clip(&self, id: ObjectId) -> Option<(State, u64)> {
        let status = self.tracks.player(id)?.status();
        Some((status.state, status.position_ms))
    }
}

#[test]
fn delays_and_previous_effects_place_every_call_at_any_refresh_rate() -> Test {
    use AnimationStart::{AfterPrevious, WithPrevious};
    let d = deck(MediaTrack::Slide)?;
    // The fade ends at 500, so the clip plays from 800 to 1800 and again from 2100.
    let items = vec![
        d.fade(WithPrevious),
        d.call(MediaCall::PlayFrom(250), AfterPrevious, 300),
        d.call(MediaCall::Pause, WithPrevious, 1000),
        d.call(MediaCall::Toggle, WithPrevious, 300),
    ];
    let (snapshot, d) = d.with(items)?;
    for step in [1, 16, 700, 1100, 5000] {
        let mut stage = Stage::new(&snapshot)?;
        assert_eq!(stage.clip(d.clip), None, "step {step}");
        stage.run(0, 2000, step)?;
        assert_eq!(
            stage.clip(d.clip),
            Some((State::Paused, 1250)),
            "step {step}"
        );
        stage.run(2000, 2600, step)?;
        assert_eq!(
            stage.clip(d.clip),
            Some((State::Playing, 1750)),
            "step {step}"
        );
        assert_eq!(stage.opened, 1);
    }
    Ok(())
}

#[test]
fn a_click_makes_the_waiting_calls_of_its_step_and_taking_a_step_back_undoes_them() -> Test {
    use AnimationStart::{AfterPrevious, Click};
    let d = deck(MediaTrack::Slide)?;
    let items = vec![
        d.fade(Click),
        d.call(MediaCall::PlayFrom(0), AfterPrevious, 5000),
        d.call(MediaCall::Pause, Click, 0),
        d.call(MediaCall::Stop, Click, 0),
    ];
    let (snapshot, d) = d.with(items)?;
    let mut stage = Stage::new(&snapshot)?;
    stage.send(Command::Advance, 100)?;
    stage.run(100, 200, 50)?;
    assert_eq!(stage.clip(d.clip), None);
    // The second click finds the clip still waiting, starts it and pauses it at once.
    stage.send(Command::Advance, 300)?;
    assert_eq!(stage.clip(d.clip), Some((State::Paused, 0)));
    stage.send(Command::PreviousStep, 400)?;
    stage.run(400, 900, 100)?;
    assert_eq!(stage.clip(d.clip), Some((State::Playing, 500)));
    stage.send(Command::Advance, 1000)?;
    assert_eq!(stage.clip(d.clip), Some((State::Paused, 600)));
    stage.send(Command::Advance, 1100)?;
    assert_eq!(stage.clip(d.clip), None);
    assert_eq!(stage.show.current()?, Some(d.pages[0]));
    stage.send(Command::Advance, 1200)?;
    assert_eq!(stage.show.current()?, Some(d.pages[1]));
    stage.send(Command::PreviousPage, 1300)?;
    stage.run(1300, 9000, 100)?;
    assert_eq!(stage.clip(d.clip), None);
    Ok(())
}

#[test]
fn a_click_on_a_clip_does_what_its_control_and_its_triggers_ask() -> Test {
    use AnimationStart::{Object, WithPrevious};
    let d = deck(MediaTrack::Slide)?;
    let on = |d: &Deck| Object(d.clip);
    let shown = |stage: &Stage, id: ObjectId| -> Result<bool, Error> {
        let Audience::Slide(page) = stage.show.audience(1)?.1 else {
            return Ok(false);
        };
        Ok(page.layers[&(id, Part::Object)].visible)
    };
    // An effect that only listens leaves the control as it is.
    let items = vec![d.fade(on(&d))];
    let (snapshot, d) = d.with(items)?;
    let mut stage = Stage::new(&snapshot)?;
    let answer = stage.show.input(Input::Activate(d.clip), 100)?;
    assert_eq!(answer, Response::Media(d.clip));
    assert!(shown(&stage, d.text)?);
    assert_eq!(stage.show.take_media_cues()?, []);
    // A sequence with calls for the clip replaces it, or both would toggle.
    let d = deck(MediaTrack::Slide)?;
    let items = vec![
        d.call(MediaCall::Toggle, on(&d), 0),
        d.fade(WithPrevious),
        SlideAnimation {
            branch: AnimationBranch::Continued,
            ..d.call(MediaCall::Stop, on(&d), 0)
        },
    ];
    let (snapshot, d) = d.with(items)?;
    let mut stage = Stage::new(&snapshot)?;
    for (now, expected) in [
        (100, Some((State::Playing, 0))),
        (900, None),
        (1000, Some((State::Playing, 0))),
    ] {
        let answer = stage.show.input(Input::Activate(d.clip), now)?;
        assert_eq!(answer, Response::Handled);
        stage.follow(now)?;
        assert_eq!(stage.clip(d.clip), expected, "at {now}");
        assert!(shown(&stage, d.text)?);
    }
    Ok(())
}

#[test]
fn a_bookmark_pauses_its_own_clip_exactly_where_it_stands() -> Test {
    use AnimationStart::{Bookmark, WithPrevious};
    let d = deck(MediaTrack::Slide)?;
    let mark = Bookmark {
        media: d.clip,
        name: "A".into(),
    };
    let items = vec![
        d.call(MediaCall::PlayFrom(0), WithPrevious, 0),
        d.call(MediaCall::Pause, mark, 0),
    ];
    let (snapshot, d) = d.with(items)?;
    for step in [1, 16, 350, 4000] {
        let mut stage = Stage::new(&snapshot)?;
        stage.run(0, 4000, step)?;
        assert_eq!(
            stage.clip(d.clip),
            Some((State::Paused, 1000)),
            "step {step}"
        );
    }
    Ok(())
}

#[test]
fn a_timed_page_waits_for_its_own_clip_but_not_for_sound_across_slides() -> Test {
    for (track, turns_at) in [(MediaTrack::Slide, 2300), (MediaTrack::Across(2), 300)] {
        let mut d = deck(track)?;
        d.model.record_slide_transition(
            d.pages[0],
            SlideTransition {
                advance_after_ms: Some(300),
                ..SlideTransition::default()
            },
        )?;
        let play = SlideAnimation {
            duration_ms: 2000,
            ..d.call(MediaCall::PlayFrom(0), AnimationStart::WithPrevious, 0)
        };
        let (snapshot, d) = d.with(vec![play])?;
        let mut stage = Stage::new(&snapshot)?;
        assert_eq!(stage.show.next_turn_ms()?, Some(turns_at));
        stage.run(0, turns_at, 100)?;
        assert_eq!(stage.show.current()?, Some(d.pages[1]));
        assert_eq!(stage.clip(d.clip).is_some(), track != MediaTrack::Slide);
    }
    Ok(())
}

#[test]
fn a_restored_show_repeats_no_call_and_still_makes_the_ones_to_come() -> Test {
    use AnimationStart::WithPrevious;
    let d = deck(MediaTrack::Slide)?;
    let items = vec![
        d.call(MediaCall::PlayFrom(0), WithPrevious, 100),
        d.call(MediaCall::Pause, WithPrevious, 900),
    ];
    let (snapshot, d) = d.with(items)?;
    let mut stage = Stage::new(&snapshot)?;
    stage.run(0, 500, 100)?;
    stage.send(Command::Detach, 500)?;
    let players: Vec<_> = stage.tracks.players().collect();
    let record = Checkpoint::decode(&stage.show.checkpoint(&players)?.encode()).unwrap();
    let Restored { mut show, media } = Show::restore(&snapshot, &record, 8000)?;
    assert_eq!(show.take_media_cues()?, []);
    let mut tracks = Tracks::restore(&snapshot, &show, 8000)?;
    for (id, point) in &media {
        let player = Player::open(&snapshot, d.pages[0], *id, 60_000, None).unwrap();
        tracks.recall(player, point, 8000).unwrap();
    }
    show.command(Command::Bind(TARGETS), 8100)?;
    show.command(Command::Resume, 8100)?;
    assert_eq!(tracks.follow(&mut show, 8100)?.start, []);
    show.command(Command::Tick, 9000)?;
    tracks.follow(&mut show, 9000)?;
    let status = tracks.player(d.clip).unwrap().status();
    assert_eq!((status.state, status.position_ms), (State::Paused, 900));
    Ok(())
}

#[test]
fn a_start_at_a_bookmark_plays_from_its_place_in_the_trimmed_clip() -> Test {
    for (trim, call) in [
        (0, AnimationEffect::Media(MediaCall::PlayFrom(1000))),
        (0, AnimationEffect::PlayBookmark("A".into())),
        (400, AnimationEffect::Media(MediaCall::PlayFrom(600))),
        (400, AnimationEffect::PlayBookmark("A".into())),
    ] {
        let mut d = deck(MediaTrack::Slide)?;
        let media = SlideMedia {
            trim_start_ms: trim,
            ..sound(MediaTrack::Slide)
        };
        d.model.set_slide_media(d.clip, Some(media))?;
        let start = SlideAnimation {
            effect: call.clone(),
            ..d.call(MediaCall::Play, AnimationStart::Click, 200)
        };
        let (snapshot, d) = d.with(vec![start])?;
        let mut stage = Stage::new(&snapshot)?;
        stage.send(Command::Advance, 1000)?;
        stage.run(1000, 1700, 10)?;
        assert_eq!(
            stage.clip(d.clip),
            Some((State::Playing, 1500)),
            "{trim} {call:?}"
        );
    }
    Ok(())
}

#[test]
fn a_start_at_a_bookmark_that_is_gone_is_listed_as_a_failure() -> Test {
    let mut d = deck(MediaTrack::Slide)?;
    let item = |name: &str| SlideAnimation::new(d.clip, AnimationEffect::PlayBookmark(name.into()));
    let (known, unknown) = (item("A"), item("B"));
    assert!(
        d.model
            .set_slide_animations(d.pages[0], vec![unknown])
            .is_err()
    );
    d.model.set_slide_animations(d.pages[0], vec![known])?;
    let mut media = d.model.slide_media(d.clip)?.unwrap().clone();
    media.bookmarks.clear();
    assert!(d.model.animation_failures()?.is_empty());
    d.model.set_slide_media(d.clip, Some(media))?;
    let failures = d.model.animation_failures()?;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].fault, AnimationFault::Setting);
    Ok(())
}

#[test]
fn options_and_hidden_clips_take_their_calls_out_of_the_click_order() -> Test {
    use AnimationStart::Click;
    let d = deck(MediaTrack::Narration)?;
    let items = vec![d.call(MediaCall::PlayFrom(0), Click, 0), d.fade(Click)];
    let (snapshot, d) = d.with(items)?;
    let cues = |narration, animations| -> Result<(usize, Vec<MediaCue>), Error> {
        let mut setup = snapshot.model().show_setup().clone();
        (setup.narration, setup.animations) = (narration, animations);
        let start = Start::Beginning;
        let mut show = Show::with_setup(&snapshot, start, setup, Mode::Window, TARGETS, 0)?;
        show.take_media_cues()?;
        let mut clicks = 0;
        let mut found = Vec::new();
        while show.current()? == Some(d.pages[0]) {
            clicks += 1;
            show.command(Command::Advance, clicks as u64 * 1000)?;
            let cues = show.take_media_cues()?.into_iter();
            found.extend(cues.filter(|cue| matches!(cue, MediaCue::Call { .. })));
        }
        Ok((clicks, found))
    };
    let play = MediaCue::Call {
        object: d.clip,
        call: MediaCall::PlayFrom(0),
        rewind: false,
        ago_ms: 0,
    };
    assert_eq!(cues(true, true)?, (3, vec![play]));
    assert_eq!(cues(false, true)?, (2, vec![]));
    assert_eq!(cues(true, false)?, (2, vec![play]));
    assert_eq!(
        snapshot.model().slide_media(d.clip)?.map(|m| m.start),
        Some(MediaStart::InSequence)
    );
    Ok(())
}
