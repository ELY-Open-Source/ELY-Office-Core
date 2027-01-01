//! The Morph part of acceptance row A35, driven through a running show.
#[cfg(feature = "gpu")]
#[path = "../../eoc-render/tests/gpu/device.rs"]
mod device;

use std::collections::BTreeMap;

use eoc_model::{EMU_PER_LOGICAL_PX as PX, *};
use eoc_render::Viewport;
use eoc_show::morph::Morph;
use eoc_show::session::{
    Audience, AudiencePage, Checkpoint, Command, Error, Mode, Show, Start, Surface, Targets,
};
use eoc_show::timeline::{Frame, Part, Timeline};
use eoc_text::Fonts;

const W: u32 = 120;
const H: u32 = 60;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];
const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

type Result<T> = std::result::Result<T, Error>;

struct Deck {
    model: Model,
    pages: [SlideId; 4],
    boxes: [ObjectId; 4],
    /// Appears with the first click on the first and second page.
    late: [ObjectId; 2],
}

fn block(
    model: &mut Model,
    page: SlideId,
    [x, y]: [i64; 2],
    name: &str,
    rgba: [u8; 4],
) -> ObjectId {
    let id = model
        .insert_on_slide(
            page,
            Drawing {
                left_emu: x * PX,
                top_emu: y * PX,
                width_emu: 20 * PX as u64,
                height_emu: 20 * PX as u64,
                shape: Shape::Rectangle,
            },
        )
        .unwrap();
    let settings = SlideObjectSettings {
        name: name.into(),
        ..Default::default()
    };
    model.set_slide_object_settings(id, settings).unwrap();
    let style = DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        ..Default::default()
    };
    model.set_drawing_style(id, style).unwrap();
    id
}

/// A red box moves right by 40 pixels on each page. The last page is hidden.
fn deck() -> Result<Deck> {
    let mut model = Model::default();
    let mut pages = Vec::new();
    for _ in 0..4 {
        pages.push(model.begin_slide()?);
    }
    model.set_slide_size(SlideSize {
        width_emu: u64::from(W) * PX as u64,
        height_emu: u64::from(H) * PX as u64,
    })?;
    let mut boxes = Vec::new();
    for (&page, x) in pages.iter().zip([0, 40, 80, 0]) {
        boxes.push(block(&mut model, page, [x, 0], "!!box", RED));
        model.record_slide_transition(
            page,
            SlideTransition {
                effect: TransitionEffect::Morph(MorphMode::Object),
                duration_ms: Some(1000),
                ..Default::default()
            },
        )?;
    }
    let mut late = Vec::new();
    for (&page, x) in pages[..2].iter().zip([0, 40]) {
        let id = block(&mut model, page, [x, 40], "!!late", BLUE);
        let appear = SlideAnimation::new(id, AnimationEffect::Appear);
        model.set_slide_animations(page, vec![appear])?;
        late.push(id);
    }
    model.set_slide_hidden(pages[3], true)?;
    model.set_custom_shows(vec![CustomShow {
        name: "side".into(),
        slides: vec![pages[2]],
    }])?;
    Ok(Deck {
        model,
        pages: pages.try_into().unwrap(),
        boxes: boxes.try_into().unwrap(),
        late: late.try_into().unwrap(),
    })
}

fn begin(snapshot: &Snapshot) -> Result<Show> {
    Show::new(snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0)
}

fn page(show: &Show) -> Result<(Surface, AudiencePage)> {
    let (surface, Audience::Slide(page)) = show.audience(2)? else {
        panic!("no page")
    };
    Ok((surface, page))
}

fn shown(frame: &Frame, id: ObjectId) -> bool {
    frame.layers[&(id, Part::Object)].visible
}

fn first(snapshot: &Snapshot, slide: SlideId) -> Result<Frame> {
    Ok(Timeline::new(snapshot, slide)?.sample(0)?)
}

struct Host {
    snapshot: Snapshot,
    fonts: Fonts,
}

impl Host {
    /// Uses only what the running show reports.
    fn paint(&mut self, show: &Show) -> Result<(Morph, Vec<u8>)> {
        let running = page(show)?.1.transition.unwrap();
        let TransitionEffect::Morph(mode) = running.effect else {
            panic!("{running:?}")
        };
        let [from, to] = show.transition_frames()?.unwrap();
        assert_eq!(from.slide, running.from);
        let plan = Morph::new(&self.snapshot, &mut self.fonts, &from, &to, mode).unwrap();
        let progress = f64::from(running.progress_ms) / f64::from(running.duration_ms);
        let view = Viewport::new(W, H, 1., 1.).unwrap();
        let pixels = plan
            .frame(&mut self.fonts, view, progress, &BTreeMap::new())
            .unwrap();
        Ok((plan, pixels))
    }
}

fn at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    pixels.as_chunks::<4>().0[(y * W + x) as usize]
}

#[test]
fn a_morph_plays_from_the_finished_clicks_is_cut_by_a_jump_and_returns() -> Result<()> {
    let d = deck()?;
    let [a, b, c, hidden] = d.pages;
    let snapshot = Document::new(d.model)?.snapshot()?;
    let mut host = Host {
        snapshot: snapshot.clone(),
        fonts: Fonts::default(),
    };
    let mut show = begin(&snapshot)?;
    assert_eq!(show.transition_frames()?, None);
    show.command(Command::Advance, 100)?;
    show.command(Command::Advance, 200)?;
    show.command(Command::Tick, 700)?;
    let (surface, half) = page(&show)?;
    let running = half.transition.unwrap();
    assert_eq!((running.from, running.progress_ms), (a, 500));
    let [from, to] = show.transition_frames()?.unwrap();
    assert!(shown(&from, d.late[0]) && !shown(&to, d.late[1]));
    assert_eq!(to, first(&snapshot, b)?);
    let (plan, pixels) = host.paint(&show)?;
    assert_eq!(plan.slides(), [a, b]);
    assert!(plan.pairs().contains(&(d.boxes[0], d.boxes[1])));
    assert_eq!(at(&pixels, 30, 10), RED);
    assert_eq!((at(&pixels, 10, 10), at(&pixels, 50, 10)), (CLEAR, CLEAR));
    // The clicked object has no visible counterpart yet, so it fades where it was.
    assert!((100..156).contains(&at(&pixels, 10, 50)[2]));

    show.command(Command::Jump(hidden), 700)?;
    assert!(!show.accepts(&surface, 2));
    show.command(Command::Tick, 1_200)?;
    let cut = page(&show)?.1.transition.unwrap();
    assert_eq!((cut.from, cut.progress_ms), (b, 500));
    assert_ne!(cut.visit, running.visit);
    // The page left halfway had arrived on screen in its first state.
    assert_eq!(
        show.transition_frames()?.unwrap(),
        [first(&snapshot, b)?, first(&snapshot, hidden)?]
    );
    let (plan, pixels) = host.paint(&show)?;
    assert_eq!(plan.pairs(), [(d.boxes[1], d.boxes[3])]);
    assert_eq!(at(&pixels, 30, 10), RED);

    show.command(Command::PreviousPage, 1_300)?;
    assert_eq!(show.current()?, Some(b));
    assert_eq!(show.transition_frames()?, None);
    let back = page(&show)?.1;
    assert_eq!(back.transition, None);
    assert!(back.layers[&(d.late[1], Part::Object)].visible);
    show.command(Command::NextPage, 1_400)?;
    let [from, _] = show.transition_frames()?.unwrap();
    assert!(shown(&from, d.late[1]), "the finished page morphs away");
    assert_eq!(show.current()?, Some(c));

    let mut direct = begin(&snapshot)?;
    direct.command(Command::NextPage, 100)?;
    let [from, _] = direct.transition_frames()?.unwrap();
    assert!(!shown(&from, d.late[0]), "a skipped click stays undone");
    Ok(())
}

#[test]
fn a_click_during_a_morph_waits_for_it_and_never_changes_its_plan() -> Result<()> {
    let d = deck()?;
    let snapshot = Document::new(d.model)?.snapshot()?;
    let mut show = begin(&snapshot)?;
    show.command(Command::NextPage, 100)?;
    let frames = show.transition_frames()?;
    let turn = page(&show)?.1.transition.unwrap().visit;
    assert!(show.command(Command::Advance, 400)?);
    let key = (d.late[1], Part::Object);
    for at in [400, 1_099] {
        show.command(Command::Tick, at)?;
        let now = page(&show)?.1;
        assert!(!now.layers[&key].visible);
        assert_eq!(now.transition.unwrap().visit, turn);
        assert_eq!(show.transition_frames()?, frames);
    }
    show.command(Command::Tick, 1_100)?;
    let now = page(&show)?.1;
    assert!(now.layers[&key].visible && now.transition.is_none());

    let mut quick = begin(&snapshot)?;
    quick.command(Command::NextPage, 100)?;
    quick.command(Command::Advance, 400)?;
    quick.command(Command::Advance, 500)?;
    let [from, _] = quick.transition_frames()?.unwrap();
    assert_eq!(from.slide, d.pages[1]);
    assert!(
        !shown(&from, d.late[1]),
        "nothing flashes up that was not on screen"
    );
    Ok(())
}

#[test]
fn a_restored_morph_keeps_its_frames_and_a_custom_show_returns_to_its_page() -> Result<()> {
    let d = deck()?;
    let [a, b, c, _] = d.pages;
    let snapshot = Document::new(d.model)?.snapshot()?;
    let side = ShowAction::Custom {
        name: "side".into(),
        returns: true,
    };
    let mut show = begin(&snapshot)?;
    show.command(Command::Advance, 100)?;
    show.command(Command::Action(&side), 200)?;
    show.command(Command::Tick, 450)?;
    let bytes = show.checkpoint(&[])?.encode();
    let record = Checkpoint::decode(&bytes).unwrap();
    let mut copy = Show::restore(&snapshot, &record, 9_000)?.show;
    copy.command(Command::Bind(SCREENS), 9_000)?;
    copy.command(Command::Resume, 9_000)?;
    assert_eq!(copy.transition_frames()?, show.transition_frames()?);
    let mut host = Host {
        snapshot: snapshot.clone(),
        fonts: Fonts::default(),
    };
    let (plan, pixels) = host.paint(&copy)?;
    assert_eq!(plan.slides(), [a, c]);
    assert_eq!(pixels, host.paint(&show)?.1);
    assert_eq!(at(&pixels, 30, 10), RED, "a quarter of the way to 80");

    copy.command(Command::Return, 9_100)?;
    assert_eq!((copy.current()?, copy.returning()?), (Some(a), 0));
    assert_eq!(copy.transition_frames()?, None);
    assert!(page(&copy)?.1.layers[&(d.late[0], Part::Object)].visible);
    copy.command(Command::Advance, 9_200)?;
    assert_eq!(copy.current()?, Some(b));
    let [from, _] = copy.transition_frames()?.unwrap();
    assert!(shown(&from, d.late[0]));
    Ok(())
}

#[test]
fn edits_during_a_morph_reach_only_the_next_show() -> Result<()> {
    let d = deck()?;
    let doc = Document::new(d.model)?;
    let snapshot = doc.snapshot()?;
    let mut show = begin(&snapshot)?;
    show.command(Command::NextPage, 100)?;
    let frames = show.transition_frames()?;
    let edited = doc.edit(snapshot.version(), |tx| {
        tx.set_slide_transition(d.pages[1], SlideTransition::default())?;
        tx.set_slide_animations(d.pages[0], Vec::new())
    })?;
    show.command(Command::Tick, 600)?;
    assert_eq!(show.transition_frames()?, frames);
    assert_eq!(show.version()?, snapshot.version());
    show.command(Command::Exit, 700)?;
    assert!(matches!(show.transition_frames(), Err(Error::Exited)));
    let mut next = begin(&edited)?;
    assert!(page(&next)?.1.layers.is_empty());
    next.command(Command::NextPage, 100)?;
    assert_eq!(next.version()?, edited.version());
    assert_eq!(page(&next)?.1.transition, None);
    Ok(())
}

#[cfg(feature = "gpu")]
#[test]
fn a_running_morph_reaches_the_screen_through_the_presenter() -> Result<()> {
    use std::collections::HashMap;
    use std::num::NonZeroU64;
    use std::sync::Arc;

    use eoc_render::gpu::{Delivery, Drawing, Limits, Presenter};
    use eoc_render::{Alpha, Canvas, Image, Layout, PixelFormat};
    use eoc_show::preview;
    use eoc_show::session::{Pages, PictureError, Stale};

    let d = deck()?;
    let snapshot = Document::new(d.model)?.snapshot()?;
    let mut host = Host {
        snapshot: snapshot.clone(),
        fonts: Fonts::default(),
    };
    let side = |n: u32| NonZeroU64::new(u64::from(n) * PX as u64).unwrap();
    let canvas = Canvas {
        version: snapshot.version(),
        resources: 0,
        layout: Layout {
            content_width_emu: side(W),
            content_height_emu: side(H),
        },
        viewport: Viewport::new(W, H, 1., 1.).unwrap(),
    };
    let picture = |size: [u32; 2], revision: u32, pixels: &[u8]| {
        let (format, alpha) = (PixelFormat::Rgba8, Alpha::Premultiplied);
        let stride = size[0] * 4;
        Arc::new(
            Image::new(
                7,
                revision.into(),
                size,
                stride,
                format,
                alpha,
                pixels.into(),
            )
            .unwrap(),
        )
    };
    let cpu = Presenter::cpu(None, device::FORMAT, Limits::default()).unwrap();
    let mut screens = vec![(None, cpu)];
    for gpu in device::gpus() {
        let presenter = device::presenter(&gpu, PixelFormat::Bgra8, Limits::default());
        screens.push((Some(gpu), presenter));
    }
    for (gpu, mut presenter) in screens {
        let mut show = begin(&snapshot)?;
        show.command(Command::NextPage, 100)?;
        let mut held = HashMap::new();
        let mut last = None;
        for (now, left) in [(100, 0), (350, 10), (600, 20), (1_099, 40)] {
            show.command(Command::Tick, now)?;
            let (surface, audience) = show.audience(2)?;
            let progress = page(&show)?.1.transition.unwrap().progress_ms;
            let (_, mut expected) = host.paint(&show)?;
            let image = picture([W, H], progress, &expected);
            let build = |canvas, pages| surface.scene(&audience, canvas, pages);
            let half = picture([W / 2, H], progress, &expected);
            let refused = build(canvas, Pages::Morph(&half)).err();
            assert_eq!(refused, Some(PictureError::WrongViewport));
            let refused = build(canvas, Pages::One(&[])).err();
            assert_eq!(refused, Some(PictureError::InTransition));

            let scene = build(canvas, Pages::Morph(&image)).unwrap();
            let scene = show.release(scene, 2).unwrap();
            presenter.request(scene.clone()).unwrap();
            // The audience window is opaque where the painted page is not.
            expected
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p[3] = 255);
            let (key, shown) = match (device::next(&mut presenter), &gpu) {
                (Delivery::Tiles(mut frame), None) => {
                    assert!(!frame.changed.is_empty());
                    held.extend(frame.changed.drain(..).map(|tile| (tile.id, tile)));
                    (frame.key, frame.compose(|id| held.get(&id)).unwrap())
                }
                (Delivery::Frame(frame), Some(gpu)) => (frame.key, device::read(gpu, &frame)),
                (other, _) => panic!("{other:?}"),
            };
            assert_eq!(show.admit(&surface, 2, &[key]), Ok(()));
            let name = gpu.as_ref().map(|gpu| gpu.info().backend);
            device::compare(
                &format!("{name:?} {now}"),
                &shown,
                &expected,
                u8::from(gpu.is_some()),
                0,
            );
            assert_eq!(at(&shown, left + 10, 10), RED, "{now}");
            assert_eq!(at(&shown, left + 25, 10), [0, 0, 0, 255], "{now}");

            // The same moment again costs no pixels.
            presenter.request(scene).unwrap();
            assert!(matches!(
                device::next(&mut presenter),
                Delivery::Unchanged(_)
            ));
            last = Some((build(canvas, Pages::Morph(&image)).unwrap(), image));
        }
        assert_eq!(presenter.status().drawing == Drawing::Cpu, gpu.is_none());

        show.command(Command::Tick, 1_100)?;
        let (scene, image) = last.unwrap();
        assert_eq!(show.release(scene, 2).err(), Some(Stale::Generation));
        let (surface, audience) = show.audience(2)?;
        let late = surface.scene(&audience, canvas, Pages::Morph(&image));
        let stale = PictureError::Layers(preview::Error::IncompatibleFrames);
        assert_eq!(late.err(), Some(stale));
    }
    Ok(())
}
