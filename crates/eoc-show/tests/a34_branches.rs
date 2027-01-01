//! Acceptance flow A34: parallel, segmented, triggered, bookmarked and path effects on one page.

use eoc_model::*;
use eoc_render::SlideHitMap;
use eoc_show::media::tracks::Tracks;
use eoc_show::media::{Command as Play, Player, Voice};
use eoc_show::session::{
    Audience, AudiencePage, Click, Command, Error, Input, Key, Mode, Response, Show, Start, Targets,
};
use eoc_show::timeline::Part;
use eoc_text::Fonts;

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};
const WIDTH: u64 = 10_000_000;
const HEIGHT: u64 = 5_000_000;

struct Deck {
    snapshot: Snapshot,
    pages: Vec<SlideId>,
    text: ObjectId,
    mover: ObjectId,
    button: ObjectId,
    video: ObjectId,
    marked: ObjectId,
}

fn deck() -> Result<Deck, ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: WIDTH,
        height_emu: HEIGHT,
    })?;
    let frame = |left_emu, shape| Drawing {
        left_emu,
        top_emu: 1_000_000,
        width_emu: 1_000_000,
        height_emu: 1_000_000,
        shape,
    };
    let text = model.insert_on_slide(first, frame(0, Shape::TextBox("A\nB\nC".into())))?;
    let mover = model.insert_on_slide(first, frame(2_000_000, Shape::Rectangle))?;
    let button = model.insert_on_slide(first, frame(4_000_000, Shape::Rectangle))?;
    let mut clip = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: [1, 2, 3].into(),
        },
    );
    clip.start = MediaStart::OnClick;
    clip.duration_ms = Some(4_000);
    clip.bookmarks = vec![MediaBookmark {
        name: "A".into(),
        position_ms: 1_000,
    }];
    let video = model.insert_slide_media(first, frame(6_000_000, Shape::Rectangle), clip)?;
    let marked = model.insert_on_slide(first, frame(8_000_000, Shape::Rectangle))?;
    model.begin_slide()?;
    model.begin_slide()?;
    let path = |x: &str| AnimationEffect::Path(format!("M 0 0 L {x} 0 E"));
    let on = |target, effect, start| SlideAnimation {
        start,
        ..SlideAnimation::new(target, effect)
    };
    model.set_slide_animations(
        first,
        vec![
            // Three clicks reveal the paragraphs, the first one also moves an object.
            SlideAnimation {
                build: AnimationBuild::Paragraph(0),
                ..SlideAnimation::new(text, AnimationEffect::FadeIn)
            },
            on(mover, path("0.1"), AnimationStart::WithPrevious),
            SlideAnimation {
                build: AnimationBuild::Paragraph(1),
                ..SlideAnimation::new(text, AnimationEffect::FadeIn)
            },
            SlideAnimation {
                build: AnimationBuild::Paragraph(2),
                ..SlideAnimation::new(text, AnimationEffect::FadeIn)
            },
            on(button, path("0.2"), AnimationStart::Object(button)),
            on(
                marked,
                AnimationEffect::GrowShrink,
                AnimationStart::Bookmark {
                    media: video,
                    name: "A".into(),
                },
            ),
        ],
    )?;
    let pages = model.slides().to_vec();
    let snapshot = Document::new(model)?.snapshot()?;
    Ok(Deck {
        snapshot,
        pages,
        text,
        mover,
        button,
        video,
        marked,
    })
}

fn page(show: &Show) -> AudiencePage {
    let Audience::Slide(page) = show.audience(2).unwrap().1 else {
        panic!()
    };
    page
}

fn offset(show: &Show, id: ObjectId) -> f64 {
    page(show)
        .layers
        .get(&(id, Part::Object))
        .map_or(0., |pose| pose.offset_emu[0])
}

fn steps(show: &Show) -> usize {
    show.describe().unwrap().timeline.unwrap().clicks.started
}

/// Paragraphs that can be seen now.
fn paragraphs(show: &Show, text: ObjectId) -> usize {
    page(show)
        .layers
        .iter()
        .filter(|((id, part), pose)| {
            *id == text && *part != Part::Object && pose.visible && pose.opacity > 0.99
        })
        .count()
}

#[test]
fn a34_every_input_reaches_its_own_target_and_nothing_starts_twice_or_is_lost() -> Result<(), Error>
{
    let deck = deck()?;
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    let map = SlideHitMap::new(&deck.snapshot, deck.pages[0], &mut fonts).unwrap();
    let mut show = Show::new(&deck.snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    let mut tracks = Tracks::new(&deck.snapshot, 0);
    tracks.follow(&mut show, 0)?;
    let click = |x: i64| {
        Input::Click(Click {
            point: [x as f32 / WIDTH as f32, 1_500_000. / HEIGHT as f32],
            map: &map,
            tolerance_emu: 0.,
        })
    };

    // Two quick clicks finish the first group and start the second.
    show.input(Input::Key(Key::Space), 1_000)?;
    show.input(Input::Key(Key::Space), 1_050)?;
    assert_eq!(steps(&show), 2);
    assert_eq!(offset(&show, deck.mover), WIDTH as f64 * 0.1);
    show.command(Command::Tick, 1_600)?;
    assert_eq!(paragraphs(&show, deck.text), 2);

    // The button moves itself and leaves the click sequence alone, however often it is hit.
    assert_eq!(show.input(click(4_500_000), 2_000)?, Response::Handled);
    show.command(Command::Tick, 2_250)?;
    let half = offset(&show, deck.button);
    assert!(half > 0. && half < WIDTH as f64 * 0.2);
    show.command(Command::Tick, 2_600)?;
    assert_eq!(offset(&show, deck.button), WIDTH as f64 * 0.2);
    assert_eq!((steps(&show), offset(&show, deck.marked)), (2, 0.));

    // Its old place is empty now, so a click there goes to the main sequence. Undo that step.
    assert_eq!(show.input(click(4_100_000), 3_000)?, Response::Handled);
    assert_eq!(steps(&show), 3);
    assert!(show.command(Command::PreviousStep, 3_100)?);
    assert_eq!(steps(&show), 2);
    assert_eq!(paragraphs(&show, deck.text), 2);

    // The video answers its own click. The bookmark fires once, although the show was paused.
    assert_eq!(
        show.input(click(6_500_000), 4_000)?,
        Response::Media(deck.video)
    );
    let voice = Voice::Object(deck.video);
    let open = || Player::open(&deck.snapshot, deck.pages[0], deck.video, 4_000, None).unwrap();
    let status = tracks.play(open(), 4_000).unwrap().unwrap();
    assert!(!show.pass_bookmarks(&[(voice, status)], 4_000)?);
    show.command(Command::Tick, 4_600)?;
    show.command(Command::Pause, 4_600)?;
    tracks.follow(&mut show, 4_600)?;
    assert_eq!(
        show.input(Input::Key(Key::Space), 5_000).err(),
        Some(Error::Paused)
    );
    let frozen = page(&show);
    show.command(Command::Tick, 8_000)?;
    assert_eq!(page(&show).layers, frozen.layers);
    show.command(Command::Resume, 9_000)?;
    tracks.follow(&mut show, 9_000)?;
    let mut fired = 0;
    for now in (9_010..=10_200).step_by(10) {
        let reached = tracks.tick(now).unwrap();
        let passed: u64 = reached
            .iter()
            .flat_map(|(_, status)| &status.crossings)
            .map(|c| c.count)
            .sum();
        fired += passed;
        assert_eq!(show.pass_bookmarks(&reached, now)?, passed > 0);
    }
    assert_eq!(fired, 1);
    assert_ne!(page(&show).layers[&(deck.marked, Part::Object)].scale, 1.);
    assert_eq!(steps(&show), 2);

    // Next step, next page and previous page each do their own thing.
    show.command(Command::Advance, 11_000)?;
    assert_eq!((show.current()?, steps(&show)), (Some(deck.pages[0]), 3));
    let old = show.audience(2)?.0;
    let request = tracks.request(voice).unwrap();
    show.command(Command::NextPage, 11_100)?;
    let turn = tracks.follow(&mut show, 11_100)?;
    assert_eq!(show.current()?, Some(deck.pages[1]));
    assert_eq!(turn.stopped, [voice]);
    assert!(!show.accepts(&old, 2));
    assert!(tracks.request(voice).is_none());
    drop(request);
    assert_eq!(
        show.input(click(4_500_000), 11_200).err(),
        Some(Error::Timeline(eoc_show::timeline::Error::WrongFrame))
    );
    show.command(Command::Jump(deck.pages[2]), 11_300)?;
    assert_eq!(show.current()?, Some(deck.pages[2]));
    show.command(Command::PreviousPage, 11_400)?;
    assert_eq!(show.current()?, Some(deck.pages[1]));
    show.command(Command::PreviousPage, 11_500)?;
    assert_eq!(show.current()?, Some(deck.pages[0]));

    // Going back shows the finished page, a direct jump starts it again.
    assert_eq!(steps(&show), 3);
    assert_eq!(paragraphs(&show, deck.text), 3);
    assert_eq!(offset(&show, deck.mover), WIDTH as f64 * 0.1);
    assert_eq!(offset(&show, deck.button), 0.);
    show.command(Command::Jump(deck.pages[1]), 11_600)?;
    show.command(Command::Jump(deck.pages[0]), 11_700)?;

    // A new visit starts clean. No trigger of the last visit is replayed.
    let fresh = page(&show);
    assert_eq!(steps(&show), 0);
    assert_eq!(paragraphs(&show, deck.text), 0);
    assert_eq!(offset(&show, deck.button), 0.);
    assert_eq!(
        fresh
            .layers
            .get(&(deck.marked, Part::Object))
            .map_or(1., |pose| pose.scale),
        1.
    );
    Ok(())
}

#[test]
fn a34_a_step_back_during_the_video_neither_loses_nor_repeats_the_bookmark() -> Result<(), Error> {
    let deck = deck()?;
    let mut show = Show::new(&deck.snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    let mut tracks = Tracks::new(&deck.snapshot, 0);
    tracks.follow(&mut show, 0)?;
    let voice = Voice::Object(deck.video);
    let player = Player::open(&deck.snapshot, deck.pages[0], deck.video, 4_000, None).unwrap();
    let status = tracks.play(player, 0).unwrap().unwrap();
    show.pass_bookmarks(&[(voice, status)], 0)?;
    show.command(Command::Advance, 900)?;
    let reached = tracks.tick(1_050).unwrap();
    assert!(show.pass_bookmarks(&reached, 1_050)?);
    show.command(Command::PreviousStep, 1_100)?;
    assert_eq!(steps(&show), 0);
    let grown = |show: &Show| page(show).layers[&(deck.marked, Part::Object)].scale;
    show.command(Command::Tick, 1_300)?;
    assert_ne!(grown(&show), 1.);
    // Playing the same second again after a seek is a new pass and counts once more.
    let back = tracks.command(deck.video, Play::Seek(500), 1_400).unwrap();
    assert!(!show.pass_bookmarks(&[(voice, back)], 1_400)?);
    let reached = tracks.tick(2_000).unwrap();
    assert_eq!(reached[0].1.crossings[0].count, 1);
    assert_eq!(reached[0].1.crossings[0].replayed, 1);
    assert!(show.pass_bookmarks(&reached, 2_000)?);
    Ok(())
}
