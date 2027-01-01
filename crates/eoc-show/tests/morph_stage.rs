//! A morph drawn from uploaded outlines and pictures looks like the frame that the CPU paints.
mod staged;

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;

use eoc_model::{EMU_PER_LOGICAL_PX as PX, *};
use eoc_render::{Picture as Pixels, Source, Viewport, picture_data};
use eoc_show::morph::{Morph, Repaint, Slow, Stage};
use eoc_show::timeline::Timeline;
use eoc_text::Fonts;

const DEGREE: i32 = 60_000;
const RED: [u8; 4] = [220, 30, 20, 255];
const BLUE: [u8; 4] = [20, 60, 230, 255];

struct Deck {
    model: Model,
    pages: [SlideId; 2],
}

impl Deck {
    fn new() -> Self {
        let mut model = Model::default();
        let pages = [model.begin_slide().unwrap(), model.begin_slide().unwrap()];
        let size = SlideSize {
            width_emu: 240 * PX as u64,
            height_emu: 160 * PX as u64,
        };
        model.set_slide_size(size).unwrap();
        Self { model, pages }
    }

    fn add(
        &mut self,
        side: usize,
        name: &str,
        [x, y, w, h]: [i64; 4],
        shape: Shape,
        style: DrawingStyle,
    ) -> ObjectId {
        let drawing = Drawing {
            left_emu: x * PX,
            top_emu: y * PX,
            width_emu: (w * PX) as u64,
            height_emu: (h * PX) as u64,
            shape,
        };
        let id = self
            .model
            .insert_on_slide(self.pages[side], drawing)
            .unwrap();
        let settings = SlideObjectSettings {
            name: format!("!!{name}"),
            ..Default::default()
        };
        self.model.set_slide_object_settings(id, settings).unwrap();
        self.model.set_drawing_style(id, style).unwrap();
        id
    }

    fn pair(
        &mut self,
        name: &str,
        areas: [[i64; 4]; 2],
        shape: &Shape,
        styles: [DrawingStyle; 2],
    ) -> [ObjectId; 2] {
        let [first, last] = styles;
        [
            self.add(0, name, areas[0], shape.clone(), first),
            self.add(1, name, areas[1], shape.clone(), last),
        ]
    }

    fn finish(self) -> Finished {
        Finished {
            snapshot: Document::new(self.model).unwrap().snapshot().unwrap(),
            pages: self.pages,
        }
    }
}

struct Finished {
    snapshot: Snapshot,
    pages: [SlideId; 2],
}

impl Finished {
    fn stage(&self, fonts: &mut Fonts, view: Viewport, mode: MorphMode) -> Stage {
        let timeline = |id| Timeline::new(&self.snapshot, id).unwrap();
        let [from, to] = self.pages.map(|id| timeline(id).sample(0).unwrap());
        let morph = Morph::new(&self.snapshot, fonts, &from, &to, mode).unwrap();
        Stage::new(Arc::new(morph), view, &BTreeMap::new()).unwrap()
    }
}

fn view() -> Viewport {
    Viewport::new(480, 320, 2., 1.).unwrap()
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice();
    fonts.add_embedded(data.into()).unwrap();
    fonts
}

fn filled(fill: Fill) -> DrawingStyle {
    DrawingStyle {
        fill: Some(fill),
        ..Default::default()
    }
}

fn border(width: i64, rgba: [u8; 4]) -> Option<Stroke> {
    Some(Stroke {
        width_emu: (width * PX) as u64,
        rgba,
    })
}

fn stop(offset: u32, rgba: [u8; 4]) -> ColorStop {
    ColorStop { offset, rgba }
}

fn star(size: i64) -> Shape {
    let points = [[50, 0], [80, 100], [0, 35], [100, 35], [20, 100]];
    let at = |p: [i64; 2]| p.map(|n| n * size * PX / 100);
    let mut segments = vec![Segment::Move(at(points[0]))];
    segments.extend(points[1..].iter().map(|p| Segment::Line(at(*p))));
    segments.push(Segment::Close);
    Shape::Path(VectorPath {
        segments,
        even_odd: true,
    })
}

fn photo(bytes: &[u8]) -> Shape {
    Shape::Picture(Picture {
        data: picture_data(bytes.into()).unwrap(),
        crop: Crop::new(10_000, 0, 5_000, 20_000).unwrap(),
        alt_text: String::new(),
    })
}

/// A 6 by 4 bitmap, so that enlarging it shows every interpolated colour.
fn bitmap() -> Vec<u8> {
    let mut data = b"BM".to_vec();
    let word = |data: &mut Vec<u8>, value: u32| data.extend(value.to_le_bytes());
    for value in [54 + 80, 0, 54, 40, 6, 4] {
        word(&mut data, value);
    }
    data.extend([1, 0, 24, 0]);
    for value in [0, 80, 2835, 2835, 0, 0] {
        word(&mut data, value);
    }
    for y in 0..4u8 {
        for x in 0..6u8 {
            data.extend([x * 50, y * 80, 255 - x * 40]);
        }
        data.extend([0, 0]);
    }
    data
}

/// Compares several moments and returns what the CPU painted again after the first.
fn play(stage: &mut Stage, fonts: &mut Fonts, view: Viewport, edges: usize) -> Vec<Repaint> {
    let mut repaints = Vec::new();
    for t in [0., 0.15, 0.4, 0.5, 0.85, 1.] {
        let morph = stage.morph().clone();
        let expected = morph.frame(fonts, view, t, &BTreeMap::new()).unwrap();
        let moment = stage.moment(fonts, t).unwrap();
        println!("progress {t}");
        staged::check(&staged::scene(stage, view, &moment), &expected, edges);
        repaints.extend_from_slice(moment.repaints());
    }
    repaints.sort_unstable();
    repaints.dedup();
    repaints
}

#[test]
fn paints_borders_turns_and_flips_need_no_pixels_from_the_cpu() {
    let mut deck = Deck::new();
    let linear = |angle, first, last| Fill::Linear {
        angle,
        stops: vec![stop(0, first), stop(40_000, BLUE), stop(100_000, last)],
    };
    deck.pair(
        "gradient",
        [[5, 5, 60, 40], [90, 60, 110, 50]],
        &Shape::Rectangle,
        [
            DrawingStyle {
                stroke: border(3, RED),
                angle: 20 * DEGREE,
                ..filled(linear(0, RED, [0, 200, 0, 90]))
            },
            DrawingStyle {
                stroke: border(6, BLUE),
                angle: 75 * DEGREE,
                ..filled(linear(90 * DEGREE, BLUE, [255, 255, 0, 255]))
            },
        ],
    );
    let radial = |radius: i64, rgba| Fill::Radial {
        center: [20 * PX, 15 * PX],
        radius_emu: (radius * PX) as u64,
        stops: vec![stop(0, [255; 4]), stop(100_000, rgba)],
    };
    deck.pair(
        "radial",
        [[150, 10, 50, 40], [20, 100, 80, 50]],
        &Shape::Ellipse,
        [
            filled(radial(30, RED)),
            DrawingStyle {
                opacity: 120,
                ..filled(radial(50, BLUE))
            },
        ],
    );
    let pattern = |rgba| Fill::Pattern {
        rows: [0xf0, 0xf0, 0xcc, 0xcc, 0x0f, 0x0f, 0x33, 0x33],
        foreground: rgba,
        background: [255, 255, 255, 60],
        unit_emu: 2 * PX as u64,
    };
    deck.pair(
        "pattern",
        [[70, 10, 40, 30], [180, 20, 40, 30]],
        &Shape::Rectangle,
        [filled(pattern(RED)), filled(pattern(BLUE))],
    );
    let flipped = DrawingStyle {
        flip_x: true,
        angle: 180 * DEGREE,
        stroke: border(2, BLUE),
        ..filled(linear(0, [0, 0, 0, 255], RED))
    };
    let clip = |size: i64| DrawingStyle {
        clip: match star(size) {
            Shape::Path(path) => Some(path),
            _ => None,
        },
        ..flipped.clone()
    };
    deck.add(0, "star", [10, 60, 50, 50], star(50), flipped.clone());
    deck.add(1, "star", [150, 80, 80, 80], star(80), flipped.clone());
    deck.add(0, "clip", [100, 90, 60, 60], Shape::Rectangle, clip(60));
    deck.add(1, "clip", [40, 20, 40, 40], Shape::Rectangle, clip(40));
    deck.add(0, "leaves", [60, 110, 40, 40], Shape::Ellipse, clip(40));
    let mut fonts = fonts();
    let deck = deck.finish();
    let mut stage = deck.stage(&mut fonts, view(), MorphMode::Object);
    assert_eq!(play(&mut stage, &mut fonts, view(), 400), []);
}

#[test]
fn text_travels_scales_turns_and_fades_from_cached_outlines() {
    let mut deck = Deck::new();
    let pages = [
        ([5, 5, 110, 60], "HAMO NEXT PAGE", 14),
        ([90, 50, 130, 90], "PAGE HAMO LAST", 22),
    ];
    for (side, (area, text, size)) in pages.into_iter().enumerate() {
        let style = DrawingStyle {
            angle: [0, 30 * DEGREE][side],
            opacity: [255, 160][side],
            stroke: border(2, RED),
            ..filled(Fill::Solid(
                [[240, 240, 200, 255], [200, 220, 255, 255]][side],
            ))
        };
        let id = deck.add(side, "text", area, Shape::TextBox(text.into()), style);
        let mut design = BoxDesign::default();
        design.properties.margins = [Some(0); 4];
        design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(size * 100);
        deck.model.set_box_design(id, design).unwrap();
    }
    let mut fonts = fonts();
    let deck = deck.finish();
    for mode in [MorphMode::Object, MorphMode::Word, MorphMode::Character] {
        let mut stage = deck.stage(&mut fonts, view(), mode);
        assert_eq!(stage.morph().pairs().len(), 1);
        assert_eq!(play(&mut stage, &mut fonts, view(), 700), [], "{mode:?}");
    }
}

#[test]
fn pictures_and_shadows_are_sampled_from_one_upload() {
    let mut deck = Deck::new();
    let shadow = |x: i64, blur: i64| DrawingStyle {
        shadow: Some(Shadow {
            offset_emu: [x * PX, 6 * PX],
            blur_emu: (blur * PX) as u64,
            rgba: [20, 20, 20, 200],
        }),
        angle: 15 * DEGREE,
        ..Default::default()
    };
    deck.pair(
        "photo",
        [[10, 10, 60, 40], [110, 60, 100, 70]],
        &photo(&bitmap()),
        [
            DrawingStyle::default(),
            DrawingStyle {
                angle: 40 * DEGREE,
                flip_y: true,
                ..Default::default()
            },
        ],
    );
    deck.pair(
        "shadow",
        [[20, 90, 40, 30], [150, 20, 60, 30]],
        &Shape::Ellipse,
        [4, 8].map(|n| DrawingStyle {
            flip_x: n == 8,
            fill: Some(Fill::Solid(BLUE)),
            ..shadow(n, n)
        }),
    );
    let mut fonts = fonts();
    let deck = deck.finish();
    let mut stage = deck.stage(&mut fonts, view(), MorphMode::Object);
    assert_eq!(play(&mut stage, &mut fonts, view(), 400), []);
    let mut uploads = std::collections::BTreeSet::new();
    for t in [0.2, 0.3, 0.7] {
        for layer in stage.moment(&mut fonts, t).unwrap().layers() {
            let Source::Plate(plate, _) = &layer.source else {
                panic!("a finished page was painted")
            };
            for mark in plate.marks() {
                if let eoc_render::Mark::Layer {
                    picture: Pixels::Image(image),
                    ..
                } = mark
                {
                    uploads.insert(Arc::as_ptr(image));
                }
            }
        }
    }
    assert_eq!(uploads.len(), 1);
}

#[test]
fn pieces_that_only_the_cpu_can_draw_are_named_with_their_object() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><circle cx="20" cy="20" r="18" fill="#ff0000"/></svg>"##;
    let small = [[10, 10, 40, 40], [100, 60, 80, 60]];
    let moved = [[10, 10, 40, 40], [100, 60, 40, 40]];
    let thin = DrawingStyle {
        stroke: Some(Stroke {
            width_emu: PX as u64 / 4,
            rgba: RED,
        }),
        ..filled(Fill::Solid(BLUE))
    };
    let soft = DrawingStyle {
        shadow: Some(Shadow {
            offset_emu: [PX; 2],
            blur_emu: 140 * PX as u64,
            rgba: [0, 0, 0, 255],
        }),
        ..filled(Fill::Solid(BLUE))
    };
    let cases = [
        (Shape::Rectangle, thin, Slow::ThinBorder),
        (photo(svg), DrawingStyle::default(), Slow::VectorPicture),
        (Shape::Ellipse, soft, Slow::WideShadow),
    ];
    let mut fonts = fonts();
    for (shape, style, reason) in cases {
        for (areas, repaints) in [(small, true), (moved, false)] {
            let mut deck = Deck::new();
            let styles = [style.clone(), style.clone()];
            let [first, _] = deck.pair("one", areas, &shape, styles);
            let mut stage = deck.finish().stage(&mut fonts, view(), MorphMode::Object);
            let found = play(&mut stage, &mut fonts, view(), 400);
            let expected = Repaint {
                object: Some(first),
                reason,
            };
            assert_eq!(found, if repaints { vec![expected] } else { vec![] });
        }
    }
}

#[test]
fn a_zoomed_morph_draws_only_what_the_screen_shows() {
    let mut deck = Deck::new();
    deck.pair(
        "wide",
        [[0, 0, 240, 160], [40, 20, 200, 140]],
        &Shape::Ellipse,
        [RED, BLUE].map(|rgba| DrawingStyle {
            angle: 10 * DEGREE,
            stroke: border(4, [0, 0, 0, 255]),
            ..filled(Fill::Solid(rgba))
        }),
    );
    let view = Viewport::new(200, 150, 24., 1.)
        .unwrap()
        .with_scroll(eoc_render::Point {
            x: 60. * PX as f64,
            y: 20. * PX as f64,
        })
        .unwrap();
    let mut fonts = fonts();
    let deck = deck.finish();
    let mut stage = deck.stage(&mut fonts, view, MorphMode::Object);
    play(&mut stage, &mut fonts, view, 200);
    for layer in stage.moment(&mut fonts, 0.5).unwrap().layers() {
        let Source::Plate(plate, _) = &layer.source else {
            panic!("a finished page was painted")
        };
        assert!(plate.size().iter().all(|n| *n < 300), "{:?}", plate.size());
    }
}

#[cfg(feature = "gpu")]
#[test]
fn a_running_morph_uploads_places_and_survives_losing_the_device() {
    use eoc_render::PixelFormat;
    use eoc_render::gpu::{Delivery, Gpu, Limits, Options};
    use staged::device;

    let mut deck = Deck::new();
    let areas = [[10, 10, 80, 60], [120, 70, 110, 80]];
    let turned = DrawingStyle {
        angle: 50 * DEGREE,
        ..Default::default()
    };
    deck.pair(
        "photo",
        areas,
        &photo(&bitmap()),
        [DrawingStyle::default(), turned],
    );
    let text = Shape::TextBox("HAMO PAGE".into());
    deck.pair(
        "text",
        [[0, 90, 90, 40], [120, 5, 100, 40]],
        &text,
        Default::default(),
    );
    let mut fonts = fonts();
    let deck = deck.finish();
    for gpu in device::gpus() {
        let options = Options {
            backends: gpu.info().backend.into(),
            ..Options::default()
        };
        let own = Gpu::open(&options).unwrap();
        let mut presenter = device::presenter(&own, PixelFormat::Rgba8, Limits::default());
        let mut stage = deck.stage(&mut fonts, view(), MorphMode::Word);
        for step in 0..20 {
            let moment = stage.moment(&mut fonts, f64::from(step) / 20.).unwrap();
            let scene = staged::scene(&stage, view(), &moment);
            presenter.request(scene).unwrap();
            let Delivery::Frame(frame) = device::next(&mut presenter) else {
                panic!("{:?}", presenter.status());
            };
            println!(
                "{step}: {} bytes, {} quads",
                frame.uploaded_bytes, frame.quads
            );
            assert!(frame.quads > 0);
            assert!(step == 0 || frame.uploaded_bytes < 8192);
        }
        own.device().destroy();
        let moment = stage.moment(&mut fonts, 1.).unwrap();
        let scene = staged::scene(&stage, view(), &moment);
        presenter.request(scene).unwrap();
        let Delivery::Tiles(frame) = device::next(&mut presenter) else {
            panic!("{:?}", presenter.status());
        };
        let pixels = frame
            .compose(|id| frame.changed.iter().find(|tile| tile.id == id))
            .unwrap();
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] == 255)
        );
    }
}
