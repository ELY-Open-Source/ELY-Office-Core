use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroU64};

use eoc_model::{
    AnimationBuild, AnimationEffect, AnimationStart, BoxDesign, CellRange, CellValue, Chart,
    ChartKind, Crop, Document, Drawing, DrawingStyle, EMU_PER_LOGICAL_PX as PX, Fill, Glow, Model,
    MorphMode, Object, ObjectId, PageDesign, Picture, Segment, Series, Shadow, Shape,
    SlideAnimation, SlideId, SlideLayer, SlideObjectSettings, SlidePaint, SlideRect, SlideSize,
    SlideTransition, Snapshot, Stroke, Table, TransitionEffect, VectorPath,
};
use eoc_render::{DeviceRect, DisplayList, Draw, ImagePage, Layout, Viewport, picture_data};
use eoc_show::morph::{Error, Issue, Morph, Reason};
use eoc_show::preview::{Layer, compose};
use eoc_show::timeline::{Frame, Timeline};
use eoc_show::transition::{PreviewError, preview};
use eoc_text::Fonts;

const W: u32 = 120;
const H: u32 = 60;
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const CLEAR: [u8; 4] = [0; 4];
type Images = BTreeMap<ObjectId, ImagePage>;

fn deck() -> (Model, [SlideId; 2]) {
    let mut model = Model::default();
    let pages = [model.begin_slide().unwrap(), model.begin_slide().unwrap()];
    model
        .set_slide_size(SlideSize {
            width_emu: u64::from(W) * PX as u64,
            height_emu: u64::from(H) * PX as u64,
        })
        .unwrap();
    (model, pages)
}

fn rect([x, y, w, h]: [i64; 4]) -> SlideRect {
    SlideRect {
        left_emu: x * PX,
        top_emu: y * PX,
        width_emu: (w * PX) as u64,
        height_emu: (h * PX) as u64,
    }
}

fn add(model: &mut Model, page: SlideId, area: [i64; 4], shape: Shape, name: &str) -> ObjectId {
    let area = rect(area);
    let id = model
        .insert_on_slide(
            page,
            Drawing {
                left_emu: area.left_emu,
                top_emu: area.top_emu,
                width_emu: area.width_emu,
                height_emu: area.height_emu,
                shape,
            },
        )
        .unwrap();
    model
        .set_slide_object_settings(
            id,
            SlideObjectSettings {
                name: name.into(),
                ..Default::default()
            },
        )
        .unwrap();
    id
}

fn paint(model: &mut Model, id: ObjectId, rgba: [u8; 4]) {
    let style = DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        ..Default::default()
    };
    model.set_drawing_style(id, style).unwrap();
}

fn solid(
    model: &mut Model,
    page: SlideId,
    area: [i64; 4],
    shape: Shape,
    name: &str,
    rgba: [u8; 4],
) -> ObjectId {
    let id = add(model, page, area, shape, name);
    paint(model, id, rgba);
    id
}

fn snap(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice();
    fonts.add_embedded(data.into()).unwrap();
    fonts
}

fn view() -> Viewport {
    Viewport::new(W, H, 1., 1.).unwrap()
}

fn plan(snapshot: &Snapshot, fonts: &mut Fonts, pages: [SlideId; 2], mode: MorphMode) -> Morph {
    let [from, to] = pages.map(|id| Timeline::new(snapshot, id).unwrap().sample(0).unwrap());
    Morph::new(snapshot, fonts, &from, &to, mode).unwrap()
}

fn sample(morph: &Morph, fonts: &mut Fonts, t: f64) -> Vec<u8> {
    morph.frame(fonts, view(), t, &Images::new()).unwrap()
}

/// The same page through the ordinary document renderer.
fn page(snapshot: &Snapshot, fonts: &mut Fonts, slide: SlideId) -> Vec<u8> {
    let model = snapshot.model();
    let draws: Vec<_> = model
        .slide_layers(slide)
        .unwrap()
        .into_iter()
        .filter(|l| l.parent.is_none())
        .map(|l| Draw::Drawing {
            id: l.id,
            angle: 0,
            rgba: [0, 0, 0, 255],
        })
        .collect();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(u64::from(W) * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(u64::from(H) * PX as u64).unwrap(),
    };
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };
    DisplayList::with_fonts(snapshot, 0, layout, view(), &draws, fonts)
        .unwrap()
        .paint(area, usize::MAX)
        .unwrap()
        .pixels()
        .to_vec()
}

fn at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    pixels.as_chunks::<4>().0[(y * W + x) as usize]
}

#[track_caller]
fn near(a: &[u8], b: &[u8], tolerance: u8) {
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert!(
            x.abs_diff(*y) <= tolerance,
            "x={} y={} channel={} {x} {y}",
            i / 4 % W as usize,
            i / 4 / W as usize,
            i % 4
        );
    }
}

fn ink(pixels: &[u8]) -> usize {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 127)
        .count()
}

fn textbox(model: &mut Model, page: SlideId, area: [i64; 4], text: &str, pt: u32) -> ObjectId {
    let id = add(model, page, area, Shape::TextBox(text.into()), "!!text");
    let mut design = BoxDesign::default();
    design.properties.margins = [Some(0); 4];
    design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(pt * 100);
    model.set_box_design(id, design).unwrap();
    id
}

#[test]
fn a_named_object_moves_grows_and_recolours_between_two_exact_end_frames() {
    let (mut model, pages) = deck();
    let a = solid(
        &mut model,
        pages[0],
        [0, 0, 20, 20],
        Shape::Rectangle,
        "!!box",
        RED,
    );
    let b = solid(
        &mut model,
        pages[1],
        [80, 20, 40, 40],
        Shape::Rectangle,
        "!!box",
        BLUE,
    );
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    assert_eq!(morph.pairs(), [(a, b)]);
    assert!(morph.issues().is_empty());
    for (t, slide) in [(0., pages[0]), (1., pages[1])] {
        let direct = page(&snapshot, &mut fonts, slide);
        near(&sample(&morph, &mut fonts, t), &direct, 0);
    }
    let half = sample(&morph, &mut fonts, 0.5);
    assert_eq!(at(&half, 40, 10), [128, 0, 128, 255]);
    assert_eq!(at(&half, 69, 39), [128, 0, 128, 255]);
    assert_eq!(at(&half, 39, 10), CLEAR);
    assert_eq!(at(&half, 70, 39), CLEAR);
    assert_eq!(ink(&half), 900);
}

#[test]
fn playing_from_the_second_slide_to_the_first_shows_the_same_frames_in_reverse() {
    let (mut model, pages) = deck();
    let a = solid(
        &mut model,
        pages[0],
        [4, 4, 20, 20],
        Shape::Rectangle,
        "!!a",
        RED,
    );
    let b = solid(
        &mut model,
        pages[1],
        [80, 20, 30, 10],
        Shape::Ellipse,
        "!!a",
        BLUE,
    );
    solid(
        &mut model,
        pages[0],
        [50, 0, 10, 10],
        Shape::Rectangle,
        "",
        GREEN,
    );
    for (id, angle) in [(a, 350 * 60_000), (b, 10 * 60_000)] {
        let mut style = model.drawing_style(id).unwrap().unwrap().clone();
        style.angle = angle;
        model.set_drawing_style(id, style).unwrap();
    }
    let snapshot = snap(model);
    let mut fonts = fonts();
    let forward = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    let back = plan(
        &snapshot,
        &mut fonts,
        [pages[1], pages[0]],
        MorphMode::Object,
    );
    assert!(forward.issues().is_empty());
    for t in [0., 0.25, 0.5, 0.75, 1.] {
        let first = sample(&forward, &mut fonts, t);
        assert_eq!(first, sample(&forward, &mut fonts, t));
        near(&first, &sample(&back, &mut fonts, 1. - t), 2);
    }
    // The short way from 350 to 10 degrees passes the upright position.
    let half = sample(&forward, &mut fonts, 0.5);
    assert_eq!(at(&half, 54, 19), [128, 0, 128, 255]);
}

#[test]
fn duplicate_missing_and_mismatched_names_fade_without_swapping_other_objects() {
    let (mut model, pages) = deck();
    let twins = [0, 20].map(|x| {
        solid(
            &mut model,
            pages[0],
            [x, 0, 10, 10],
            Shape::Rectangle,
            "!!twin",
            RED,
        )
    });
    let twin = solid(
        &mut model,
        pages[1],
        [100, 40, 10, 10],
        Shape::Rectangle,
        "!!twin",
        RED,
    );
    let lost = solid(
        &mut model,
        pages[0],
        [40, 0, 10, 10],
        Shape::Rectangle,
        "!!lost",
        GREEN,
    );
    let plain = solid(
        &mut model,
        pages[1],
        [60, 0, 10, 10],
        Shape::Rectangle,
        "lost",
        GREEN,
    );
    let line = solid(
        &mut model,
        pages[0],
        [0, 40, 10, 10],
        Shape::Rectangle,
        "!!type",
        BLUE,
    );
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#0000ff"/></svg>"##;
    let picture = Shape::Picture(Picture {
        data: picture_data(svg.as_slice().into()).unwrap(),
        crop: Crop::default(),
        alt_text: String::new(),
    });
    let image = add(&mut model, pages[1], [0, 40, 10, 10], picture, "!!type");
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    assert!(morph.pairs().is_empty());
    let issue = |object, reason| Issue {
        object,
        other: None,
        reason,
    };
    for expected in [
        issue(twins[0], Reason::DuplicateName),
        issue(twins[1], Reason::DuplicateName),
        issue(twin, Reason::DuplicateName),
        issue(lost, Reason::MissingTarget),
        issue(line, Reason::TypeMismatch),
        issue(image, Reason::TypeMismatch),
    ] {
        assert!(morph.issues().contains(&expected), "{expected:?}");
    }
    assert!(morph.issues().iter().all(|i| i.object != plain));
    let quarter = sample(&morph, &mut fonts, 0.25);
    assert_eq!(at(&quarter, 5, 5), [191, 0, 0, 191]);
    assert_eq!(at(&quarter, 25, 5), [191, 0, 0, 191]);
    assert_eq!(at(&quarter, 105, 45), [64, 0, 0, 64]);
    assert_eq!(at(&quarter, 45, 5), [0, 191, 0, 191]);
    assert_eq!(at(&quarter, 65, 5), [0, 64, 0, 64]);
    assert_eq!(at(&quarter, 55, 5), CLEAR);
}

#[test]
fn a_duplicated_slide_matches_its_copies_and_two_copies_of_one_object_stay_apart() {
    let mut model = Model::default();
    let first = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: u64::from(W) * PX as u64,
            height_emu: u64::from(H) * PX as u64,
        })
        .unwrap();
    let one = solid(&mut model, first, [0, 0, 10, 10], Shape::Rectangle, "", RED);
    let two = solid(
        &mut model,
        first,
        [0, 20, 10, 10],
        Shape::Rectangle,
        "",
        RED,
    );
    let doc = Document::new(model).unwrap();
    let start = doc.snapshot().unwrap();
    let mut second = first;
    let copied = doc
        .edit(start.version(), |tx| {
            second = tx.duplicate_slide(first)?;
            tx.set_slide_transition(
                second,
                SlideTransition {
                    effect: TransitionEffect::Morph(MorphMode::Object),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    let copy_of = |snapshot: &Snapshot, id| {
        let model = snapshot.model();
        let page = model.page_objects().unwrap().remove(&second).unwrap();
        page.into_iter()
            .find(|&o| model.copy_source(o) == Some(id))
            .unwrap()
    };
    let (a, b) = (copy_of(&copied, one), copy_of(&copied, two));
    let mut fonts = fonts();
    let morph = plan(&copied, &mut fonts, [first, second], MorphMode::Object);
    assert_eq!(morph.pairs(), [(one, a), (two, b)]);
    let crowded = doc
        .edit(copied.version(), |tx| tx.duplicate(a).map(|_| ()))
        .unwrap();
    let morph = plan(&crowded, &mut fonts, [first, second], MorphMode::Object);
    assert_eq!(morph.pairs(), [(two, b)]);
    let unclear: Vec<_> = morph.issues().iter().map(|i| i.reason).collect();
    assert_eq!(unclear, [Reason::AmbiguousCopy; 3]);
}

#[test]
fn crop_flip_opacity_outline_and_shadow_are_interpolated() {
    let (mut model, pages) = deck();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="20" height="40" fill="#ff0000"/><rect x="20" width="20" height="40" fill="#0000ff"/></svg>"##;
    let data = picture_data(svg.as_slice().into()).unwrap();
    let ids = [Crop::default(), Crop::new(50_000, 0, 0, 0).unwrap()]
        .into_iter()
        .zip(pages)
        .map(|(crop, slide)| {
            let shape = Shape::Picture(Picture {
                data: data.clone(),
                crop,
                alt_text: String::new(),
            });
            add(&mut model, slide, [0, 0, 40, 40], shape, "photo")
        })
        .collect::<Vec<_>>();
    let left = solid(
        &mut model,
        pages[0],
        [60, 10, 40, 20],
        Shape::Rectangle,
        "!!f",
        RED,
    );
    let right = solid(
        &mut model,
        pages[1],
        [60, 10, 40, 20],
        Shape::Rectangle,
        "!!f",
        RED,
    );
    let style = DrawingStyle {
        fill: Some(Fill::Solid(RED)),
        opacity: 1,
        flip_x: true,
        stroke: Some(Stroke {
            width_emu: 4 * PX as u64,
            rgba: BLUE,
        }),
        shadow: Some(Shadow {
            offset_emu: [0, 20 * PX],
            blur_emu: 0,
            rgba: GREEN,
            ..Shadow::default()
        }),
        ..Default::default()
    };
    model.set_drawing_style(right, style).unwrap();
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    assert_eq!(morph.pairs().len(), 2);
    assert!(morph.pairs().contains(&(ids[0], ids[1])));
    assert!(morph.pairs().contains(&(left, right)));
    assert!(morph.issues().is_empty());
    // At half time a quarter is cropped, so the colour edge sits a third into the picture.
    let half = sample(&morph, &mut fonts, 0.5);
    assert_eq!(at(&half, 10, 20), RED);
    assert_eq!(at(&half, 17, 20), BLUE);
    // The mirrored object passes through zero width.
    assert_eq!(at(&half, 80, 20), CLEAR);
    let quarter = sample(&morph, &mut fonts, 0.25);
    // The outline fades in at its full width of four pixels, centered on the edge at 70.
    assert_eq!(at(&quarter, 67, 20), CLEAR);
    for x in [68, 69] {
        let [r, g, b, alpha] = at(&quarter, x, 20);
        assert_eq!([r, g, b], [0, 0, alpha]);
        assert!((47..=49).contains(&alpha));
    }
    let [r, _, _, alpha] = at(&quarter, 80, 20);
    assert_eq!(r, alpha);
    assert!((190..=193).contains(&alpha));
    let shadow = at(&quarter, 80, 33);
    assert!(shadow[1] > 0 && shadow[0] == 0);
    for (t, slide) in [(0., pages[0]), (1., pages[1])] {
        let direct = page(&snapshot, &mut fonts, slide);
        near(&sample(&morph, &mut fonts, t), &direct, 1);
    }
}

#[test]
fn paths_blend_their_outlines_and_different_hole_counts_are_reported() {
    let ring = |points: &[[i64; 2]]| {
        let mut segments = vec![Segment::Move(points[0].map(|v| v * PX))];
        segments.extend(points[1..].iter().map(|p| Segment::Line(p.map(|v| v * PX))));
        segments.push(Segment::Close);
        segments
    };
    let outer = [[0, 0], [40, 0], [40, 40], [0, 40]];
    let mut holed = ring(&outer);
    holed.extend(ring(&[[10, 10], [10, 30], [30, 30], [30, 10]]));
    let path = |segments| {
        Shape::Path(VectorPath {
            segments,
            even_odd: false,
        })
    };
    let (mut model, pages) = deck();
    let diamond = path(ring(&[[20, 0], [40, 20], [20, 40], [0, 20]]));
    solid(&mut model, pages[0], [0, 0, 40, 40], diamond, "!!a", RED);
    solid(
        &mut model,
        pages[1],
        [0, 0, 40, 40],
        Shape::Rectangle,
        "!!a",
        RED,
    );
    let a = solid(
        &mut model,
        pages[0],
        [60, 0, 40, 40],
        path(holed),
        "!!b",
        RED,
    );
    let b = solid(
        &mut model,
        pages[1],
        [60, 0, 40, 40],
        Shape::Ellipse,
        "!!b",
        BLUE,
    );
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    assert_eq!(
        morph.issues(),
        [Issue {
            object: a,
            other: Some(b),
            reason: Reason::Outline
        }]
    );
    let area = |t, fonts: &mut Fonts| {
        let pixels = sample(&morph, fonts, t);
        (0..40 * 40)
            .filter(|i| at(&pixels, i % 40, i / 40)[3] > 127)
            .count()
    };
    let sizes = [0., 0.5, 1.].map(|t| area(t, &mut fonts));
    assert!((780..=840).contains(&sizes[0]), "{sizes:?}");
    assert!(sizes[0] < sizes[1] && sizes[1] < sizes[2], "{sizes:?}");
    assert_eq!(sizes[2], 1600);
    let half = sample(&morph, &mut fonts, 0.5);
    assert_eq!(at(&half, 80, 20), [0, 0, 128, 128]);
    assert_eq!(at(&half, 80, 5), [128, 0, 128, 255]);
}

#[test]
fn words_and_characters_travel_to_new_places_and_object_mode_reports_changed_text() {
    let (mut model, pages) = deck();
    let a = textbox(&mut model, pages[0], [0, 0, 120, 20], "HH MM", 12);
    let b = textbox(&mut model, pages[1], [0, 30, 120, 20], "MM HH", 12);
    let snapshot = snap(model);
    let mut fonts = fonts();
    let ends = pages.map(|slide| page(&snapshot, &mut fonts, slide));
    assert!(ink(&ends[0]) > 40);
    let mut halves = Vec::new();
    for mode in [MorphMode::Object, MorphMode::Word, MorphMode::Character] {
        let morph = plan(&snapshot, &mut fonts, pages, mode);
        assert_eq!(morph.pairs(), [(a, b)]);
        let changed = Issue {
            object: a,
            other: Some(b),
            reason: Reason::TextContent,
        };
        let expected: &[Issue] = if mode == MorphMode::Object {
            &[changed]
        } else {
            &[]
        };
        assert_eq!(morph.issues(), expected);
        for (t, end) in [(0., &ends[0]), (1., &ends[1])] {
            near(&sample(&morph, &mut fonts, t), end, 2);
        }
        halves.push(sample(&morph, &mut fonts, 0.5));
    }
    // Travelling glyphs stay opaque, exchanged ones are half transparent where they do not overlap.
    let solid = |pixels: &[u8]| {
        let pixels = pixels.as_chunks::<4>().0;
        pixels.iter().filter(|p| p[3] > 230).count()
    };
    assert!(solid(&halves[0]) < solid(&halves[1]));
    assert!(solid(&halves[0]) < solid(&halves[2]));
    let rows = |pixels: &[u8]| {
        (0..H)
            .filter(|&y| (0..W).any(|x| at(pixels, x, y)[3] > 0))
            .collect::<Vec<_>>()
    };
    let start = rows(&ends[0]);
    let middle = rows(&halves[1]);
    assert!(middle[0].abs_diff(start[0] + 15) <= 1);
}

#[test]
fn unmatched_words_fade_and_growing_text_scales_its_glyphs() {
    let (mut model, pages) = deck();
    textbox(&mut model, pages[0], [0, 0, 120, 50], "HH", 10);
    textbox(&mut model, pages[1], [0, 0, 120, 50], "HH MM", 20);
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Word);
    assert!(morph.issues().is_empty());
    let width = |pixels: &[u8], limit: u8| {
        (0..W)
            .filter(|&x| (0..H).any(|y| at(pixels, x, y)[3] > limit))
            .max()
            .unwrap_or_default()
    };
    let start = sample(&morph, &mut fonts, 0.);
    let half = sample(&morph, &mut fonts, 0.5);
    let small = width(&start, 200);
    assert!(small > 5);
    // Half way to twice the size, with the entering word visible but translucent.
    assert!((2 * width(&half, 200)).abs_diff(3 * small) <= 5);
    assert!(width(&half, 40) > width(&half, 200) + 5);
    near(&start, &page(&snapshot, &mut fonts, pages[0]), 2);
    let end = sample(&morph, &mut fonts, 1.);
    near(&end, &page(&snapshot, &mut fonts, pages[1]), 2);
}

#[test]
fn stacking_follows_both_slides_and_grouped_members_match_across_ungrouping() {
    let (mut model, pages) = deck();
    for (page, order) in pages.into_iter().zip([[RED, BLUE], [BLUE, RED]]) {
        for rgba in order {
            let name = if rgba == RED { "!!red" } else { "!!blue" };
            solid(
                &mut model,
                page,
                [0, 0, 20, 20],
                Shape::Rectangle,
                name,
                rgba,
            );
        }
    }
    let old = solid(
        &mut model,
        pages[0],
        [40, 0, 10, 10],
        Shape::Rectangle,
        "!!in",
        GREEN,
    );
    let new = solid(
        &mut model,
        pages[1],
        [80, 0, 10, 10],
        Shape::Rectangle,
        "!!in",
        GREEN,
    );
    let mate = solid(
        &mut model,
        pages[1],
        [100, 20, 10, 10],
        Shape::Ellipse,
        "x",
        GREEN,
    );
    let doc = Document::new(model).unwrap();
    let start = doc.snapshot().unwrap();
    let grouped = doc
        .edit(start.version(), |tx| {
            let members = tx.model().select_objects(pages[1], &[new, mate])?;
            tx.group_objects(&members).map(|_| ())
        })
        .unwrap();
    let mut fonts = fonts();
    let morph = plan(&grouped, &mut fonts, pages, MorphMode::Object);
    assert!(morph.pairs().contains(&(old, new)));
    for (t, top) in [(0., BLUE), (0.4, BLUE), (0.6, RED), (1., RED)] {
        assert_eq!(at(&sample(&morph, &mut fonts, t), 10, 10), top);
    }
    assert_eq!(at(&sample(&morph, &mut fonts, 0.5), 65, 5), GREEN);
}

#[test]
fn charts_cross_fade_in_place_and_tables_need_a_finished_image() {
    let (mut model, pages) = deck();
    let mut data = Table::new(3, 1).unwrap();
    for (row, n) in [2., 6., 4.].into_iter().enumerate() {
        data.set_value(row as u32, 0, CellValue::Number(n)).unwrap();
    }
    let source = model.insert(Object::Table(data)).unwrap();
    let values = CellRange {
        table: source,
        first_row: 0,
        first_column: 0,
        row_count: 3,
        column_count: 1,
    };
    let chart = Object::Chart(Chart::new(
        String::new(),
        vec![Series::new(String::new(), ChartKind::Column, values)],
    ));
    let plot = model
        .insert_slide_structure(pages[1], rect([0, 0, 60, 60]), chart)
        .unwrap();
    let grid = model
        .insert_slide_structure(
            pages[1],
            rect([80, 0, 20, 20]),
            Object::Table(Table::new(1, 1).unwrap()),
        )
        .unwrap();
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    assert_eq!(morph.tables(), [grid]);
    assert_eq!(
        morph.frame(&mut fonts, view(), 0.5, &Images::new()),
        Err(Error::MissingImage(grid))
    );
    let image = |bytes: usize| ImagePage {
        width: 2,
        height: 1,
        rgba: [RED, BLUE].as_flattened()[..bytes].to_vec(),
    };
    assert_eq!(
        morph.frame(&mut fonts, view(), 0.5, &Images::from([(grid, image(4))])),
        Err(Error::InvalidImage(grid))
    );
    let images = Images::from([(grid, image(8))]);
    let half = morph.frame(&mut fonts, view(), 0.5, &images).unwrap();
    assert_eq!(at(&half, 85, 10), [128, 0, 0, 128]);
    assert_eq!(at(&half, 95, 10), [0, 0, 128, 128]);
    assert_eq!(at(&half, 1, 1)[3], 128);
    assert_eq!(at(&half, 61, 1), CLEAR);
    assert!(morph.pairs().iter().all(|p| p.1 != plot));
}

#[test]
fn backgrounds_blend_and_text_shadows_cross_fade_as_finished_objects() {
    let (mut model, pages) = deck();
    let shadow = DrawingStyle {
        shadow: Some(Shadow {
            offset_emu: [0, 20 * PX],
            blur_emu: 0,
            rgba: GREEN,
            ..Shadow::default()
        }),
        ..Default::default()
    };
    let ids = [0, 40].map(|x| {
        let slide = pages[usize::from(x > 0)];
        let id = textbox(&mut model, slide, [x, 0, 60, 20], "HH", 12);
        model.set_drawing_style(id, shadow.clone()).unwrap();
        id
    });
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Word);
    assert_eq!(morph.pairs(), [(ids[0], ids[1])]);
    for id in ids {
        assert!(morph.issues().contains(&Issue {
            object: id,
            other: None,
            reason: Reason::TextEffect
        }));
    }
    let ends = pages.map(|slide| page(&snapshot, &mut fonts, slide));
    assert!(ends[0].as_chunks::<4>().0.iter().any(|p| p[1] > 200));
    for (t, end) in [(0., &ends[0]), (1., &ends[1])] {
        near(&sample(&morph, &mut fonts, t), end, 1);
    }

    let (mut model, pages) = deck();
    for (slide, rgba) in pages.into_iter().zip([RED, BLUE]) {
        let design = PageDesign {
            layer: SlideLayer {
                background: Some(SlidePaint::Fill(Fill::Solid(rgba))),
                ..Default::default()
            },
            ..Default::default()
        };
        model.set_page_design(slide, design).unwrap();
    }
    solid(
        &mut model,
        pages[1],
        [0, 0, 10, 10],
        Shape::Rectangle,
        "",
        GREEN,
    );
    let snapshot = snap(model);
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    let half = sample(&morph, &mut fonts, 0.5);
    assert_eq!(at(&half, 60, 30), [128, 0, 128, 255]);
    assert_eq!(at(&half, 119, 59), [128, 0, 128, 255]);
    let [r, g, b, a] = at(&half, 5, 5);
    assert_eq!((g, a), (128, 255));
    assert!(r.abs_diff(64) <= 1 && b.abs_diff(64) <= 1);
}

#[test]
fn objects_awaiting_their_entrance_do_not_flash_during_the_morph() {
    let (mut model, pages) = deck();
    solid(
        &mut model,
        pages[0],
        [0, 0, 20, 20],
        Shape::Rectangle,
        "!!a",
        RED,
    );
    let id = solid(
        &mut model,
        pages[1],
        [40, 0, 20, 20],
        Shape::Rectangle,
        "!!a",
        RED,
    );
    let entrance = SlideAnimation::new(id, AnimationEffect::Appear);
    model
        .set_slide_animations(pages[1], vec![entrance])
        .unwrap();
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    assert!(morph.pairs().is_empty());
    let half = sample(&morph, &mut fonts, 0.5);
    assert_eq!(at(&half, 10, 10), [128, 0, 0, 128]);
    assert_eq!(at(&half, 30, 10), CLEAR);
    assert_eq!(ink(&sample(&morph, &mut fonts, 1.)), 0);
}

#[test]
fn stale_frames_bad_progress_and_cancellation_return_no_pixels() {
    let (mut model, pages) = deck();
    solid(
        &mut model,
        pages[0],
        [0, 0, 20, 20],
        Shape::Rectangle,
        "!!a",
        RED,
    );
    let doc = Document::new(model).unwrap();
    let snapshot = doc.snapshot().unwrap();
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    for bad in [-0.1, 1.1, f64::NAN] {
        assert_eq!(
            morph.frame(&mut fonts, view(), bad, &Images::new()),
            Err(Error::InvalidProgress)
        );
    }
    for stop in 1..=3 {
        let mut polls = 0;
        let result = morph.frame_until(&mut fonts, view(), 0.5, &Images::new(), &mut || {
            polls += 1;
            polls == stop
        });
        assert_eq!(result, Err(Error::Cancelled));
    }
    let next = doc
        .edit(snapshot.version(), |tx| tx.set_slide_hidden(pages[1], true))
        .unwrap();
    let [from, to] = pages.map(|id| Timeline::new(&snapshot, id).unwrap().sample(0).unwrap());
    assert_eq!(
        Morph::new(&next, &mut fonts, &from, &to, MorphMode::Object).err(),
        Some(Error::IncompatibleFrames)
    );
    assert_eq!(morph.version(), snapshot.version());
    let layout = Layout {
        content_width_emu: NonZeroU64::new(1).unwrap(),
        content_height_emu: NonZeroU64::new(1).unwrap(),
    };
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };
    let tile = DisplayList::new(&snapshot, 0, layout, view(), &[])
        .unwrap()
        .paint(area, usize::MAX)
        .unwrap();
    let transition = SlideTransition {
        effect: TransitionEffect::Morph(MorphMode::Object),
        ..Default::default()
    };
    assert_eq!(
        preview(&transition, &tile, &tile, 0),
        Err(PreviewError::NeedsObjects)
    );
}

/// One object through the ordinary slide show, painted part by part.
fn shown(snapshot: &Snapshot, fonts: &mut Fonts, frame: &Frame, id: ObjectId) -> Vec<u8> {
    let model = snapshot.model();
    let bounds = resting(model, id);
    let size = |n: u32| NonZeroU64::new(u64::from(n) * PX as u64).unwrap();
    let layout = Layout {
        content_width_emu: size(W),
        content_height_emu: size(H),
    };
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };
    let tiles: Vec<_> = frame
        .steps
        .parts(id)
        .map(|part| {
            let draw = Draw::Part {
                id,
                part,
                angle: 0,
                rgba: [0, 0, 0, 255],
            };
            let list =
                DisplayList::with_fonts(snapshot, 0, layout, view(), &[draw], fonts).unwrap();
            (part, list.paint(area, usize::MAX).unwrap())
        })
        .collect();
    let layers: Vec<_> = tiles
        .iter()
        .map(|(part, tile)| Layer::Animated {
            tile,
            target: (id, *part),
            bounds,
        })
        .collect();
    compose(frame, &layers).unwrap()
}

fn auto(id: ObjectId, effect: AnimationEffect, build: AnimationBuild) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 100,
        build,
        ..SlideAnimation::new(id, effect)
    }
}

#[test]
fn a_morph_starts_from_the_parts_that_the_effects_left_visible() {
    use AnimationBuild::*;
    use AnimationEffect::*;
    let text = |build| move |id| vec![auto(id, Disappear, build)];
    type Effects = Box<dyn Fn(ObjectId) -> Vec<SlideAnimation>>;
    // The flag tells whether the finished object is needed instead of interpolation.
    let cases: [(Effects, bool, bool); 7] = [
        (Box::new(text(Paragraph(0))), false, true),
        (Box::new(text(TextRange { start: 3, end: 5 })), false, true),
        (Box::new(text(Background)), false, true),
        (Box::new(text(Whole)), false, false),
        // The smaller entrance shows its paragraph although the whole object has left.
        (
            Box::new(|id| {
                vec![
                    auto(id, Disappear, Whole),
                    SlideAnimation {
                        delay_ms: 200,
                        ..auto(id, Appear, Paragraph(1))
                    },
                ]
            }),
            false,
            true,
        ),
        (
            Box::new(|id| vec![auto(id, GrowShrink, Paragraph(1))]),
            true,
            true,
        ),
        (
            Box::new(|id| vec![auto(id, Path("M 0 0 L .1 .2 E".into()), Paragraph(0))]),
            true,
            true,
        ),
    ];
    for (index, (effects, finished, visible)) in cases.iter().enumerate() {
        let (mut model, pages) = deck();
        let a = textbox(&mut model, pages[0], [0, 0, 120, 50], "HH MM\nMM", 12);
        paint(&mut model, a, [200, 220, 240, 255]);
        let b = textbox(&mut model, pages[1], [0, 0, 120, 50], "HH MM\nMM", 12);
        paint(&mut model, b, [200, 220, 240, 255]);
        model.set_slide_animations(pages[0], effects(a)).unwrap();
        let snapshot = snap(model);
        let mut fonts = fonts();
        let from = Timeline::new(&snapshot, pages[0])
            .unwrap()
            .sample(1000)
            .unwrap();
        let to = Timeline::new(&snapshot, pages[1])
            .unwrap()
            .sample(0)
            .unwrap();
        let morph = Morph::new(&snapshot, &mut fonts, &from, &to, MorphMode::Word).unwrap();
        let partly = morph.issues().contains(&Issue {
            object: a,
            other: None,
            reason: Reason::Animation,
        });
        assert_eq!(partly, *finished, "case {index}");
        assert_eq!(!morph.pairs().is_empty(), *visible, "case {index}");
        let start = shown(&snapshot, &mut fonts, &from, a);
        assert_eq!(ink(&start) > 0, *visible, "case {index}");
        near(&sample(&morph, &mut fonts, 0.), &start, 3);
        let end = page(&snapshot, &mut fonts, pages[1]);
        near(&sample(&morph, &mut fonts, 1.), &end, 3);
    }
}

#[test]
fn a_partly_built_chart_keeps_its_visible_steps_in_a_morph() {
    let (mut model, pages) = deck();
    let mut data = Table::new(3, 2).unwrap();
    for row in 0..3 {
        for column in 0..2 {
            let value = CellValue::Number(f64::from(row + column + 1));
            data.set_value(row, column, value).unwrap();
        }
    }
    let source = model.insert(Object::Table(data)).unwrap();
    let series = [0, 1].map(|first_column| {
        let values = CellRange {
            table: source,
            first_row: 0,
            first_column,
            row_count: 3,
            column_count: 1,
        };
        Series::new(String::new(), ChartKind::Column, values)
    });
    let chart = Object::Chart(Chart::new(String::new(), series.into()));
    let plot = model
        .insert_slide_structure(pages[0], rect([0, 0, 60, 60]), chart)
        .unwrap();
    let hide = auto(plot, AnimationEffect::Disappear, AnimationBuild::Series(1));
    model.set_slide_animations(pages[0], vec![hide]).unwrap();
    let snapshot = snap(model);
    let mut fonts = fonts();
    let from = Timeline::new(&snapshot, pages[0])
        .unwrap()
        .sample(1000)
        .unwrap();
    let to = Timeline::new(&snapshot, pages[1])
        .unwrap()
        .sample(0)
        .unwrap();
    let morph = Morph::new(&snapshot, &mut fonts, &from, &to, MorphMode::Object).unwrap();
    assert!(morph.issues().contains(&Issue {
        object: plot,
        other: None,
        reason: Reason::Animation,
    }));
    let start = shown(&snapshot, &mut fonts, &from, plot);
    assert!(ink(&start) > 0);
    near(&sample(&morph, &mut fonts, 0.), &start, 2);
    assert_eq!(ink(&sample(&morph, &mut fonts, 1.)), 0);
}

fn resting(model: &Model, id: ObjectId) -> SlideRect {
    let geometry = model.slide_geometry(id).unwrap();
    geometry.visible_bounds.unwrap_or(geometry.bounds)
}

#[test]
fn objects_with_a_glow_cross_fade_as_finished_objects() {
    let (mut model, pages) = deck();
    let glow = Glow {
        radius_emu: 6 * PX as u64,
        rgba: GREEN,
    };
    let ids = [10, 40].map(|x| {
        let slide = pages[usize::from(x > 10)];
        let id = solid(
            &mut model,
            slide,
            [x, 10, 20, 20],
            Shape::Rectangle,
            "",
            RED,
        );
        let mut style = model.drawing_style(id).unwrap().unwrap().clone();
        style.effects.glow = Some(glow);
        model.set_drawing_style(id, style).unwrap();
        id
    });
    let snapshot = snap(model);
    let mut fonts = fonts();
    let morph = plan(&snapshot, &mut fonts, pages, MorphMode::Object);
    for object in ids {
        assert!(morph.issues().contains(&Issue {
            object,
            other: None,
            reason: Reason::Effect
        }));
    }
    let ends = pages.map(|slide| page(&snapshot, &mut fonts, slide));
    for (t, x, end) in [(0., 8, &ends[0]), (1., 38, &ends[1])] {
        let frame = sample(&morph, &mut fonts, t);
        near(&frame, end, 1);
        assert!(at(&frame, x, 20)[1] > 200);
    }
}
