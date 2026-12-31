use eoc::model::{
    AnimationEffect, AnimationStart, Drawing, MediaCaption, MediaKind, MediaSource, Model,
    ObjectId, Shape, SlideAnimation, SlideId, SlideMedia, SlideSize,
};
use eoc::show::media::{Command as MediaCommand, Failure, State};
use eoc::show::session::{Audience, Command, Mode, Show, Start, Status, Targets};
use eoc::show::{preflight, timeline::Part};
use eoc::{DecoderOffer, DeviceState, MediaPlayback, MediaSupport, Session};

const MP4: &[u8] = include_bytes!("../../../../tests/fixtures/sync.mp4");
const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

fn shape() -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 640_000,
        height_emu: 360_000,
        shape: Shape::Rectangle,
    }
}

fn deck() -> (
    Session<'static>,
    eoc::model::Snapshot,
    [SlideId; 2],
    ObjectId,
) {
    let mut model = Model::default();
    let first = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })
        .unwrap();
    let object = model.insert_on_slide(first, shape()).unwrap();
    let second = model.begin_slide().unwrap();
    let mut session = Session::default();
    let id = session.add_document(model, None).unwrap();
    let document = session.document(id).unwrap();
    let blank = document.snapshot().unwrap();
    let mut media = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: MP4.into(),
        },
    );
    media.duration_ms = Some(2000);
    media.captions = vec![MediaCaption {
        language: "zh-CN".into(),
        webvtt: b"WEBVTT\n\n00:00.100 --> 00:00.400\nEOC\n"
            .as_slice()
            .into(),
    }];
    let snapshot = document
        .edit(blank.version(), |tx| {
            tx.set_slide_media(object, Some(media))?;
            tx.set_slide_animations(
                first,
                vec![SlideAnimation {
                    start: AnimationStart::Click,
                    duration_ms: 200,
                    ..SlideAnimation::new(object, AnimationEffect::FadeIn)
                }],
            )
        })
        .unwrap();
    (session, snapshot, [first, second], object)
}

#[test]
fn shows_return_session_page_click_group_timeline_and_both_outputs() {
    let (session, snapshot, [first, second], object) = deck();
    let issues = preflight::inspect(&snapshot, &Default::default(), &[]).unwrap();
    assert!(issues.iter().any(|issue| issue.slide() == first));

    let start = |now| Show::new(&snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, now);
    let mut show = start(10).unwrap();
    assert_ne!(show.id(), start(10).unwrap().id());
    let state = show.describe().unwrap();
    assert_eq!((state.id, state.version), (show.id(), snapshot.version()));
    assert_eq!((state.current, state.next), (Some(first), Some(second)));
    assert_eq!((state.status, state.visit), (Status::Playing, 1));
    let timeline = state.timeline.unwrap();
    assert_eq!((timeline.clicks.started, timeline.clicks.total), (0, 1));
    assert_eq!(timeline.main_end_ms, None);

    show.command(Command::Advance, 110).unwrap();
    let timeline = show.describe().unwrap().timeline.unwrap();
    assert_eq!((timeline.clicks.started, timeline.position_ms), (1, 100));
    assert_eq!(timeline.main_end_ms, Some(300));
    let key = (object, Part::Object);
    let half = show.frame_at(200).unwrap().unwrap();
    assert_eq!((half.slide, half.elapsed_ms), (first, 200));
    let done = show.frame_at(300).unwrap().unwrap();
    assert_ne!(half.layers[&key], done.layers[&key]);
    assert_eq!(show.describe().unwrap().elapsed_ms, 100);

    let (surface, audience) = show.audience(SCREENS.audience).unwrap();
    let (_, presenter) = show.presenter(1).unwrap();
    assert!(matches!(audience, Audience::Slide(page) if page.slide == first));
    assert_eq!(presenter.next.unwrap().slide, second);
    assert!(show.accepts(&surface, SCREENS.audience));
    show.command(Command::Pause, 120).unwrap();
    assert!(!show.accepts(&surface, SCREENS.audience));
    assert_eq!(show.describe().unwrap().status, Status::Paused);
    show.command(Command::Resume, 500).unwrap();
    assert_eq!(show.describe().unwrap().elapsed_ms, 110);

    show.command(Command::Jump(second), 510).unwrap();
    show.command(Command::Jump(first), 520).unwrap();
    let state = show.describe().unwrap();
    assert_eq!((state.current, state.visit), (Some(first), 3));
    session
        .document(snapshot.version().document)
        .unwrap()
        .edit(snapshot.version(), |tx| tx.set_slide_hidden(second, true))
        .unwrap();
    assert_eq!(show.describe().unwrap().version, snapshot.version());
    show.command(Command::Exit, 530).unwrap();
    assert_eq!(show.status(), Status::Exited);
    assert!(show.describe().is_err());
}

#[test]
fn media_returns_generation_tokens_tracks_positions_and_device_failures() {
    let (_session, snapshot, [page, _], object) = deck();
    let offer = |mime_types| DecoderOffer {
        mime_types,
        audio_output: true,
    };
    let playable = offer(&["video/mp4"]).negotiate(&snapshot, object).unwrap();
    assert_eq!(playable, MediaSupport::Playable);
    assert_eq!(
        offer(&["audio/mpeg"]).negotiate(&snapshot, object).unwrap(),
        MediaSupport::Unavailable(Failure::DecoderUnavailable)
    );

    let mut playback = MediaPlayback::open(&snapshot, page, object, 2000, None).unwrap();
    let resource = playback.resource();
    let first = resource.token;
    assert_eq!((resource.page, resource.object), (page, object));
    assert_eq!(resource.bytes, MP4);
    assert_eq!((resource.target_ms, resource.end_ms), (0, 2000));
    let [track] = resource.captions[..] else {
        panic!("{} tracks", resource.captions.len())
    };
    assert_eq!((track.language, track.selected), ("zh-CN", false));
    playback.select_caption(Some(0)).unwrap();
    assert!(playback.resource().captions[0].selected);

    let playing = playback.command(MediaCommand::Play, 1000).unwrap();
    assert_eq!(playing.status.state, State::Playing);
    assert!(playing.token.generation() > first.generation());
    let stale = playback.present(first, 0, 0, DeviceState::Active);
    assert_eq!(stale.unwrap_err().reason, Failure::Stale);
    let ticked = playback.command(MediaCommand::Tick, 1200).unwrap();
    assert_eq!((ticked.token, ticked.target_ms), (playing.token, 200));
    let shown = playback
        .present(playing.token, 230_000, 0, DeviceState::Active)
        .unwrap();
    assert_eq!(
        (shown.actual_us, shown.drift_us),
        (Some(230_000), Some(30_000))
    );
    assert_eq!(
        (shown.device, shown.diagnostic),
        (DeviceState::Active, None)
    );
    assert_eq!(playback.player().captions().count(), 1);

    let sought = playback.command(MediaCommand::Seek(900), 1200).unwrap();
    assert_ne!(sought.token, playing.token);
    assert_eq!((sought.target_ms, sought.actual_us), (900, None));
    let lost = playback
        .present(sought.token, 900_000, 0, DeviceState::Lost)
        .unwrap();
    assert_eq!(lost.device, DeviceState::Lost);
    assert_eq!(lost.diagnostic, Some(Failure::DeviceUnavailable));
    assert_eq!(lost.target_ms, 900);
    let refused = playback.command(MediaCommand::Play, 1300).unwrap_err();
    assert_eq!(refused.reason, Failure::DeviceUnavailable);
}
