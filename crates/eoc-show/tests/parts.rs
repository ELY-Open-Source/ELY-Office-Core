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
    Canvas, CpuTile, CpuTiles, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout,
    PixelFormat, TileFormat, Viewport,
};
use eoc_show::preview::{Element, Layer, compose, scene};
use eoc_show::session::{Audience, Command, Mode, Show, Stale, Start, Targets};
use eoc_show::timeline::{Action, Frame, Part, Timeline, Trigger};
use eoc_text::Fonts;

const W: u32 = 240;
const H: u32 = 120;
const INK: [u8; 4] = [10, 20, 200, 255];

/// Slides form no optional ligatures, so the font here calls its own ones required.
fn fonts() -> Fonts {
    let mut data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").to_vec();
    let tags: Vec<_> = (0..data.len() - 4)
        .filter(|&at| &data[at..at + 4] == b"liga")
        .collect();
    assert!(!tags.is_empty());
    for at in tags {
        data[at..at + 4].copy_from_slice(b"rlig");
    }
    let mut fonts = Fonts::default();
    fonts.add_embedded(data.into()).unwrap();
    fonts
}

fn view() -> Viewport {
    Viewport::new(W, H, 1., 1.).unwrap()
}

fn layout() -> Layout {
    Layout {
        content_width_emu: NonZeroU64::new(u64::from(W) * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(u64::from(H) * PX as u64).unwrap(),
    }
}

fn rect(width: u32, height: u32) -> SlideRect {
    SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: u64::from(width) * PX as u64,
        height_emu: u64::from(height) * PX as u64,
    }
}

fn page() -> (Model, SlideId) {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let size = rect(W, H);
    model
        .set_slide_size(SlideSize {
            width_emu: size.width_emu,
            height_emu: size.height_emu,
        })
        .unwrap();
    (model, slide)
}

fn textbox(text: &str) -> (Model, SlideId, ObjectId) {
    let (mut model, slide) = page();
    let size = rect(W, H);
    let id = model
        .insert_on_slide(
            slide,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: size.width_emu,
                height_emu: size.height_emu,
                shape: Shape::TextBox(text.into()),
            },
        )
        .unwrap();
    model
        .set_drawing_style(
            id,
            DrawingStyle {
                fill: Some(Fill::Solid([250, 240, 200, 255])),
                ..DrawingStyle::default()
            },
        )
        .unwrap();
    (model, slide, id)
}

fn step(id: ObjectId, build: AnimationBuild) -> SlideAnimation {
    SlideAnimation {
        build,
        duration_ms: 0,
        ..SlideAnimation::new(id, AnimationEffect::Appear)
    }
}

fn ink(snapshot: &Snapshot, id: ObjectId, part: Part, fonts: &mut Fonts) -> DisplayList {
    let draw = Draw::Part {
        id,
        part,
        angle: 0,
        rgba: INK,
    };
    DisplayList::with_fonts(snapshot, 0, layout(), view(), &[draw], fonts).unwrap()
}

fn tile(snapshot: &Snapshot, id: ObjectId, part: Part, fonts: &mut Fonts) -> CpuTile {
    painted(&ink(snapshot, id, part, fonts))
}

fn painted(list: &DisplayList) -> CpuTile {
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };
    list.paint(area, usize::MAX).unwrap()
}

struct Stage {
    snapshot: Snapshot,
    id: ObjectId,
    tiles: Vec<(Part, CpuTile)>,
    lists: Vec<Arc<DisplayList>>,
    whole: CpuTile,
    #[cfg(feature = "gpu")]
    screens: std::cell::RefCell<screens::Screens>,
}

impl Stage {
    fn new(snapshot: &Snapshot, timeline: &Timeline, id: ObjectId) -> Self {
        let mut fonts = fonts();
        let parts = timeline.parts(id);
        let lists: Vec<_> = parts
            .iter()
            .map(|&part| Arc::new(ink(snapshot, id, part, &mut fonts)))
            .collect();
        let tiles = parts
            .into_iter()
            .zip(&lists)
            .map(|(part, list)| (part, painted(list)))
            .collect();
        Self {
            lists,
            snapshot: snapshot.clone(),
            id,
            tiles,
            whole: tile(snapshot, id, Part::Object, &mut fonts),
            #[cfg(feature = "gpu")]
            screens: Default::default(),
        }
    }

    fn compose(&self, frame: &Frame) -> Vec<u8> {
        let model = self.snapshot.model();
        let bounds = resting(model, self.id);
        let layers = self
            .tiles
            .iter()
            .map(|(part, tile)| Layer::Animated {
                tile,
                target: (self.id, *part),
                bounds,
            })
            .collect::<Vec<_>>();
        let pixels = compose(frame, &layers).unwrap();
        let elements: Vec<_> = self
            .tiles
            .iter()
            .zip(&self.lists)
            .map(|((part, _), list)| Element::Animated {
                list: list.clone(),
                target: (self.id, *part),
                bounds,
            })
            .collect();
        let canvas = Canvas::from(self.lists[0].key());
        let scene = scene(frame, canvas, &elements).unwrap();
        let format = TileFormat {
            pixels: PixelFormat::Rgba8,
            row_alignment: 1,
        };
        let shown = CpuTiles::new(format, 1 << 22)
            .unwrap()
            .update(&scene)
            .unwrap();
        let same = shown.compose(|id| shown.changed.iter().find(|tile| tile.id == id));
        assert!(
            same.unwrap() == pixels,
            "a presenter would show another picture"
        );
        #[cfg(feature = "gpu")]
        self.screens.borrow_mut().check(&scene, &pixels);
        pixels
    }

    fn part(&self, part: Part) -> &[u8] {
        self.tiles
            .iter()
            .find(|(p, _)| *p == part)
            .unwrap()
            .1
            .pixels()
    }

    /// Pixels where the part has solid ink of its own.
    fn shows(&self, output: &[u8], part: Part) -> bool {
        let ink = self.part(part).as_chunks::<4>().0;
        let output = output.as_chunks::<4>().0;
        let solid = ink
            .iter()
            .zip(output)
            .filter(|(ink, _)| ink[3] == 255)
            .collect::<Vec<_>>();
        assert!(!solid.is_empty(), "{part:?} has no ink");
        let same = solid.iter().filter(|(ink, out)| ink == out).count();
        assert!(same == 0 || same == solid.len(), "{part:?} is partly shown");
        same != 0
    }
}

fn close(a: &[u8], b: &[u8]) {
    assert_eq!(a.len(), b.len());
    let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst <= 2, "pixels differ by {worst}");
}

fn visible(stage: &Stage, output: &[u8]) -> Vec<Part> {
    stage
        .tiles
        .iter()
        .map(|(part, _)| *part)
        .filter(|&part| part != Part::Background && stage.shows(output, part))
        .collect()
}

fn run(model: Model, slide: SlideId, id: ObjectId, times: &[u64]) -> Vec<Vec<Part>> {
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut preview = Timeline::new(&snapshot, slide).unwrap();
    let screens = Targets {
        audience: 1,
        presenter: Some(2),
    };
    let mut show = Show::new(&snapshot, Start::Beginning, Mode::Window, screens, 0).unwrap();
    let stage = Stage::new(&snapshot, &preview, id);
    let last = *times.last().unwrap();
    assert!(preview.trigger(Trigger::Advance, 0).unwrap());
    assert!(show.command(Command::Advance, 0).unwrap());
    let steps = times
        .iter()
        .map(|&at| {
            let output = stage.compose(&preview.sample(at).unwrap());
            show.command(Command::Tick, at).unwrap();
            let live = show.presenter(2).unwrap().1.current.unwrap();
            assert_eq!(stage.compose(&live), output, "playback at {at}");
            visible(&stage, &output)
        })
        .collect();
    close(
        &stage.compose(&preview.sample(last).unwrap()),
        stage.whole.pixels(),
    );
    steps
}

fn t(start: usize, end: usize) -> Part {
    (start..end).into()
}

#[test]
fn paragraphs_words_and_letters_appear_in_order_with_their_interval() {
    let text = "ab, cd\ne\u{301}f";
    let expect = |build, units: &[Part]| {
        let (mut model, slide, id) = textbox(text);
        let mut item = step(id, build);
        item.interval_ms = 100;
        model
            .set_slide_animations(slide, vec![item.clone()])
            .unwrap();
        let times = (0..units.len() as u64)
            .map(|n| n * 100 + 50)
            .collect::<Vec<_>>();
        let steps = run(model, slide, id, &times);
        for (n, shown) in steps.iter().enumerate() {
            assert_eq!(shown, &units[..=n], "{build:?} step {n}");
        }
        let (mut model, slide, id) = textbox(text);
        item.target = id;
        item.backwards = true;
        model.set_slide_animations(slide, vec![item]).unwrap();
        let steps = run(model, slide, id, &times);
        for (n, shown) in steps.iter().enumerate() {
            assert_eq!(
                shown,
                &units[units.len() - 1 - n..],
                "{build:?} backwards {n}"
            );
        }
    };
    expect(AnimationBuild::Paragraphs, &[t(0, 6), t(7, 11)]);
    expect(AnimationBuild::Words, &[t(0, 4), t(4, 6), t(7, 11)]);
}

#[test]
fn letters_never_split_a_cluster() {
    let (mut model, slide, id) = textbox("ae\u{301}b");
    let mut item = step(id, AnimationBuild::Characters);
    item.interval_ms = 10;
    model.set_slide_animations(slide, vec![item]).unwrap();
    assert_eq!(
        run(model, slide, id, &[0, 10, 20]),
        [
            vec![t(0, 1)],
            vec![t(0, 1), t(1, 4)],
            vec![t(0, 1), t(1, 4), t(4, 5)]
        ]
    );
}

#[test]
fn explicit_paragraph_range_and_level_targets_leave_other_text_alone() {
    let (mut model, slide, id) = textbox("aa\nbb\ncc");
    let mut design = BoxDesign::default();
    design.paragraphs.insert(
        1,
        BoxParagraph {
            level: Some(1),
            ..BoxParagraph::default()
        },
    );
    model.set_box_design(id, design).unwrap();
    let cases = [
        (AnimationBuild::Paragraph(1), vec![t(0, 3), t(5, 8)]),
        (AnimationBuild::ListLevel(1), vec![t(0, 3), t(5, 8)]),
        (
            AnimationBuild::ParagraphRange { first: 1, last: 2 },
            vec![t(0, 3)],
        ),
        (
            AnimationBuild::TextRange { start: 1, end: 2 },
            vec![t(0, 1), t(2, 8)],
        ),
    ];
    let doc = Document::new(model).unwrap();
    for (build, before) in cases {
        let version = doc.snapshot().unwrap().version();
        let snapshot = doc
            .edit(version, |tx| {
                tx.set_slide_animations(slide, vec![step(id, build)])
            })
            .unwrap();
        let mut timeline = Timeline::new(&snapshot, slide).unwrap();
        let stage = Stage::new(&snapshot, &timeline, id);
        let output = stage.compose(&timeline.sample(0).unwrap());
        assert_eq!(visible(&stage, &output), before, "{build:?}");
        assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
        let output = stage.compose(&timeline.sample(0).unwrap());
        close(&output, stage.whole.pixels());
        let undone = doc.undo(snapshot.version()).unwrap();
        let plain = Timeline::new(&undone, slide).unwrap();
        assert_eq!(plain.parts(id), [Part::Object]);
    }
}

#[test]
fn background_and_text_move_separately() {
    let (mut model, slide, id) = textbox("aa");
    model
        .set_slide_animations(slide, vec![step(id, AnimationBuild::Background)])
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut timeline = Timeline::new(&snapshot, slide).unwrap();
    let stage = Stage::new(&snapshot, &timeline, id);
    assert_eq!(timeline.parts(id), [Part::Background, t(0, 2)]);
    let output = stage.compose(&timeline.sample(0).unwrap());
    assert_eq!(output, stage.part(t(0, 2)));
    assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
    close(
        &stage.compose(&timeline.sample(0).unwrap()),
        stage.whole.pixels(),
    );
}

#[test]
fn a_measured_word_grows_around_its_own_centre() {
    let (mut model, slide, id) = textbox("aa bb");
    let mut grow = SlideAnimation::new(id, AnimationEffect::GrowShrink);
    grow.build = AnimationBuild::TextRange { start: 3, end: 5 };
    model.set_slide_animations(slide, vec![grow]).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut timeline = Timeline::new(&snapshot, slide).unwrap();
    timeline.measure(layout(), view(), &mut fonts()).unwrap();
    let stage = Stage::new(&snapshot, &timeline, id);
    assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
    let box_of = |pixels: &[u8]| {
        let used = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| p[3] != 0)
            .map(|(at, _)| (at as u32 % W, at as u32 / W))
            .collect::<Vec<_>>();
        let x = used.iter().map(|p| p.0);
        let y = used.iter().map(|p| p.1);
        [
            x.clone().min().unwrap(),
            y.clone().min().unwrap(),
            x.max().unwrap(),
            y.max().unwrap(),
        ]
    };
    let word = t(3, 5);
    let frame = timeline.sample(500).unwrap();
    let bounds = resting(snapshot.model(), id);
    let tile = &stage.tiles.iter().find(|(p, _)| *p == word).unwrap().1;
    let layer = Layer::Animated {
        tile,
        target: (id, word),
        bounds,
    };
    let old = box_of(tile.pixels());
    let new = box_of(&compose(&frame, &[layer]).unwrap());
    assert!(new[2] - new[0] > old[2] - old[0]);
    assert!(
        (old[0] + old[2]).abs_diff(new[0] + new[2]) <= 3,
        "{old:?} {new:?}"
    );
    assert!(
        (old[1] + old[3]).abs_diff(new[1] + new[3]) <= 3,
        "{old:?} {new:?}"
    );
}

#[test]
fn chart_frame_series_and_categories_are_painted_step_by_step() {
    for kind in [ChartKind::Column, ChartKind::Line] {
        for by_series in [true, false] {
            let (mut model, slide) = page();
            let mut table = Table::new(3, 3).unwrap();
            for row in 0..3 {
                table
                    .set_value(row, 0, CellValue::Text(row.to_string()))
                    .unwrap();
                for column in 1..3 {
                    let value = f64::from(row + column * 2);
                    table
                        .set_value(row, column, CellValue::Number(value))
                        .unwrap();
                }
            }
            let source = model.insert(Object::Table(table)).unwrap();
            let column = |first_column| CellRange {
                table: source,
                first_row: 0,
                first_column,
                row_count: 3,
                column_count: 1,
            };
            let series = (1..3).map(|at| {
                let mut series = Series::new(at.to_string(), kind, column(at));
                series.categories = Some(column(0));
                series
            });
            let chart = Chart::new(String::new(), series.collect());
            let id = model
                .insert_slide_structure(slide, rect(W, H), Object::Chart(chart))
                .unwrap();
            let mut items = vec![step(id, AnimationBuild::ChartFrame)];
            items.extend((0..if by_series { 2 } else { 3 }).map(|at| {
                let build = if by_series {
                    AnimationBuild::Series(at)
                } else {
                    AnimationBuild::Category(at)
                };
                SlideAnimation {
                    start: AnimationStart::AfterPrevious,
                    delay_ms: 100,
                    ..step(id, build)
                }
            }));
            model.set_slide_animations(slide, items).unwrap();
            let snapshot = Document::new(model).unwrap().snapshot().unwrap();
            let mut timeline = Timeline::new(&snapshot, slide).unwrap();
            let stage = Stage::new(&snapshot, &timeline, id);
            let parts = timeline.parts(id);
            let hidden = stage.compose(&timeline.sample(0).unwrap());
            assert!(hidden.iter().all(|&byte| byte == 0));
            assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
            for shown in 0..parts.len() {
                let output = stage.compose(&timeline.sample(shown as u64 * 100).unwrap());
                let mut expected = vec![0; output.len()];
                for part in &parts[..=shown] {
                    let ink = stage.part(*part).as_chunks::<4>().0;
                    for (to, ink) in expected.as_chunks_mut::<4>().0.iter_mut().zip(ink) {
                        if ink[3] == 255 {
                            *to = *ink;
                        }
                    }
                }
                let solid = expected.iter().zip(&output).filter(|(a, b)| a == b).count();
                assert!(solid * 100 >= output.len() * 97, "{kind:?} {shown}");
            }
            let last = stage.compose(&timeline.sample(1000).unwrap());
            if kind == ChartKind::Column {
                close(&last, stage.whole.pixels());
            }
        }
    }
}

#[test]
fn a_waiting_smaller_entrance_stays_hidden_and_later_effects_win() {
    let (mut model, slide, id) = textbox("aa\nbb");
    let auto = |mut item: SlideAnimation, at| {
        item.start = AnimationStart::WithPrevious;
        item.delay_ms = at;
        item
    };
    let exit = SlideAnimation {
        duration_ms: 0,
        ..SlideAnimation::new(id, AnimationEffect::Disappear)
    };
    // With-previous delays add up from the previous effect's start.
    let items = vec![
        auto(step(id, AnimationBuild::Whole), 0),
        auto(step(id, AnimationBuild::Paragraph(1)), 100),
        auto(exit, 100),
        auto(step(id, AnimationBuild::Paragraph(0)), 100),
    ];
    model.set_slide_animations(slide, items).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let timeline = Timeline::new(&snapshot, slide).unwrap();
    let stage = Stage::new(&snapshot, &timeline, id);
    let shown = |at| visible(&stage, &stage.compose(&timeline.sample(at).unwrap()));
    assert_eq!(shown(50), []);
    assert_eq!(shown(150), [t(3, 5)]);
    assert_eq!(shown(250), []);
    assert_eq!(shown(350), [t(0, 2)]);
}

#[test]
fn letters_inside_one_ligature_divide_its_ink_without_loss() {
    for (text, start, count, rtl) in [("office", 1, 3, false), ("\u{202E}ffi", 3, 2, true)] {
        let (mut model, slide, id) = textbox(text);
        let mut item = step(id, AnimationBuild::Characters);
        item.interval_ms = 10;
        model.set_slide_animations(slide, vec![item]).unwrap();
        let content = model.presented_box(id).unwrap();
        let lines = eoc_render::layout_slide_text(&mut fonts(), &content).unwrap();
        let clusters = &lines.lines[0].payload.line.clusters;
        let ligature = clusters
            .iter()
            .find(|c| c.graphemes.len() == count)
            .unwrap();
        assert_eq!(
            (ligature.bytes.clone(), ligature.rtl),
            (start..start + count, rtl)
        );
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        let timeline = Timeline::new(&snapshot, slide).unwrap();
        let stage = Stage::new(&snapshot, &timeline, id);
        let whole = tile(&snapshot, id, t(start, start + count), &mut fonts());
        let letters = (start..start + count)
            .map(|at| stage.part(t(at, at + 1)).as_chunks::<4>().0)
            .collect::<Vec<_>>();
        for (at, whole) in whole.pixels().as_chunks::<4>().0.iter().enumerate() {
            let inked = letters.iter().filter(|ink| ink[at][3] != 0);
            assert_eq!(inked.clone().count(), usize::from(whole[3] != 0));
            assert!(inked.into_iter().all(|ink| ink[at] == *whole));
        }
        let mut edges = letters
            .iter()
            .map(|ink| {
                let used = ink.iter().enumerate().filter(|(_, p)| p[3] != 0);
                used.map(|(at, _)| at as u32 % W).min().unwrap()
            })
            .collect::<Vec<_>>();
        if rtl {
            edges.reverse();
        }
        assert!(edges.is_sorted_by(|a, b| a < b), "{text:?} {edges:?}");
    }
}

fn page_layers(stage: &Stage) -> Vec<Layer<'_>> {
    let bounds = resting(stage.snapshot.model(), stage.id);
    let layer = |(part, tile)| Layer::Animated {
        tile,
        target: (stage.id, part),
        bounds,
    };
    stage
        .tiles
        .iter()
        .map(|(part, tile)| layer((*part, tile)))
        .collect()
}

#[test]
fn a_show_measures_each_page_and_releases_pictures_painted_in_parts() {
    let (mut model, first, id) = textbox("aa bb");
    let mut grow = SlideAnimation::new(id, AnimationEffect::GrowShrink);
    grow.build = AnimationBuild::TextRange { start: 3, end: 5 };
    model.set_slide_animations(first, vec![grow]).unwrap();
    let doc = Document::new(model).unwrap();
    let start = doc.snapshot().unwrap();
    let both = doc
        .edit(start.version(), |tx| tx.duplicate_slide(first).map(|_| ()))
        .unwrap();
    let pages = both.model().slides().to_vec();
    let screens = Targets {
        audience: 1,
        presenter: Some(2),
    };
    let mut show = Show::new(&both, Start::Beginning, Mode::Window, screens, 0).unwrap();
    let mut entered = 0;
    for page in pages {
        assert_eq!(show.current().unwrap(), Some(page));
        let id = both.model().page_objects().unwrap()[&page][0];
        let mut plain = Timeline::new(&both, page).unwrap();
        let mut exact = Timeline::new(&both, page).unwrap();
        exact.measure(layout(), view(), &mut fonts()).unwrap();
        let stage = Stage::new(&both, &plain, id);
        for timeline in [&mut plain, &mut exact] {
            assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
        }
        let [plain, exact] = [&plain, &exact].map(|t| stage.compose(&t.sample(250).unwrap()));
        assert_ne!(plain, exact);

        assert!(show.command(Command::Advance, entered).unwrap());
        show.command(Command::Tick, entered + 250).unwrap();
        let live = |show: &Show| {
            let frame = show.presenter(2).unwrap().1.current.unwrap();
            stage.compose(&frame)
        };
        assert_eq!(live(&show), plain, "a new page starts without boxes");
        let (early, audience) = show.audience(1).unwrap();
        let layers = page_layers(&stage);
        let paint = |surface: &eoc_show::session::Surface, audience: &Audience| {
            surface
                .picture(audience, view(), &layers, &mut || false)
                .unwrap()
        };
        let old = paint(&early, &audience);
        show.measure(layout(), view(), &mut fonts()).unwrap();
        assert_eq!(show.take(old, 1), Err(Stale::Generation));
        assert_eq!(live(&show), exact);
        let (surface, audience) = show.audience(1).unwrap();
        let mut opaque = exact.clone();
        for pixel in opaque.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        assert_eq!(show.take(paint(&surface, &audience), 1), Ok(opaque));
        show.command(Command::Tick, entered + 260).unwrap();
        show.command(Command::NextPage, entered + 260).unwrap();
        entered += 260;
    }
    show.command(Command::Exit, entered).unwrap();
    assert!(show.measure(layout(), view(), &mut fonts()).is_err());
}

#[test]
fn split_steps_hold_back_the_next_effect_and_later_effects_win_at_one_instant() {
    let (mut model, slide, id) = textbox("aa bb cc\ndd");
    let mut words = step(id, AnimationBuild::Paragraph(0));
    words.split = AnimationSplit::Words;
    words.interval_ms = 100;
    assert_eq!(model.animation_units(&words).unwrap(), 3);
    let mut next = step(id, AnimationBuild::Paragraph(1));
    next.start = AnimationStart::AfterPrevious;
    model
        .set_slide_animations(slide, vec![words, next])
        .unwrap();
    let steps = run(model, slide, id, &[199, 200]);
    assert_eq!(steps[0], [t(0, 3), t(3, 6)]);
    assert_eq!(steps[1], [t(0, 3), t(3, 6), t(6, 8), t(9, 11)]);

    let exit = |id| SlideAnimation {
        duration_ms: 0,
        ..SlideAnimation::new(id, AnimationEffect::Disappear)
    };
    for paragraph_last in [true, false] {
        let (mut model, slide, id) = textbox("aa\nbb");
        let mut items = vec![exit(id), step(id, AnimationBuild::Paragraph(1))];
        if !paragraph_last {
            items.reverse();
        }
        items[1].start = AnimationStart::WithPrevious;
        model.set_slide_animations(slide, items).unwrap();
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        let mut timeline = Timeline::new(&snapshot, slide).unwrap();
        let stage = Stage::new(&snapshot, &timeline, id);
        assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
        let output = stage.compose(&timeline.sample(0).unwrap());
        let expected: &[Part] = if paragraph_last { &[t(3, 5)] } else { &[] };
        assert_eq!(visible(&stage, &output), expected);
    }
}

fn resting(model: &Model, id: ObjectId) -> SlideRect {
    let geometry = model.slide_geometry(id).unwrap();
    geometry.visible_bounds.unwrap_or(geometry.bounds)
}

#[test]
fn pointer_hits_follow_the_parts_that_are_shown() {
    let (mut model, slide, id) = textbox("AAAA\nBBBB");
    model
        .set_drawing_style(id, DrawingStyle::default())
        .unwrap();
    let auto = |item: SlideAnimation| SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 0,
        ..item
    };
    let away = AnimationEffect::Path("M 0 0 L .5 0 E".into());
    let mut moved = auto(SlideAnimation::new(id, away));
    moved.build = AnimationBuild::TextRange { start: 5, end: 9 };
    moved.delay_ms = 200;
    let items = vec![
        auto(SlideAnimation::new(id, AnimationEffect::Disappear)),
        SlideAnimation {
            delay_ms: 100,
            ..auto(step(id, AnimationBuild::Paragraph(1)))
        },
        moved,
    ];
    model.set_slide_animations(slide, items).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let map = eoc_render::SlideHitMap::new(&snapshot, slide, &mut fonts()).unwrap();
    let at = |x: u32, y: u32| [x, y].map(|v| f64::from(v) * PX as f64);
    let rows = (0..H)
        .filter(|&y| map.hit(at(5, y), 0.).unwrap().is_some())
        .collect::<Vec<_>>();
    let (first, second) = (rows[2], rows[rows.len() - 3]);
    let timeline = Timeline::new(&snapshot, slide).unwrap();
    let hits = |ms| {
        let frame = timeline.sample(ms).unwrap();
        [(5, first), (5, second), (5 + W / 2, second)]
            .map(|(x, y)| frame.hit(&map, at(x, y), 0.).unwrap().is_some())
    };
    assert_eq!(hits(50), [false, false, false]);
    assert_eq!(hits(150), [false, true, false]);
    assert_eq!(hits(350), [false, false, true]);
    let mut linked = Timeline::new(
        &snapshot
            .preview_edit(|tx| {
                let mut items = tx.model().slide_animations(slide)?.to_vec();
                items.push(SlideAnimation {
                    start: AnimationStart::Object(id),
                    ..SlideAnimation::new(id, AnimationEffect::Blink)
                });
                tx.set_slide_animations(slide, items)
            })
            .unwrap(),
        slide,
    )
    .unwrap();
    assert_eq!(linked.activate(id, 50).unwrap(), None);
    assert_eq!(
        linked.activate(id, 150).unwrap(),
        Some((id, Action::Trigger))
    );
}

#[test]
fn parts_of_turned_mirrored_and_grouped_boxes_add_up_to_the_object() {
    for (angle, flip, grouped) in [(0, true, false), (30, false, false), (30, true, true)] {
        let (mut model, slide) = page();
        let mut add = |shape| {
            let drawing = Drawing {
                left_emu: 60 * PX,
                top_emu: 30 * PX,
                width_emu: 100 * PX as u64,
                height_emu: 50 * PX as u64,
                shape,
            };
            model.insert_on_slide(slide, drawing).unwrap()
        };
        let id = add(Shape::TextBox("ab cd\nef".into()));
        let style = DrawingStyle {
            fill: Some(Fill::Solid([250, 240, 200, 255])),
            angle: angle * 60_000,
            flip_x: flip,
            ..DrawingStyle::default()
        };
        if grouped {
            add(Shape::Group(vec![id]));
        }
        model.set_drawing_style(id, style).unwrap();
        let mut item = step(id, AnimationBuild::Words);
        item.interval_ms = 10;
        model.set_slide_animations(slide, vec![item]).unwrap();
        let steps = run(model, slide, id, &[0, 10, 20]);
        assert_eq!(
            steps[2],
            [t(0, 3), t(3, 5), t(6, 8)],
            "{angle} {flip} {grouped}"
        );
    }
}
