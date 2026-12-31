use std::num::NonZeroU64;
use std::sync::Arc;

use eoc_model::*;
use eoc_render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Overlay as Mark,
    Rect, Target, Viewport,
};
use eoc_show::preview::{self, Layer};
use eoc_show::session::{
    Audience, AudiencePage, Bell, Command, Cover, Error, MAX_SCORE_COLUMNS, MAX_SCORE_ROWS, Mode,
    Overlay, Picture, PictureError, Role, ScorePlace, ScoreReport, ScoreState, Scores, Show, Stale,
    Start, Status, Surface, Targets,
};
use eoc_show::timeline::Part;
use eoc_show::transition::{self, PreviewError};

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};
const BLUE: [u8; 4] = [0, 0, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const PRIVATE: [&str; 5] = ["note-7F", "comment-7F", "book-7F.xlsx", "Book7F", "Sheet7F"];

struct Deck {
    model: Model,
    pages: [SlideId; 2],
    back: ObjectId,
    front: ObjectId,
}

fn shape(left: i64, width: u64) -> Drawing {
    Drawing {
        left_emu: left * PX,
        top_emu: 0,
        width_emu: width * PX as u64,
        height_emu: 4 * PX as u64,
        shape: Shape::Rectangle,
    }
}

fn deck() -> Result<Deck, ModelError> {
    let mut model = Model::default();
    let a = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 8 * PX as u64,
        height_emu: 4 * PX as u64,
    })?;
    let back = model.insert_on_slide(a, shape(0, 6))?;
    let front = model.insert_on_slide(a, shape(2, 2))?;
    let b = model.begin_slide()?;
    model.set_slide_animations(
        a,
        vec![SlideAnimation {
            start: AnimationStart::WithPrevious,
            duration_ms: 1000,
            ..SlideAnimation::new(front, AnimationEffect::FadeIn)
        }],
    )?;
    model.set_slide_notes(a, PRIVATE[0].into())?;
    model.record_comment(
        Comment {
            target: CommentTarget::Slide {
                slide: a,
                x_emu: 1,
                y_emu: 1,
            },
            author: PRIVATE[1].into(),
            text: PRIVATE[1].into(),
            created_unix_ms: 1,
        },
        CommentThread {
            replies: Vec::new(),
            resolved: false,
        },
    )?;
    model.set_slide_settings(
        a,
        SlideSettings {
            score: Some(Scoreboard {
                path: Some(PRIVATE[2].into()),
                name: PRIVATE[3].into(),
                sheet: PRIVATE[4].into(),
            }),
            timer: Some(Countdown {
                id: 5,
                seconds: 60,
                spot: TimerSpot::Top,
                at: None,
                ahead: true,
                ending: TimerEnding::Confetti,
                sound: TimerSound::Alarm,
            }),
        },
    )?;
    Ok(Deck {
        model,
        pages: [a, b],
        back,
        front,
    })
}

fn view() -> Viewport {
    Viewport::new(8, 4, 1., 1.).unwrap()
}

fn list(snapshot: &Snapshot, viewport: Viewport, draws: &[Draw]) -> DisplayList {
    let size = snapshot.model().slide_size().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(size.width_emu).unwrap(),
        content_height_emu: NonZeroU64::new(size.height_emu).unwrap(),
    };
    DisplayList::new(snapshot, 0, layout, viewport, draws).unwrap()
}

fn tile(snapshot: &Snapshot, viewport: Viewport, draws: &[Draw]) -> CpuTile {
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: viewport.width(),
        height: viewport.height(),
    };
    list(snapshot, viewport, draws)
        .paint(area, usize::MAX)
        .unwrap()
}

fn fill(id: ObjectId, rgba: [u8; 4]) -> Draw {
    Draw::Drawing { id, angle: 0, rgba }
}

fn paint(
    surface: &Surface,
    audience: &Audience,
    layers: &[Layer<'_>],
) -> Result<Picture, PictureError> {
    surface.picture(audience, view(), layers, &mut || false)
}

fn public(show: &Show) -> AudiencePage {
    match show.audience(2).unwrap().1 {
        Audience::Slide(page) => page,
        other => panic!("{other:?}"),
    }
}

#[test]
fn layered_pixels_leave_only_through_the_current_audience_surface() -> Result<(), Error> {
    let deck = deck()?;
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let edited = doc.edit(snapshot.version(), |tx| {
        tx.set_slide_notes(deck.pages[1], "later".into())
    })?;
    let back = tile(&snapshot, view(), &[fill(deck.back, BLUE)]);
    let front = tile(&snapshot, view(), &[fill(deck.front, RED)]);
    let layers = [
        Layer::Static(&back),
        Layer::Animated {
            tile: &front,
            target: (deck.front, Part::Object),
            bounds: snapshot.model().slide_geometry(deck.front)?.bounds,
        },
    ];
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0)?;
    show.command(Command::Tick, 500)?;
    let (surface, audience) = show.audience(2)?;
    assert_eq!((surface.target(), surface.role()), (2, Role::Audience));
    let draw = || paint(&surface, &audience, &layers).unwrap();
    let pixels = show.take(draw(), 2).unwrap();
    let pixels = pixels.as_chunks::<4>().0;
    assert_eq!(pixels[0], BLUE);
    assert_eq!(pixels[2], [128, 0, 127, 255]);
    assert_eq!(pixels[7], [0, 0, 0, 255], "bare areas are opaque black");
    assert_eq!(show.take(draw(), 1), Err(Stale::WrongTarget));

    let (desk, _) = show.presenter(1)?;
    assert_eq!(desk.role(), Role::Presenter);
    assert_eq!(
        paint(&desk, &audience, &layers).unwrap_err(),
        PictureError::NotAudience
    );
    assert_eq!(
        surface
            .picture(&audience, view(), &layers, &mut || true)
            .unwrap_err(),
        PictureError::Layers(preview::Error::Cancelled)
    );
    let small = Viewport::new(4, 2, 0.5, 1.).unwrap();
    assert_eq!(
        surface
            .picture(&audience, small, &layers, &mut || false)
            .unwrap_err(),
        PictureError::WrongViewport
    );
    for role in [
        Mark::Comment,
        Mark::Selection,
        Mark::Caret(0),
        Mark::DragHandle(1),
    ] {
        let marked = tile(
            &snapshot,
            view(),
            &[
                fill(deck.back, BLUE),
                Draw::Overlay {
                    id: deck.back,
                    role,
                    bounds: Rect::from_emu(0, 0, PX as u64, PX as u64).unwrap(),
                    rgba: RED,
                },
            ],
        );
        assert_eq!(
            paint(&surface, &audience, &[Layer::Static(&marked)]).unwrap_err(),
            PictureError::Private(Target::Overlay(deck.back, role))
        );
        let clean = tile(&snapshot, view(), &[fill(deck.back, BLUE)]);
        let push = SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(100),
            ..Default::default()
        };
        for (from, to) in [(&marked, &clean), (&clean, &marked)] {
            for at in [0, 50, 100] {
                assert_eq!(
                    transition::preview(&push, from, to, at),
                    Err(PreviewError::Private(Target::Overlay(deck.back, role)))
                );
            }
        }
        assert_eq!(
            transition::preview(&push, &clean, &clean, 100).unwrap(),
            clean.pixels()
        );
    }

    let newer = tile(&edited, view(), &[fill(deck.back, BLUE)]);
    assert_eq!(
        paint(&surface, &audience, &[Layer::Static(&newer)]).unwrap_err(),
        PictureError::Layers(preview::Error::IncompatibleFrames)
    );
    assert_eq!(show.admit(&surface, 2, &[back.key(), front.key()]), Ok(()));
    assert_eq!(
        show.admit(&surface, 2, &[back.key(), newer.key()]),
        Err(Stale::Version)
    );

    let late = draw();
    show.command(Command::Tick, 516)?;
    assert_eq!(show.take(late, 2), Err(Stale::Generation));
    let (surface, _) = show.audience(2)?;
    show.command(Command::Bind(SCREENS), 520)?;
    let revoked = paint(&surface, &audience, &layers).unwrap();
    assert_eq!(show.take(revoked, 2), Err(Stale::Revoked));
    assert_eq!(show.admit(&desk, 1, &[]), Err(Stale::Revoked));
    let mut other = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    assert_eq!(other.admit(&surface, 2, &[]), Err(Stale::Revoked));

    let (surface, audience) = show.audience(2)?;
    let last = paint(&surface, &audience, &layers).unwrap();
    show.command(Command::Exit, 530)?;
    assert_eq!(show.take(last, 2), Err(Stale::Exited));

    other.command(Command::Black(true), 10)?;
    let (surface, audience) = other.audience(2)?;
    let dark = paint(&surface, &audience, &layers).unwrap();
    let dark = other.take(dark, 2).unwrap();
    assert!(
        dark.as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 0, 255])
    );
    Ok(())
}

#[test]
fn two_page_transitions_are_not_flattened_into_the_arriving_page() -> Result<(), Error> {
    let mut deck = deck()?;
    deck.model.record_slide_transition(
        deck.pages[1],
        SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(400),
            ..Default::default()
        },
    )?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    show.command(Command::NextPage, 100)?;
    let (surface, audience) = show.audience(2)?;
    assert_eq!(
        paint(&surface, &audience, &[]).unwrap_err(),
        PictureError::InTransition
    );
    Ok(())
}

#[test]
fn an_unconfirmed_screen_keeps_only_a_safe_audience_frame() -> Result<(), Error> {
    let snapshot = Document::new(deck()?.model)?.snapshot()?;
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0)?;
    let front = show.audience(2)?.0;
    let desk = show.presenter(1)?.0;
    show.command(Command::Detach, 100)?;
    assert_eq!(show.status(), Status::Paused);
    assert!(show.interrupted()?);
    assert_eq!(show.cover(Some(&front)), Cover::LastFrame);
    assert_eq!(show.cover(Some(&desk)), Cover::Black);
    assert_eq!(show.cover(None), Cover::Black);
    show.command(Command::Detach, 150)?;
    assert_eq!(show.cover(Some(&front)), Cover::LastFrame);
    show.command(Command::Black(true), 200)?;
    assert_eq!(show.cover(Some(&front)), Cover::Black);
    show.command(Command::Black(false), 200)?;

    // Swapping the screens hides the desk before the former desk becomes the audience.
    let swapped = Targets {
        audience: 1,
        presenter: Some(2),
    };
    show.command(Command::Bind(swapped), 5_000)?;
    assert!(!show.accepts(&desk, 1) && !show.accepts(&front, 2));
    assert!(show.interrupted()?);
    show.command(Command::Resume, 5_000)?;
    assert!(!show.interrupted()?);
    assert_eq!(show.elapsed_ms()?, 100);

    let safe = show.audience(1)?.0;
    show.command(Command::Pause, 5_010)?;
    show.command(Command::Detach, 5_020)?;
    assert!(
        !show.interrupted()?,
        "a chosen pause is not an interruption"
    );
    assert_eq!(show.cover(Some(&safe)), Cover::LastFrame);
    assert_eq!(show.cover(Some(&front)), Cover::Black, "from older outputs");
    show.command(Command::Exit, 5_030)?;
    assert_eq!(show.cover(Some(&safe)), Cover::Black);
    Ok(())
}

#[test]
fn scores_need_permission_and_carry_their_state_without_the_source() -> Result<(), Error> {
    let deck = deck()?;
    let [a, b] = deck.pages;
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    let rows = |points: &str| ScoreReport::Rows {
        rows: vec![vec!["Lions".into(), points.into()]],
        settled: true,
    };
    assert_eq!(public(&show).scores, None);
    assert_eq!(show.presenter(1)?.1.scores.unwrap().state, None);
    assert_eq!(show.request_scores(a).unwrap_err(), Error::Unauthorized);
    assert_eq!(show.allow_scores(b), Err(Error::NoScoreboard));

    show.allow_scores(a)?;
    assert_eq!(public(&show).scores.unwrap().state, ScoreState::Waiting);
    let first = show.request_scores(a)?;
    let second = show.request_scores(a)?;
    let old = show.audience(2)?.0;
    assert!(show.report_scores(&second, rows("3"))?);
    assert_eq!(show.admit(&old, 2, &[]), Err(Stale::Generation));
    assert_eq!(
        show.report_scores(&first, rows("2")),
        Err(Error::StaleScores)
    );
    let shown = public(&show).scores.unwrap();
    assert_eq!(shown.state, ScoreState::Live);
    assert_eq!(*shown.rows, [vec!["Lions".to_owned(), "3".to_owned()]]);

    let bad = [
        vec![vec!["A".into(), "1".into()], vec!["B".into()]],
        vec![vec![String::new(); MAX_SCORE_COLUMNS + 1]],
        vec![vec!["A".into()]; MAX_SCORE_ROWS + 1],
        vec![vec!["A\0".into()]],
        vec![Vec::new()],
    ];
    for rows in bad {
        let request = show.request_scores(a)?;
        let report = ScoreReport::Rows {
            rows,
            settled: true,
        };
        assert_eq!(
            show.report_scores(&request, report),
            Err(Error::InvalidScores)
        );
        assert_eq!(public(&show).scores.unwrap(), shown);
    }
    for (report, state) in [
        (ScoreReport::Changed, ScoreState::Changed),
        (ScoreReport::Lost, ScoreState::Lost),
    ] {
        let request = show.request_scores(a)?;
        assert!(show.report_scores(&request, report)?);
        let now = public(&show).scores.unwrap();
        assert_eq!((now.state, &now.rows), (state, &shown.rows));
    }
    let request = show.request_scores(a)?;
    assert!(show.report_scores(&request, rows("3"))?);
    let request = show.request_scores(a)?;
    assert!(!show.report_scores(&request, rows("3"))?);

    show.command(Command::Pointer(Some([0.5, 0.5])), 10)?;
    show.command(Command::PlaceScores(ScorePlace::Corner), 10)?;
    let page = public(&show);
    assert!(matches!(
        page.overlays().collect::<Vec<_>>()[..],
        [
            Overlay::Scores(Scores {
                place: ScorePlace::Corner,
                ..
            }),
            Overlay::Countdown(_),
            Overlay::Pointer(_)
        ]
    ));
    let text = format!("{:?}", show.audience(2)?);
    for private in PRIVATE {
        assert!(!text.contains(private), "{private}");
    }
    let desk = show.presenter(1)?.1.scores.unwrap();
    assert_eq!(desk.source.name, PRIVATE[3]);
    show.command(Command::PlaceScores(ScorePlace::Off), 20)?;
    assert_eq!(public(&show).scores, None);
    show.command(Command::PlaceScores(ScorePlace::Full), 20)?;

    let pending = show.request_scores(a)?;
    assert!(show.forbid_scores(a)?);
    assert!(!show.forbid_scores(a)?);
    assert_eq!(public(&show).scores, None);
    assert_eq!(
        show.report_scores(&pending, rows("9")),
        Err(Error::Unauthorized)
    );
    show.allow_scores(a)?;
    let shown = show.audience(2)?.0;
    show.command(Command::Detach, 30)?;
    assert_eq!(show.cover(Some(&shown)), Cover::LastFrame);
    show.forbid_scores(a)?;
    assert_eq!(show.cover(Some(&shown)), Cover::Black);
    show.command(Command::Bind(SCREENS), 40)?;
    show.allow_scores(a)?;
    assert_eq!(
        show.report_scores(&pending, rows("9")),
        Err(Error::Unauthorized)
    );
    assert!(public(&show).scores.unwrap().rows.is_empty());
    assert_eq!(show.version()?, snapshot.version());
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn a_countdown_rings_once_and_not_for_time_spent_without_a_screen() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, SCREENS, 0)?;
    let bell = Bell {
        slide: deck.pages[0],
        sound: TimerSound::Alarm,
    };
    show.command(Command::ToggleTimer, 0)?;
    assert!(public(&show).countdown.unwrap().ahead);
    show.command(Command::FocusTimer(false), 1)?;
    assert!(!public(&show).countdown.unwrap().ahead);
    show.command(Command::Black(true), 2)?;
    show.command(Command::Tick, 59_999)?;
    assert_eq!(show.ring()?, []);
    show.command(Command::Black(false), 60_250)?;
    let timer = public(&show).countdown.unwrap();
    assert_eq!((timer.remaining_ms, timer.finished_ms), (0, Some(250)));
    assert_eq!(timer.ending, TimerEnding::Confetti);
    assert_eq!(show.ring()?, [bell]);
    show.command(Command::Tick, 61_000)?;
    assert_eq!(show.ring()?, []);

    show.command(Command::ToggleTimer, 61_000)?;
    assert_eq!(public(&show).countdown.unwrap().finished_ms, None);
    show.command(Command::Pause, 62_000)?;
    show.command(Command::Tick, 500_000)?;
    assert_eq!(public(&show).countdown.unwrap().remaining_ms, 59_000);
    show.command(Command::Resume, 500_000)?;
    show.command(Command::Detach, 560_000)?;
    show.command(Command::Bind(SCREENS), 561_000)?;
    show.command(Command::Resume, 561_000)?;
    assert_eq!(public(&show).countdown.unwrap().remaining_ms, 0);
    assert_eq!(show.ring()?, [], "an overdue bell is not replayed");
    show.command(Command::NextPage, 561_010)?;
    assert_eq!(
        show.command(Command::FocusTimer(true), 561_010),
        Err(Error::NoTimer)
    );
    show.command(Command::Exit, 561_020)?;
    assert_eq!(show.ring(), Err(Error::Exited));
    Ok(())
}

#[test]
fn exit_releases_the_frozen_document_even_while_frames_are_held() -> Result<(), Error> {
    let mut deck = deck()?;
    let bytes: Arc<[u8]> = Arc::from([1_u8, 2, 3].as_slice());
    let clip = deck.model.insert_on_slide(deck.pages[1], shape(0, 1))?;
    deck.model.record_slide_media(
        clip,
        SlideMedia::new(
            MediaKind::Video,
            MediaSource::Embedded {
                mime: "video/mp4".into(),
                bytes: Arc::clone(&bytes),
            },
        ),
    )?;
    let doc = Document::new(deck.model)?;
    let mut show = Show::new(&doc.snapshot()?, Start::Beginning, Mode::Window, SCREENS, 0)?;
    let held = show.audience(2)?;
    drop(doc);
    assert!(Arc::strong_count(&bytes) > 1);
    show.command(Command::Exit, 10)?;
    assert_eq!(Arc::strong_count(&bytes), 1);
    assert!(!show.accepts(&held.0, 2));
    Ok(())
}
