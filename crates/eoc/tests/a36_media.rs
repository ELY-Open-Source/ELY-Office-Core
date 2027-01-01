//! Acceptance flow A36: embedded and linked media with captions, narration and audio over three pages.

use std::sync::Arc;

use eoc::model::{
    Drawing, MediaBookmark, MediaCaption, MediaKind, MediaSource, MediaStart, MediaTrack, ObjectId,
    Shape, SlideId, SlideMedia, SlideSize, Snapshot,
};
use eoc::show::media::tracks::{Tracks, Turn};
use eoc::show::media::{Command as Play, Failure, LocalMedia, Player, State, Voice};
use eoc::show::session::{Command, Mode, Show, Start, Targets};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Odp, Pptx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};

type Result<T = ()> = std::result::Result<T, FileError>;

const CLIP: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");
const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const SCREEN: Targets = Targets {
    audience: 1,
    presenter: None,
};
const VTT: &[u8] = b"WEBVTT\n\n00:00.200 --> 00:00.600\nA\n\n00:01.000 --> 00:01.400\nB\n";

struct Deck {
    session: Session<'static>,
    snapshot: Snapshot,
    pages: Vec<SlideId>,
    video: ObjectId,
    linked: ObjectId,
    music: ObjectId,
    voice: ObjectId,
}

/// Whether the format can keep captions, bookmarks and a page count for audio.
fn powerpoint(format: FileFormat) -> bool {
    matches!(format, Pptx(_))
}

fn deck(format: FileFormat) -> Result<Deck> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let mut ids = Vec::new();
    let snapshot = doc.edit(blank.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        for at in 1..4 {
            tx.insert_slide(at)?;
        }
        let first = tx.model().slides()[0];
        let frame = |left_emu| Drawing {
            left_emu,
            top_emu: 0,
            width_emu: 1_600_000,
            height_emu: 900_000,
            shape: Shape::Rectangle,
        };
        let embedded = |mime: &str| MediaSource::Embedded {
            mime: mime.into(),
            bytes: CLIP.into(),
        };
        let mut video = SlideMedia::new(MediaKind::Video, embedded("video/mp4"));
        video.start = MediaStart::OnClick;
        video.duration_ms = Some(2_000);
        video.loop_playback = true;
        if powerpoint(format) {
            video.bookmarks = vec![MediaBookmark {
                name: "A".into(),
                position_ms: 1_000,
            }];
            video.captions = vec![MediaCaption {
                language: "en".into(),
                webvtt: VTT.into(),
            }];
            video.selected_caption = Some(0);
        }
        let mut linked = SlideMedia::new(
            MediaKind::Video,
            MediaSource::local("films/one.mp4".into())?,
        );
        linked.start = MediaStart::OnClick;
        linked.duration_ms = Some(2_000);
        let mut music = SlideMedia::new(MediaKind::Audio, embedded("audio/mp4"));
        music.start = MediaStart::Automatic;
        music.track = MediaTrack::Across(3);
        music.duration_ms = Some(2_000);
        music.loop_playback = true;
        let mut voice = SlideMedia::new(MediaKind::Audio, embedded("audio/mp4"));
        voice.start = MediaStart::Automatic;
        voice.duration_ms = Some(2_000);
        if powerpoint(format) {
            voice.track = MediaTrack::Narration;
        }
        for (at, media) in [video, linked, music, voice].into_iter().enumerate() {
            ids.push(tx.insert_slide_media(first, frame(at as i64 * 2_000_000), media)?);
        }
        Ok(())
    })?;
    find(session, snapshot)
}

fn find(session: Session<'static>, snapshot: Snapshot) -> Result<Deck> {
    let model = snapshot.model();
    let pages = model.slides().to_vec();
    let mut media = Vec::new();
    for &id in &model.page_objects()?[&pages[0]] {
        if model.slide_media(id)?.is_some() {
            media.push(id);
        }
    }
    let &[video, linked, music, voice] = media.as_slice() else {
        panic!("{media:?}")
    };
    Ok(Deck {
        session,
        snapshot,
        pages,
        video,
        linked,
        music,
        voice,
    })
}

fn open(deck: &Deck, id: ObjectId, grant: Option<&LocalMedia>) -> Player {
    Player::open(&deck.snapshot, deck.pages[0], id, 2_000, grant).unwrap()
}

fn send(show: &mut Show, tracks: &mut Tracks, command: Command<'_>, now: u64) -> Turn {
    show.command(command, now).unwrap();
    tracks.follow(show, now).unwrap()
}

fn play(deck: &Deck, format: FileFormat) -> Result {
    let model = deck.snapshot.model();
    let across = matches!(
        model.slide_media(deck.music)?.unwrap().track,
        MediaTrack::Across(3)
    );
    assert!(across || !powerpoint(format));
    let mut show = Show::new(&deck.snapshot, Start::Beginning, Mode::Window, SCREEN, 0).unwrap();
    let mut tracks = Tracks::new(&deck.snapshot, 0);
    let first = tracks.follow(&mut show, 0).unwrap();
    assert_eq!(first.start, [deck.music, deck.voice], "{format:?}");
    for id in first.start {
        tracks.play(open(deck, id, None), 0).unwrap();
    }

    // Captions, the bookmark and the loop follow the position of the embedded video.
    tracks.play(open(deck, deck.video, None), 0).unwrap();
    if powerpoint(format) {
        let texts = |tracks: &Tracks| -> Vec<String> {
            let player = tracks.player(deck.video).unwrap();
            player.captions().map(|cue| cue.text.clone()).collect()
        };
        let mut passed = 0;
        for now in (0..=4_500).step_by(50) {
            let reached = tracks.tick(now).unwrap();
            passed += reached
                .iter()
                .filter(|(voice, _)| *voice == Voice::Object(deck.video))
                .flat_map(|(_, status)| &status.crossings)
                .map(|crossing| crossing.count)
                .sum::<u64>();
            let expected: &[&str] = match now % 2_000 {
                200..600 => &["A"],
                1_000..1_400 => &["B"],
                _ => &[],
            };
            assert_eq!(texts(&tracks), expected, "{now}");
        }
        assert_eq!(passed, 2);
        // Jump over the bookmark and back. Only a played pass counts.
        let ahead = tracks
            .command(deck.video, Play::Seek(1_300), 4_500)
            .unwrap();
        assert_eq!(
            (ahead.skipped.as_slice(), ahead.crossings.len()),
            (&[0][..], 0)
        );
        assert_eq!(texts(&tracks), ["B"]);
        let back = tracks.command(deck.video, Play::Seek(300), 4_500).unwrap();
        assert!(back.crossings.is_empty());
        assert_eq!(texts(&tracks), ["A"]);
    }

    // The link opens only with a grant for this object. A refusal names page and object.
    let refused = Player::open(&deck.snapshot, deck.pages[0], deck.linked, 2_000, None)
        .err()
        .unwrap();
    assert_eq!(
        (refused.page, refused.object, refused.reason),
        (deck.pages[0], deck.linked, Failure::Unauthorized)
    );
    let grant =
        LocalMedia::authorize(&deck.snapshot, deck.pages[0], deck.linked, Arc::from(CLIP)).unwrap();
    tracks
        .play(open(deck, deck.linked, Some(&grant)), 5_000)
        .unwrap();
    // The file disappears while it plays. The fault is located and the show goes on.
    let voice = Voice::Object(deck.linked);
    let request = tracks.request(voice).unwrap();
    let fault = tracks.fail(voice, &request, Failure::Missing).unwrap();
    assert_eq!(
        (fault.page, fault.voice, fault.reason),
        (Some(deck.pages[0]), voice, Failure::Missing)
    );
    assert_eq!(
        tracks.player(deck.linked).unwrap().status().state,
        State::Failed(Failure::Missing)
    );
    assert_eq!(
        tracks.player(deck.music).unwrap().status().state,
        State::Playing
    );

    // Three pages of music, silence on the fourth.
    let mut now = 6_000;
    let turn = send(&mut show, &mut tracks, Command::NextPage, now);
    assert!(turn.start.is_empty());
    for id in [deck.video, deck.voice] {
        assert!(turn.stopped.contains(&Voice::Object(id)), "{format:?}");
    }
    assert!(!turn.stopped.contains(&Voice::Object(deck.music)));
    now += 1_000;
    let turn = send(&mut show, &mut tracks, Command::NextPage, now);
    assert_eq!(turn, Turn::default());
    assert_eq!(
        tracks.player(deck.music).unwrap().status().state,
        State::Playing
    );
    now += 1_000;
    let turn = send(&mut show, &mut tracks, Command::NextPage, now);
    if across {
        assert_eq!(turn.stopped, [Voice::Object(deck.music)]);
        assert!(tracks.player(deck.music).is_none());
    }
    Ok(())
}

#[test]
fn a36_media_play_loop_seek_and_stop_alike_before_and_after_saving() -> Result {
    for format in FORMATS {
        let deck = deck(format)?;
        play(&deck, format)?;
        let bytes = deck.session.encode(&deck.snapshot, SaveTarget::NewFile)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let snapshot = session.document(id)?.snapshot()?;
        let copy = find(session, snapshot)?;
        play(&copy, format)?;

        // The embedded bytes are untouched, the link keeps its address and stays unread.
        let model = copy.snapshot.model();
        for id in [copy.video, copy.music, copy.voice] {
            let MediaSource::Embedded { bytes, .. } = &model.slide_media(id)?.unwrap().source
            else {
                panic!()
            };
            assert!(bytes[..] == *CLIP, "{format:?}");
        }
        let link = &model.slide_media(copy.linked)?.unwrap().source;
        assert_eq!(
            link,
            &deck
                .snapshot
                .model()
                .slide_media(deck.linked)?
                .unwrap()
                .source
        );
    }
    Ok(())
}

#[test]
fn a36_a_damaged_source_is_named_and_the_others_still_play() -> Result {
    let mut session = Session::default();
    let id = session.create(Pptx(Transitional))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let mut ids = Vec::new();
    let snapshot = doc.edit(blank.version(), |tx| {
        let first = tx.model().slides()[0];
        for bytes in [&CLIP[..200], CLIP] {
            let mut media = SlideMedia::new(
                MediaKind::Video,
                MediaSource::Embedded {
                    mime: "video/mp4".into(),
                    bytes: bytes.into(),
                },
            );
            media.start = MediaStart::Automatic;
            ids.push(tx.insert_slide_media(
                first,
                Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 1_600_000,
                    height_emu: 900_000,
                    shape: Shape::Rectangle,
                },
                media,
            )?);
        }
        Ok(())
    })?;
    let page = snapshot.model().slides()[0];
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREEN, 0).unwrap();
    let mut tracks = Tracks::new(&snapshot, 0);
    assert_eq!(tracks.follow(&mut show, 0).unwrap().start, ids);
    for &id in &ids {
        let player = Player::open(&snapshot, page, id, 2_000, None).unwrap();
        tracks.play(player, 0).unwrap();
    }
    // The host's decoder rejects the cut file at its first request.
    let voice = Voice::Object(ids[0]);
    let request = tracks.request(voice).unwrap();
    let fault = tracks.fail(voice, &request, Failure::Corrupt).unwrap();
    assert_eq!(
        (fault.page, fault.voice, fault.reason),
        (Some(page), voice, Failure::Corrupt)
    );
    tracks.tick(500).unwrap();
    assert_eq!(tracks.player(ids[1]).unwrap().status().position_ms, 500);
    let saved = session.encode(&snapshot, SaveTarget::NewFile)?;
    let copy = session.open_bytes(&saved)?;
    let copy = session.document(copy)?.snapshot()?;
    let again = copy
        .model()
        .page_objects()?
        .remove(&copy.model().slides()[0]);
    let MediaSource::Embedded { bytes, .. } =
        &copy.model().slide_media(again.unwrap()[0])?.unwrap().source
    else {
        panic!()
    };
    assert!(bytes[..] == CLIP[..200]);
    Ok(())
}
