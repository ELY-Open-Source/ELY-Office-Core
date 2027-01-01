//! Acceptance flow A05: the sample deck on two screens through a jump, a pause and a lost display.

use std::collections::BTreeMap;

use eoc::SelectMode::Replace;
use eoc::model::{
    Drawing, MediaKind, MediaSource, MediaStart, MediaTrack, Object, ObjectId, Shape, SlideId,
    SlideMedia, Snapshot,
};
use eoc::show::media::tracks::{Tracks, Turn};
use eoc::show::media::{Command as Play, Failure, Feedback, Player, State, Voice};
use eoc::show::session::{
    Audience, Command, Error as ShowError, Mode, Show, Start, Status, Targets,
};
use eoc::show::timeline::Part;
use eoc::{EditTarget, FileError, Layout, Position, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

const DECK: &[u8] = include_bytes!("../../../tests/fixtures/show.pptx");
const CLIP: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");
const NOTE: &str = "仅演讲者可见，先讲动画再播视频";
const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

struct Room {
    show: Show,
    tracks: Tracks,
    /// How often the host was asked to start each object.
    starts: BTreeMap<ObjectId, usize>,
}

impl Room {
    fn follow(&mut self, snapshot: &Snapshot, now: u64) -> Turn {
        let turn = self.tracks.follow(&mut self.show, now).unwrap();
        for &id in &turn.start {
            *self.starts.entry(id).or_default() += 1;
            self.open(snapshot, id, now);
        }
        turn
    }

    fn open(&mut self, snapshot: &Snapshot, id: ObjectId, now: u64) {
        let page = snapshot.model().slide_of(id).unwrap().unwrap();
        let length = snapshot.model().slide_media(id).unwrap().unwrap();
        let length = length.duration_ms.unwrap_or(2_000);
        let player = Player::open(snapshot, page, id, length, None).unwrap();
        assert!(self.tracks.play(player, now).unwrap().is_some());
    }

    fn send(&mut self, snapshot: &Snapshot, command: Command<'_>, now: u64) -> Turn {
        self.show.command(command, now).unwrap();
        self.follow(snapshot, now)
    }

    /// Everything that may reach the audience, as the host sees it.
    fn audience(&self, target: u64) -> String {
        let (_, shown) = self.show.audience(target).unwrap();
        format!("{shown:?}")
    }
}

fn pages(snapshot: &Snapshot) -> Vec<SlideId> {
    snapshot.model().slides().to_vec()
}

#[test]
fn a05_a_lost_screen_shows_no_notes_repeats_nothing_and_keeps_the_edits() -> Result {
    let mut session = Session::default();
    let id = session.open_bytes(DECK)?;
    let doc = session.document(id)?;
    let opened = doc.snapshot()?;
    let first = pages(&opened)[0];
    let video = opened
        .model()
        .page_objects()?
        .remove(&first)
        .unwrap()
        .into_iter()
        .find(|&id| opened.model().slide_media(id).unwrap().is_some())
        .unwrap();
    assert_eq!(opened.model().slide_notes(first)?, NOTE);

    // Music over the first two of four pages, next to the page video of the sample.
    let mut music = SlideMedia::new(
        MediaKind::Audio,
        MediaSource::Embedded {
            mime: "audio/mp4".into(),
            bytes: CLIP.into(),
        },
    );
    music.start = MediaStart::Automatic;
    music.track = MediaTrack::Across(2);
    music.duration_ms = Some(60_000);
    let mut sound = None;
    let ready = doc.edit(opened.version(), |tx| {
        let second = tx.model().slides()[1];
        tx.duplicate_slide(second)?;
        tx.duplicate_slide(second)?;
        let frame = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 360_000,
            height_emu: 360_000,
            shape: Shape::Rectangle,
        };
        sound = Some(tx.insert_slide_media(first, frame, music.clone())?);
        Ok(())
    })?;
    let sound = sound.unwrap();
    let all = pages(&ready);
    let layout = Layout {
        content_width_emu: 9_144_000.try_into().unwrap(),
        content_height_emu: 6_858_000.try_into().unwrap(),
    };

    let mut room = Room {
        show: Show::new(&ready, Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap(),
        tracks: Tracks::new(&ready, 0),
        starts: BTreeMap::new(),
    };
    assert_eq!(room.follow(&ready, 0).start, [sound]);
    assert_eq!(room.show.presenter(1).unwrap().1.notes, NOTE);
    assert!(!room.audience(2).contains(NOTE));

    // The click animation runs once. The video is played and paused by its own control.
    room.send(&ready, Command::Advance, 1_000);
    room.send(&ready, Command::Tick, 1_600);
    room.open(&ready, video, 2_000);
    let paused = room.tracks.toggle(video, 2_400).unwrap().unwrap();
    assert_eq!((paused.state, paused.position_ms), (State::Paused, 400));
    let still = room
        .tracks
        .command(video, Play::Tick, 5_000)
        .unwrap()
        .position_ms;
    assert_eq!(still, 400);
    let playing = room.tracks.toggle(video, 5_000).unwrap().unwrap();
    assert_eq!(playing.state, State::Playing);

    // A jump stops the page video. The music belongs to both pages and plays on.
    let old_video = room.tracks.request(Voice::Object(video)).unwrap();
    let turn = room.send(&ready, Command::Jump(all[1]), 5_200);
    assert_eq!(turn.stopped, [Voice::Object(video)]);
    assert!(turn.start.is_empty());
    let playing = room.tracks.player(sound).unwrap().status();
    assert_eq!(playing.state, State::Playing);
    let late = Feedback::Presented {
        pts_us: 600_000,
        origin_us: 0,
    };
    assert_eq!(
        room.tracks
            .report(Voice::Object(video), &old_video, late, 5_250)
            .unwrap_err()
            .reason,
        Failure::Stale
    );

    // The presenter keeps an unsaved edit and a caret in the document during the show.
    let title = ready
        .model()
        .page_objects()?
        .remove(&all[0])
        .unwrap()
        .into_iter()
        .find(|&id| {
            matches!(ready.model().object(id), Ok(Object::Drawing(d)) if matches!(d.shape, Shape::TextBox(_)))
        })
        .unwrap();
    let at = EditTarget::Object(title);
    let mut view = session.attach_view(id, layout)?;
    view.set_focused(true);
    session.select_text(&mut view, ready.version(), at, Position::Utf8(0), Replace)?;
    let typed = session.type_text(&mut view, ready.version(), "E")?;
    let caret = session.text_ranges(&view)?;

    // Pull the audience screen out while music plays.
    let before = room.show.audience(2).unwrap().0;
    let private = room.show.presenter(1).unwrap().0;
    let old_sound = room.tracks.request(Voice::Object(sound)).unwrap();
    room.send(&ready, Command::Detach, 6_000);
    assert_eq!(room.show.status(), Status::Paused);
    assert!(!room.show.accepts(&before, 2) && !room.show.accepts(&private, 1));
    for target in [1, 2] {
        assert_eq!(
            room.show.audience(target).err(),
            Some(ShowError::WrongDisplay)
        );
        assert_eq!(
            room.show.presenter(target).err(),
            Some(ShowError::WrongDisplay)
        );
    }
    room.follow(&ready, 9_000);
    let held = room.tracks.player(sound).unwrap().status();
    assert_eq!(held.position_ms, 6_000);

    // Rebuild on other screens. Only the new targets get pictures, and only after Bind.
    room.tracks.reopen(20_000).unwrap();
    assert_eq!(
        room.tracks
            .report(Voice::Object(sound), &old_sound, late, 20_000)
            .unwrap_err()
            .reason,
        Failure::Stale
    );
    let screens = Targets {
        audience: 4,
        presenter: Some(3),
    };
    let turn = room.send(&ready, Command::Bind(screens), 20_000);
    assert!(turn.start.is_empty());
    assert!(!room.audience(4).contains(NOTE));
    assert_eq!(room.show.presenter(4).err(), Some(ShowError::WrongDisplay));
    let turn = room.send(&ready, Command::Resume, 21_000);
    assert!(turn.start.is_empty() && turn.stopped.is_empty());
    assert_eq!(room.show.current().unwrap(), Some(all[1]));

    // The sound continues at its position, within the limit of 50 ms.
    let voice = Voice::Object(sound);
    let request = room.tracks.request(voice).unwrap();
    assert_eq!(request.position_ms(), 6_000);
    let offset = room
        .tracks
        .presentation_offset_us(voice, &request, 6_020_000, 0)
        .unwrap()
        .unwrap();
    assert!((0..=50_000).contains(&offset), "{offset}");
    room.tracks
        .report(
            voice,
            &request,
            Feedback::Presented {
                pts_us: 6_100_000,
                origin_us: 0,
            },
            21_100,
        )
        .unwrap();
    assert_eq!(
        room.tracks.player(sound).unwrap().status().position_ms,
        6_100
    );

    // Stepping back finds the animation finished, and leaving the range stops the music.
    let turn = room.send(&ready, Command::Jump(all[2]), 22_000);
    assert_eq!(turn.stopped, [Voice::Object(sound)]);
    assert!(turn.start.is_empty());
    assert_eq!(room.starts, BTreeMap::from([(sound, 1)]));
    let Audience::Slide(shown) = room.show.audience(4).unwrap().1 else {
        panic!()
    };
    assert!(shown.layers.keys().all(|(_, part)| *part == Part::Object));

    // The document still has the edit, its caret and one undo step for it.
    assert_eq!(doc.snapshot()?.version(), typed.version());
    assert_eq!(session.text_ranges(&view)?, caret);
    assert!(view.focused() && doc.is_modified()?);
    let undone = doc.undo(typed.version())?;
    assert_eq!(undone.content_id(), ready.content_id());
    assert_eq!(room.show.version().unwrap(), ready.version());
    Ok(())
}
