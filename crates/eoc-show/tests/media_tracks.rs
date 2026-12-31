use std::sync::Arc;

use eoc_model::{
    Document, Drawing, MediaKind, MediaSource, MediaStart, MediaTrack, Model, ObjectId, Shape,
    SlideId, SlideMedia, SlideSize, Snapshot, TransitionSound,
};
use eoc_show::media::tracks::{Tracks, Turn};
use eoc_show::media::{
    Command as Media, Failure, Fault, Feedback, LocalMedia, Player, State, Voice,
};
use eoc_show::session::{Command, Mode, Show, Start, Targets};

const TARGETS: Targets = Targets {
    audience: 1,
    presenter: None,
};

fn embedded() -> MediaSource {
    MediaSource::Embedded {
        mime: "audio/wav".into(),
        bytes: Arc::from([1u8, 2, 3].as_slice()),
    }
}

fn media(start: MediaStart, track: MediaTrack) -> SlideMedia {
    SlideMedia {
        start,
        track,
        ..SlideMedia::new(MediaKind::Audio, embedded())
    }
}

struct Deck {
    snapshot: Snapshot,
    pages: Vec<SlideId>,
}

impl Deck {
    fn new(
        count: usize,
        items: &[(usize, SlideMedia)],
        sounds: &[(usize, TransitionSound)],
    ) -> Self {
        let mut model = Model::default();
        let mut pages = Vec::new();
        for index in 0..count {
            let page = model.begin_slide().unwrap();
            for (_, media) in items.iter().filter(|(at, _)| *at == index) {
                let id = model
                    .insert_on_slide(
                        page,
                        Drawing {
                            left_emu: 0,
                            top_emu: 0,
                            width_emu: 640_000,
                            height_emu: 360_000,
                            shape: Shape::Rectangle,
                        },
                    )
                    .unwrap();
                model.record_slide_media(id, media.clone()).unwrap();
            }
            pages.push(page);
        }
        model
            .set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })
            .unwrap();
        for (index, sound) in sounds {
            model
                .record_slide_sound(pages[*index], Some(sound.clone()))
                .unwrap();
        }
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        Self { snapshot, pages }
    }

    fn id(&self, index: usize) -> ObjectId {
        self.snapshot.model().order()[index]
    }

    fn open(&self, id: ObjectId) -> Player {
        let page = self.snapshot.model().slide_of(id).unwrap().unwrap();
        Player::open(&self.snapshot, page, id, 60_000, None).unwrap()
    }

    fn show(&self) -> (Show, Tracks) {
        (
            Show::new(&self.snapshot, Start::Beginning, Mode::Window, TARGETS, 0).unwrap(),
            Tracks::new(&self.snapshot, 0),
        )
    }
}

fn send(show: &mut Show, tracks: &mut Tracks, command: Command<'_>, now: u64) -> Turn {
    show.command(command, now).unwrap();
    tracks.follow(show, now).unwrap()
}

#[test]
fn page_media_stops_and_audio_across_slides_runs_once_for_its_page_count() {
    use MediaStart::Automatic;
    let deck = Deck::new(
        4,
        &[
            (0, media(Automatic, MediaTrack::Slide)),
            (0, media(Automatic, MediaTrack::Across(3))),
            (0, media(Automatic, MediaTrack::Narration)),
        ],
        &[],
    );
    let [clip, music, voice] = [0, 1, 2].map(|i| deck.id(i));
    let (mut show, mut tracks) = deck.show();
    let first = tracks.follow(&mut show, 0).unwrap();
    assert_eq!(first.start, [clip, music, voice]);
    for id in first.start {
        assert!(tracks.play(deck.open(id), 0).unwrap().is_some());
    }
    assert_eq!(tracks.play(deck.open(music), 10).unwrap(), None);
    let old = tracks.request(Voice::Object(clip)).unwrap();
    let kept = tracks.request(Voice::Object(music)).unwrap();
    let next = send(&mut show, &mut tracks, Command::NextPage, 100);
    assert_eq!(next.stopped, [Voice::Object(clip), Voice::Object(voice)]);
    assert_eq!(
        tracks
            .report(Voice::Object(clip), &old, Feedback::Buffering, 100)
            .unwrap_err(),
        Fault {
            page: Some(deck.pages[0]),
            voice: Voice::Object(clip),
            reason: Failure::Stale
        }
    );
    assert_eq!(
        tracks
            .presentation_offset_us(Voice::Object(music), &kept, 100_000, 0)
            .unwrap(),
        Some(100_000)
    );
    let back = send(&mut show, &mut tracks, Command::Jump(deck.pages[0]), 200);
    assert_eq!(back.start, [clip, voice]);
    let samples = tracks.tick(300).unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].0, Voice::Object(music));
    assert_eq!(samples[0].1.position_ms, 300);
    let last = send(&mut show, &mut tracks, Command::NextPage, 400);
    assert_eq!(last.stopped, [Voice::Object(music)]);
    assert!(tracks.tick(500).unwrap().is_empty());
    assert_eq!(
        tracks.play(deck.open(clip), 500).unwrap_err().reason,
        Failure::Stale
    );

    let (mut show, tracks) = deck.show();
    let mut tracks = tracks.without_narration();
    assert_eq!(tracks.follow(&mut show, 0).unwrap().start, [clip, music]);
    tracks.play(deck.open(music), 0).unwrap();
    show.command(Command::Exit, 50).unwrap();
    assert_eq!(
        tracks.follow(&mut show, 50).unwrap().stopped,
        [Voice::Object(music)]
    );
    assert_eq!(tracks.page(), None);
}

#[test]
fn click_order_media_is_consumed_before_the_page_turn_and_can_be_withdrawn() {
    let deck = Deck::new(
        2,
        &[
            (0, media(MediaStart::InSequence, MediaTrack::Slide)),
            (0, media(MediaStart::OnClick, MediaTrack::Slide)),
            (0, media(MediaStart::InSequence, MediaTrack::Slide)),
        ],
        &[],
    );
    let (mut show, mut tracks) = deck.show();
    assert!(tracks.follow(&mut show, 0).unwrap().start.is_empty());
    let one = send(&mut show, &mut tracks, Command::Advance, 10);
    assert_eq!(one.start, [deck.id(0)]);
    tracks.play(deck.open(deck.id(0)), 10).unwrap();
    assert_eq!(
        send(&mut show, &mut tracks, Command::Advance, 20).start,
        [deck.id(2)]
    );
    assert_eq!(show.current().unwrap(), Some(deck.pages[0]));
    tracks.play(deck.open(deck.id(2)), 20).unwrap();
    tracks.command(deck.id(2), Media::Pause, 25).unwrap();
    send(&mut show, &mut tracks, Command::PreviousStep, 30);
    tracks.play(deck.open(deck.id(2)), 30).unwrap();
    tracks.command(deck.id(2), Media::Pause, 32).unwrap();
    let again = send(&mut show, &mut tracks, Command::Advance, 35);
    assert_eq!(
        (again.start, again.stopped),
        (vec![deck.id(2)], vec![Voice::Object(deck.id(2))])
    );
    send(&mut show, &mut tracks, Command::PreviousStep, 36);
    let undone = send(&mut show, &mut tracks, Command::PreviousStep, 40);
    assert_eq!(undone.stopped, [Voice::Object(deck.id(0))]);
    for now in [50, 60, 70] {
        send(&mut show, &mut tracks, Command::Advance, now);
    }
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));

    let clicked = deck.id(1);
    send(&mut show, &mut tracks, Command::Jump(deck.pages[0]), 80);
    assert_eq!(tracks.toggle(clicked, 80).unwrap(), None);
    tracks.play(deck.open(clicked), 80).unwrap();
    assert_eq!(
        tracks.toggle(clicked, 90).unwrap().unwrap().state,
        State::Paused
    );
    assert_eq!(
        tracks.toggle(clicked, 95).unwrap().unwrap().state,
        State::Playing
    );
}

#[test]
fn pausing_the_show_freezes_every_track_but_a_black_screen_does_not() {
    let deck = Deck::new(
        1,
        &[
            (0, media(MediaStart::Automatic, MediaTrack::Slide)),
            (0, media(MediaStart::OnClick, MediaTrack::Slide)),
            (0, media(MediaStart::OnClick, MediaTrack::Slide)),
        ],
        &[],
    );
    let [auto, stopped, added] = [0, 1, 2].map(|i| deck.id(i));
    let (mut show, mut tracks) = deck.show();
    tracks.follow(&mut show, 0).unwrap();
    tracks.play(deck.open(auto), 0).unwrap();
    tracks.play(deck.open(stopped), 0).unwrap();
    tracks.command(stopped, Media::Pause, 50).unwrap();
    send(&mut show, &mut tracks, Command::Black(true), 60);
    assert_eq!(tracks.tick(100).unwrap()[0].1.position_ms, 100);
    let before = tracks.request(Voice::Object(auto)).unwrap();
    send(&mut show, &mut tracks, Command::Detach, 200);
    assert_eq!(
        tracks.play(deck.open(added), 250).unwrap().unwrap().state,
        State::Stopped
    );
    for (_, status) in tracks.tick(5000).unwrap() {
        assert_ne!(status.state, State::Playing);
    }
    send(&mut show, &mut tracks, Command::Bind(TARGETS), 6000);
    send(&mut show, &mut tracks, Command::Resume, 6000);
    let states: Vec<_> = tracks
        .tick(6100)
        .unwrap()
        .into_iter()
        .map(|(_, s)| (s.state, s.position_ms))
        .collect();
    assert_eq!(
        states,
        [
            (State::Playing, 300),
            (State::Paused, 50),
            (State::Playing, 100)
        ]
    );
    assert_eq!(
        tracks
            .presentation_offset_us(Voice::Object(auto), &before, 300_000, 0)
            .unwrap_err()
            .reason,
        Failure::Stale
    );
    let fresh = tracks.request(Voice::Object(auto)).unwrap();
    let fault = tracks
        .fail(Voice::Object(auto), &fresh, Failure::DecoderUnavailable)
        .unwrap();
    assert_eq!(
        (fault.page, fault.voice),
        (Some(deck.pages[0]), Voice::Object(auto))
    );
    assert!(tracks.play(deck.open(auto), 6200).unwrap().is_some());
}

#[test]
fn transition_sounds_loop_until_the_next_sound_and_are_not_repeated_backwards() {
    let ring = |looped| TransitionSound::Play {
        name: "EOC".into(),
        source: embedded(),
        looped,
    };
    let deck = Deck::new(
        4,
        &[(0, media(MediaStart::Automatic, MediaTrack::Across(9)))],
        &[
            (1, ring(true)),
            (2, ring(false)),
            (3, TransitionSound::Stop),
        ],
    );
    let music = deck.id(0);
    let (mut show, mut tracks) = deck.show();
    tracks.follow(&mut show, 0).unwrap();
    tracks.play(deck.open(music), 0).unwrap();
    assert!(send(&mut show, &mut tracks, Command::NextPage, 100).sound);
    tracks.start_sound(40, None, 100).unwrap();
    assert_eq!(
        tracks.start_sound(40, None, 100).unwrap_err(),
        Fault {
            page: Some(deck.pages[1]),
            voice: Voice::Transition,
            reason: Failure::Stale
        }
    );
    let looping = tracks.tick(190).unwrap();
    assert_eq!((looping[1].0, looping[1].1.cycle), (Voice::Transition, 2));
    let next = send(&mut show, &mut tracks, Command::NextPage, 200);
    assert_eq!((next.sound, next.stopped), (true, vec![Voice::Transition]));
    tracks.start_sound(40, None, 200).unwrap();
    assert_eq!(tracks.tick(300).unwrap()[1].1.state, State::Ended);
    assert_eq!(tracks.tick(301).unwrap().len(), 1);
    assert!(!send(&mut show, &mut tracks, Command::PreviousPage, 310).sound);
    assert!(send(&mut show, &mut tracks, Command::NextPage, 320).sound);
    let fault = tracks.skip_sound(Failure::Corrupt).unwrap();
    assert_eq!(
        (fault.page, fault.reason),
        (Some(deck.pages[2]), Failure::Corrupt)
    );
    let silent = send(&mut show, &mut tracks, Command::NextPage, 330);
    assert_eq!(silent.stopped, [Voice::Object(music)]);
    assert!(!silent.sound);
}

#[test]
fn linked_transition_sounds_need_a_grant_for_their_own_page() {
    let linked = TransitionSound::Play {
        name: String::new(),
        source: MediaSource::local("ABC.wav".into()).unwrap(),
        looped: false,
    };
    let deck = Deck::new(2, &[], &[(0, linked.clone()), (1, linked)]);
    let data: Arc<[u8]> = Arc::from([7u8].as_slice());
    let grants = [0, 1]
        .map(|i| LocalMedia::authorize_sound(&deck.snapshot, deck.pages[i], data.clone()).unwrap());
    let (mut show, mut tracks) = deck.show();
    assert!(tracks.follow(&mut show, 0).unwrap().sound);
    for grant in [None, Some(&grants[1])] {
        assert_eq!(
            tracks.start_sound(100, grant, 0).unwrap_err().reason,
            Failure::Unauthorized
        );
    }
    tracks.start_sound(100, Some(&grants[0]), 0).unwrap();
    assert_eq!(tracks.data(Voice::Transition), Some([7u8].as_slice()));
}
