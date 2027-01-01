#[cfg(feature = "gpu")]
#[path = "../../eoc-render/tests/gpu/device.rs"]
mod device;

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::Arc;

use eoc_model::*;
use eoc_render::{
    Alpha, Canvas, CpuTiles, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Image,
    Layout, Overlay as Mark, Passage, PixelFormat, PixelTile, Rect, Scene, Target, TileFormat,
    TileId, Viewport,
};
use eoc_show::media::video::VideoFrame;
use eoc_show::preview::{self, Element, Layer, compose};
use eoc_show::session::{
    Audience, AudienceScene, Command, Mode, Pages, PictureError, Role, Show, Stale, Start, Surface,
    Targets,
};
use eoc_show::timeline::{Frame, Part};

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};
const SIZE: [u32; 2] = [384, 240];

/// Two pages, prepared once as a host prepares them for both routes.
struct Deck {
    snapshot: Snapshot,
    pages: [SlideId; 2],
    back: Arc<DisplayList>,
    front: Arc<DisplayList>,
    next: Arc<DisplayList>,
    animated: ObjectId,
    video: ObjectId,
    movie: Arc<Image>,
}

fn shape(shape: Shape, [left, top, width, height]: [i64; 4]) -> Drawing {
    Drawing {
        left_emu: left * PX,
        top_emu: top * PX,
        width_emu: (width * PX) as u64,
        height_emu: (height * PX) as u64,
        shape,
    }
}

fn canvas(snapshot: &Snapshot) -> Canvas {
    Canvas {
        version: snapshot.version(),
        resources: 0,
        layout: Layout {
            content_width_emu: NonZeroU64::new(96 * PX as u64).unwrap(),
            content_height_emu: NonZeroU64::new(60 * PX as u64).unwrap(),
        },
        viewport: Viewport::new(SIZE[0], SIZE[1], 4., 1.).unwrap(),
    }
}

fn list(snapshot: &Snapshot, draws: &[Draw]) -> Arc<DisplayList> {
    let Canvas {
        layout, viewport, ..
    } = canvas(snapshot);
    Arc::new(DisplayList::new(snapshot, 0, layout, viewport, draws).unwrap())
}

fn fill(id: ObjectId, rgba: [u8; 4]) -> Draw {
    Draw::Drawing { id, angle: 0, rgba }
}

fn deck(effect: TransitionEffect) -> Deck {
    let mut model = Model::default();
    let first = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 96 * PX as u64,
            height_emu: 60 * PX as u64,
        })
        .unwrap();
    let back = shape(Shape::Rectangle, [0, 0, 90, 60]);
    let back = model.insert_on_slide(first, back).unwrap();
    let poster = Shape::Picture(Picture {
        data: PictureData::new([1u8].as_slice().into(), 1, 1).unwrap(),
        crop: Crop::new(10_000, 20_000, 0, 5_000).unwrap(),
        alt_text: String::new(),
    });
    let video = shape(poster, [50, 8, 34, 22]);
    let video = model.insert_on_slide(first, video).unwrap();
    let source = MediaSource::local("clip.mp4".into()).unwrap();
    let media = SlideMedia::new(MediaKind::Video, source);
    model.record_slide_media(video, media).unwrap();
    let front = shape(Shape::Ellipse, [12, 10, 50, 40]);
    let animated = model.insert_on_slide(first, front).unwrap();
    let mut effects = Vec::new();
    for kind in [AnimationEffect::FadeIn, AnimationEffect::ZoomIn] {
        effects.push(SlideAnimation {
            start: AnimationStart::WithPrevious,
            duration_ms: 1000,
            ..SlideAnimation::new(animated, kind)
        });
    }
    model.set_slide_animations(first, effects).unwrap();
    let second = model.begin_slide().unwrap();
    let base = shape(Shape::Rectangle, [6, 4, 90, 50]);
    let base = model.insert_on_slide(second, base).unwrap();
    let disc = shape(Shape::Ellipse, [30, 12, 40, 40]);
    let disc = model.insert_on_slide(second, disc).unwrap();
    let transition = SlideTransition {
        effect,
        duration_ms: Some(400),
        ..Default::default()
    };
    model.record_slide_transition(second, transition).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let pixels: Vec<u8> = (0..18u8)
        .flat_map(|y| (0..32u8).flat_map(move |x| [x * 7, y * 13, 200, 255]))
        .collect();
    let movie = Image::new(
        1,
        0,
        [32, 18],
        128,
        PixelFormat::Rgba8,
        Alpha::Premultiplied,
        pixels.into(),
    );
    Deck {
        pages: [first, second],
        back: list(&snapshot, &[fill(back, [0, 40, 160, 255])]),
        front: list(&snapshot, &[fill(animated, [250, 120, 0, 190])]),
        next: list(
            &snapshot,
            &[
                fill(base, [20, 130, 60, 255]),
                fill(disc, [255, 255, 255, 128]),
            ],
        ),
        animated,
        video,
        movie: Arc::new(movie.unwrap()),
        snapshot,
    }
}

fn opaque(mut pixels: Vec<u8>) -> Vec<u8> {
    pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|pixel| pixel[3] = 255);
    pixels
}

impl Deck {
    fn show(&self) -> Show {
        let snapshot = &self.snapshot;
        Show::new(snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap()
    }

    fn movie(&self) -> VideoFrame<'_> {
        VideoFrame::new(&self.snapshot, self.video, 32, 18, self.movie.bytes()).unwrap()
    }

    fn elements<'a>(&self, page: SlideId, movie: &'a VideoFrame<'a>) -> Vec<Element<'a>> {
        if page == self.pages[1] {
            return vec![Element::Static(self.next.clone())];
        }
        let geometry = self.snapshot.model().slide_geometry(self.animated);
        vec![
            Element::Static(self.back.clone()),
            Element::Video {
                frame: movie,
                image: self.movie.clone(),
            },
            Element::Animated {
                list: self.front.clone(),
                target: (self.animated, Part::Object),
                bounds: geometry.unwrap().bounds,
            },
        ]
    }

    /// Paints the same elements with the existing CPU route.
    fn painted(&self, frame: &Frame) -> Vec<u8> {
        let movie = self.movie();
        let elements = self.elements(frame.slide, &movie);
        let [width, height] = SIZE;
        let area = DeviceRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let tiles: Vec<_> = elements
            .iter()
            .map(|element| match element {
                Element::Static(list) | Element::Animated { list, .. } => {
                    Some(list.paint(area, usize::MAX).unwrap())
                }
                _ => None,
            })
            .collect();
        let layers: Vec<_> = elements
            .iter()
            .zip(&tiles)
            .map(|(element, tile)| match (element, tile) {
                (Element::Static(_), Some(tile)) => Layer::Static(tile),
                (Element::Animated { target, bounds, .. }, Some(tile)) => Layer::Animated {
                    tile,
                    target: *target,
                    bounds: *bounds,
                },
                _ => Layer::Video(&movie),
            })
            .collect();
        compose(frame, &layers).unwrap()
    }

    /// The audience scene at this moment, and the pixels that it must show.
    fn moment(&self, show: &Show) -> (Surface, Scene, Vec<u8>) {
        let (surface, audience) = show.audience(2).unwrap();
        let movie = self.movie();
        let canvas = canvas(&self.snapshot);
        let Audience::Slide(page) = &audience else {
            let scene = surface.scene(&audience, canvas, Pages::One(&[])).unwrap();
            let black = opaque(vec![0; (SIZE[0] * SIZE[1] * 4) as usize]);
            return (surface, show.release(scene, 2).unwrap(), black);
        };
        let (scene, pixels) = if let Some(transition) = page.transition {
            let frames = show.transition_frames().unwrap().unwrap();
            let [from, to] = &frames;
            let old = self.elements(from.slide, &movie);
            let new = self.elements(to.slide, &movie);
            let pages = Pages::Two([(from, &old), (to, &new)]);
            let scene = surface.scene(&audience, canvas, pages).unwrap();
            let (at, total) = (transition.progress_ms, transition.duration_ms);
            let passage = Passage::new(transition.effect, at, total).unwrap();
            let [old, new] = [from, to].map(|frame| self.painted(frame));
            let [old, new] = [&old, &new].map(|page| page.as_chunks::<4>().0);
            let mut mixed = Vec::new();
            let width = SIZE[0] as usize;
            assert!(passage.paint(old, new, width, &mut mixed, &mut || false));
            (scene, mixed.into_flattened())
        } else {
            let elements = self.elements(page.slide, &movie);
            let scene = surface.scene(&audience, canvas, Pages::One(&elements));
            let frame = show.presenter(1).unwrap().1.current.unwrap();
            (scene.unwrap(), self.painted(&frame))
        };
        assert_eq!(scene.surface().role(), Role::Audience);
        (surface, show.release(scene, 2).unwrap(), opaque(pixels))
    }
}

/// Every moment worth a look, from the first animation through the transition and back.
fn play(deck: &Deck, mut see: impl FnMut(&str, &mut Show)) {
    let mut show = deck.show();
    for at in [0, 130, 500, 777, 1000] {
        show.command(Command::Tick, at).unwrap();
        see(&format!("page {at}"), &mut show);
    }
    show.command(Command::NextPage, 1100).unwrap();
    for at in [1100, 1101, 1233, 1300, 1301, 1499, 1500] {
        show.command(Command::Tick, at).unwrap();
        see(&format!("transition {at}"), &mut show);
    }
    show.command(Command::Black(true), 1600).unwrap();
    see("black", &mut show);
    show.command(Command::Black(false), 1700).unwrap();
    see("again", &mut show);
    // The first page returns with its older display lists.
    show.command(Command::PreviousPage, 1800).unwrap();
    show.command(Command::Tick, 2900).unwrap();
    see("back", &mut show);
}

#[test]
fn every_transition_and_animation_matches_the_painted_page() {
    let format = TileFormat {
        pixels: PixelFormat::Bgra8,
        row_alignment: 256,
    };
    for effect in TransitionEffect::PRESETS {
        let deck = deck(effect);
        let mut tiles = CpuTiles::new(format, 16 << 20).unwrap();
        let mut held: HashMap<TileId, PixelTile> = HashMap::new();
        play(&deck, |name, show| {
            let (_, scene, expected) = deck.moment(show);
            let mut frame = tiles.update(&scene).unwrap();
            held.extend(frame.changed.drain(..).map(|tile| (tile.id, tile)));
            let pixels = frame.compose(|id| held.get(&id)).unwrap();
            let wrong = pixels.iter().zip(&expected).filter(|(a, b)| a != b).count();
            assert_eq!(wrong, 0, "{effect:?} {name}");
        });
    }
}

fn refusal(result: Result<AudienceScene, PictureError>) -> PictureError {
    result.map(|_| ()).unwrap_err()
}

#[test]
fn private_marks_and_stale_surfaces_never_reach_an_audience_scene() {
    let deck = deck(TransitionEffect::PushLeft);
    let canvas = canvas(&deck.snapshot);
    let mut show = deck.show();
    let (surface, audience) = show.audience(2).unwrap();
    let movie = deck.movie();
    let elements = deck.elements(deck.pages[0], &movie);
    let mark = |role| {
        let id = deck.animated;
        let bounds = Rect::from_emu(0, 0, PX as u64, PX as u64).unwrap();
        let rgba = [255; 4];
        let overlay = Draw::Overlay {
            id,
            role,
            bounds,
            rgba,
        };
        Element::Static(list(&deck.snapshot, &[overlay]))
    };
    let roles = [
        Mark::Comment,
        Mark::Selection,
        Mark::Caret(0),
        Mark::DragHandle(1),
    ];
    for role in roles {
        let private = PictureError::Private(Target::Overlay(deck.animated, role));
        let marked = [elements.clone(), vec![mark(role)]].concat();
        let scene = surface.scene(&audience, canvas, Pages::One(&marked));
        assert_eq!(refusal(scene), private);
    }
    let desk = show.presenter(1).unwrap().0;
    let scene = desk.scene(&audience, canvas, Pages::One(&elements));
    assert_eq!(refusal(scene), PictureError::NotAudience);
    let small = Canvas {
        viewport: Viewport::new(96, 60, 1., 1.).unwrap(),
        ..canvas
    };
    let scene = surface.scene(&audience, small, Pages::One(&elements));
    assert_eq!(refusal(scene), PictureError::WrongViewport);

    let build = |surface: &Surface| {
        let pages = Pages::One(&elements);
        surface.scene(&audience, canvas, pages).unwrap()
    };
    assert_eq!(
        show.release(build(&surface), 1).err(),
        Some(Stale::WrongTarget)
    );
    show.command(Command::Tick, 16).unwrap();
    assert_eq!(
        show.release(build(&surface), 2).err(),
        Some(Stale::Generation)
    );
    show.command(Command::Bind(SCREENS), 20).unwrap();
    assert_eq!(show.release(build(&surface), 2).err(), Some(Stale::Revoked));

    show.command(Command::Resume, 20).unwrap();
    show.command(Command::NextPage, 1100).unwrap();
    show.command(Command::Tick, 1200).unwrap();
    let (surface, audience) = show.audience(2).unwrap();
    let scene = surface.scene(&audience, canvas, Pages::One(&elements));
    assert_eq!(refusal(scene), PictureError::InTransition);
    let [from, to] = show.transition_frames().unwrap().unwrap();
    let new = deck.elements(to.slide, &movie);
    for role in roles {
        let private = PictureError::Private(Target::Overlay(deck.animated, role));
        let marked = [mark(role)];
        for pages in [
            [(&from, &marked[..]), (&to, &new)],
            [(&from, &elements), (&to, &marked)],
        ] {
            let scene = surface.scene(&audience, canvas, Pages::Two(pages));
            assert_eq!(refusal(scene), private);
        }
    }
    let swapped = Pages::Two([(&to, &new), (&from, &elements)]);
    let stale = PictureError::Layers(preview::Error::IncompatibleFrames);
    assert_eq!(refusal(surface.scene(&audience, canvas, swapped)), stale);
}

#[cfg(feature = "gpu")]
#[test]
fn a_show_plays_on_the_gpu_and_survives_losing_it_during_a_transition() {
    use device::*;
    use eoc_render::gpu::{Delivery, Drawing, Gpu, Host, Limits, Options};

    for gpu in gpus() {
        let backend = gpu.info().backend;
        for effect in TransitionEffect::PRESETS {
            let deck = deck(effect);
            let mut presenter = presenter(&gpu, PixelFormat::Bgra8, Limits::default());
            play(&deck, |name, show| {
                let (surface, scene, expected) = deck.moment(show);
                presenter.request(scene).unwrap();
                match next(&mut presenter) {
                    Delivery::Frame(frame) => {
                        assert_eq!(show.admit(&surface, 2, &[frame.key]), Ok(()));
                        let label = format!("{backend:?} {effect:?} {name}");
                        compare(&label, &read(&gpu, &frame), &expected, 2, 8);
                        let screen = u64::from(SIZE[0] * SIZE[1] * 4);
                        assert!(frame.uploaded_bytes < screen * 2);
                        if name.starts_with("transition") && name != "transition 1100" {
                            assert!(frame.uploaded_bytes < screen / 4, "{label}");
                        }
                    }
                    Delivery::Unchanged(_) => {}
                    other => panic!("{other:?}"),
                }
            });
            assert_ne!(presenter.status().drawing, Drawing::Cpu);
        }

        let options = Options {
            backends: backend.into(),
            ..Options::default()
        };
        let own = Gpu::open(&options).unwrap();
        let deck = deck(TransitionEffect::FadeSmoothly);
        let mut presenter = device::presenter(&own, PixelFormat::Rgba8, Limits::default());
        let mut show = deck.show();
        show.command(Command::NextPage, 1100).unwrap();
        show.command(Command::Tick, 1200).unwrap();
        presenter.request(deck.moment(&show).1).unwrap();
        assert!(matches!(next(&mut presenter), Delivery::Frame(_)));
        own.device().destroy();
        show.command(Command::Tick, 1250).unwrap();
        let (_, scene, expected) = deck.moment(&show);
        presenter.request(scene).unwrap();
        let Delivery::Tiles(frame) = next(&mut presenter) else {
            panic!("{:?}", presenter.status());
        };
        let pixels = frame.compose(|id| frame.changed.iter().find(|t| t.id == id));
        assert!(pixels.unwrap() == expected);
        // The show keeps its clock while the drawing path changes.
        presenter
            .restore(gpu.clone(), PixelFormat::Rgba8, Host::SameDevice)
            .unwrap();
        show.command(Command::Tick, 1300).unwrap();
        let (_, scene, expected) = deck.moment(&show);
        presenter.request(scene).unwrap();
        let Delivery::Frame(frame) = next(&mut presenter) else {
            panic!("{:?}", presenter.status());
        };
        compare("restored show", &read(&gpu, &frame), &expected, 2, 8);
    }
}
