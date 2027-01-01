//! Members of animated groups, a video among them, on their way to a presenter.
#[cfg(feature = "gpu")]
#[path = "../../eoc-render/tests/gpu/device.rs"]
mod device;
#[cfg(feature = "gpu")]
#[path = "gpu/screens.rs"]
mod screens;

use std::num::NonZeroU64;
use std::sync::Arc;

use eoc_model::*;
use eoc_render::{
    Alpha, Canvas, CpuTiles, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Image,
    Layout, PixelFormat, TileFormat, Viewport,
};
use eoc_show::media::video::VideoFrame;
use eoc_show::preview::{self, Element, Error, Layer, compose};
use eoc_show::timeline::{Frame, Part, Timeline};

const SIZE: [u32; 2] = [320, 180];

struct Page {
    snapshot: Snapshot,
    slide: SlideId,
    /// Members back to front, with the outer group last.
    alone: ObjectId,
    video: ObjectId,
    moving: ObjectId,
    outer: ObjectId,
    movie: Arc<Image>,
}

fn add(model: &mut Model, [x, y, w, h]: [i64; 4], shape: Shape) -> ObjectId {
    let drawing = Drawing {
        left_emu: x * PX,
        top_emu: y * PX,
        width_emu: (w * PX) as u64,
        height_emu: (h * PX) as u64,
        shape,
    };
    model.insert(Object::Drawing(drawing)).unwrap()
}

fn auto(id: ObjectId, effect: AnimationEffect) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 1000,
        ..SlideAnimation::new(id, effect)
    }
}

/// `own` gives the video an effect of its own inside the moving groups.
fn page(own: bool) -> Page {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let size = SIZE.map(|n| u64::from(n) * PX as u64);
    let size = SlideSize {
        width_emu: size[0],
        height_emu: size[1],
    };
    model.set_slide_size(size).unwrap();
    let alone = add(&mut model, [20, 20, 60, 30], Shape::Ellipse);
    let poster = Shape::Picture(Picture {
        data: PictureData::new([1u8].as_slice().into(), 1, 1).unwrap(),
        crop: Crop::new(12_500, 0, 25_000, 10_000).unwrap(),
        alt_text: String::new(),
    });
    let video = add(&mut model, [40, 40, 80, 45], poster);
    let source = MediaSource::local("clip.mp4".into()).unwrap();
    let media = SlideMedia::new(MediaKind::Video, source);
    model.record_slide_media(video, media).unwrap();
    let moving = add(&mut model, [90, 60, 40, 40], Shape::Rectangle);
    let inner = add(
        &mut model,
        [40, 40, 90, 60],
        Shape::Group(vec![video, moving]),
    );
    let outer = add(
        &mut model,
        [20, 20, 110, 80],
        Shape::Group(vec![alone, inner]),
    );
    let mut effects = vec![
        auto(outer, AnimationEffect::Path("M 0 0 L .4 .1 E".into())),
        auto(outer, AnimationEffect::GrowShrink),
        auto(outer, AnimationEffect::FadeIn),
        auto(inner, AnimationEffect::Path("M 0 0 L 0 .2 E".into())),
        auto(inner, AnimationEffect::WipeIn),
        auto(moving, AnimationEffect::Path("M 0 0 L -.1 0 E".into())),
        auto(moving, AnimationEffect::ZoomIn),
    ];
    if own {
        effects.push(auto(video, AnimationEffect::Path("M 0 0 L .1 0 E".into())));
        effects.push(auto(video, AnimationEffect::FadeIn));
    }
    model.set_slide_animations(slide, effects).unwrap();
    let pixels: Vec<u8> = (0..18u8)
        .flat_map(|y| (0..32u8).flat_map(move |x| [x * 7, y * 13, 220, 255]))
        .collect();
    let (format, alpha) = (PixelFormat::Rgba8, Alpha::Premultiplied);
    let movie = Image::new(1, 0, [32, 18], 128, format, alpha, pixels.into());
    Page {
        snapshot: Document::new(model).unwrap().snapshot().unwrap(),
        slide,
        alone,
        video,
        moving,
        outer,
        movie: Arc::new(movie.unwrap()),
    }
}

impl Page {
    fn list(&self, id: ObjectId, rgba: [u8; 4]) -> Arc<DisplayList> {
        let layout = Layout {
            content_width_emu: NonZeroU64::new(u64::from(SIZE[0]) * PX as u64).unwrap(),
            content_height_emu: NonZeroU64::new(u64::from(SIZE[1]) * PX as u64).unwrap(),
        };
        let view = Viewport::new(SIZE[0], SIZE[1], 1., 1.).unwrap();
        let draw = Draw::Drawing { id, angle: 0, rgba };
        Arc::new(DisplayList::new(&self.snapshot, 0, layout, view, &[draw]).unwrap())
    }

    fn bounds(&self, id: ObjectId) -> SlideRect {
        let geometry = self.snapshot.model().slide_geometry(id).unwrap();
        geometry.visible_bounds.unwrap_or(geometry.bounds)
    }

    fn frames(&self) -> Vec<Frame> {
        let timeline = Timeline::new(&self.snapshot, self.slide).unwrap();
        let times = [0, 1, 170, 500, 730, 1000];
        times.map(|at| timeline.sample(at).unwrap()).into()
    }
}

#[test]
fn members_and_the_video_of_moving_groups_keep_their_place_opacity_and_clip() {
    let format = TileFormat {
        pixels: PixelFormat::Rgba8,
        row_alignment: 1,
    };
    for own in [false, true] {
        let page = page(own);
        let movie =
            VideoFrame::new(&page.snapshot, page.video, 32, 18, page.movie.bytes()).unwrap();
        let full = movie.clone().fill_page(&page.snapshot).unwrap();
        let lists = [
            (page.alone, page.list(page.alone, [250, 160, 0, 255])),
            (page.moving, page.list(page.moving, [0, 90, 200, 200])),
        ];
        let [width, height] = SIZE;
        let area = DeviceRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let tiles = lists
            .each_ref()
            .map(|(_, list)| list.paint(area, usize::MAX).unwrap());
        let canvas = Canvas::from(lists[0].1.key());
        let mut pictures = Vec::new();
        for frame in page.frames() {
            for film in [&movie, &full] {
                let layer = |at: usize| Layer::Animated {
                    tile: &tiles[at],
                    target: (lists[at].0, Part::Object),
                    bounds: page.bounds(lists[at].0),
                };
                let element = |at: usize| Element::Animated {
                    list: lists[at].1.clone(),
                    target: (lists[at].0, Part::Object),
                    bounds: page.bounds(lists[at].0),
                };
                let layers = [layer(0), Layer::Video(film), layer(1)];
                let video = Element::Video {
                    frame: film,
                    image: page.movie.clone(),
                };
                let elements = [element(0), video, element(1)];
                let expected = compose(&frame, &layers).unwrap();
                let scene = preview::scene(&frame, canvas, &elements).unwrap();
                let mut tiles = CpuTiles::new(format, 1 << 22).unwrap();
                let shown = tiles.update(&scene).unwrap();
                let pixels = shown.compose(|id| shown.changed.iter().find(|t| t.id == id));
                assert!(pixels.unwrap() == expected, "{own} {}", frame.elapsed_ms);
                #[cfg(feature = "gpu")]
                screens::each(&scene, |name, drawn| {
                    device::compare(name, drawn, &expected, 2, 8)
                });
                pictures.push(expected);
            }
        }
        // The film moves with its groups, while the one that fills the page stands still.
        let inked = |pixels: &Vec<u8>| pixels.iter().any(|n| *n != 0);
        assert!(!inked(&pictures[0]) && inked(&pictures[1]));
        assert!(pictures[6] != pictures[8] && pictures[8] != pictures[10]);
    }
}

#[test]
fn a_video_that_is_only_carried_lands_where_its_groups_take_it() {
    let page = page(false);
    let movie = VideoFrame::new(&page.snapshot, page.video, 32, 18, page.movie.bytes()).unwrap();
    let frames = page.frames();
    let canvas = Canvas::from(page.list(page.alone, [0; 4]).key());
    let element = Element::Video {
        frame: &movie,
        image: page.movie.clone(),
    };
    let last = frames.last().unwrap();
    let scene = preview::scene(last, canvas, std::slice::from_ref(&element)).unwrap();
    let placed = scene.layers()[0].placement;
    // The outer group grows about its own middle and both paths add up.
    let bounds = page.bounds(page.outer);
    let middle = bounds.left_emu as f64 + bounds.width_emu as f64 / 2.;
    let unit = PX as f64;
    assert!(placed.scale > 1.);
    let x = middle / unit * (1. - placed.scale) + 0.4 * f64::from(SIZE[0]);
    assert!((placed.offset[0] - x).abs() < 0.01, "{placed:?} {x}");
    assert_eq!(placed.opacity, 1.);
}

#[test]
fn a_layer_that_would_hide_an_effect_is_refused() {
    let page = page(false);
    let frame = &page.frames()[2];
    let canvas = Canvas::from(page.list(page.alone, [0; 4]).key());
    let ink = [0, 0, 0, 255];
    for id in [page.alone, page.moving] {
        let still = Element::Static(page.list(id, ink));
        let scene = preview::scene(frame, canvas, &[still]);
        assert_eq!(scene.err(), Some(Error::MissingPose));
    }
    let model = page.snapshot.model();
    let poster = matches!(model.object(page.video), Ok(Object::Drawing(_)));
    assert!(poster);
    // The group as one picture would leave its moving member behind.
    let member = page.list(page.alone, ink);
    let whole = Element::Animated {
        list: member,
        target: (page.outer, Part::Object),
        bounds: page.bounds(page.outer),
    };
    let scene = preview::scene(frame, canvas, &[whole]);
    assert_eq!(scene.err(), Some(Error::MissingPose));
}
