use eoc_export::image::{ColorMode, ImageOptions, PageImage};
use eoc_export::show::{Entrance, FrameError, Options, Output};
use eoc_model::{
    AnimationBuild, AnimationEffect, CellLayout, Document, Drawing, DrawingStyle, Fill, Model,
    MorphMode, Object, ObjectId, Shape, SlideAnimation, SlideId, SlideObjectSettings, SlideRect,
    SlideSize, SlideTransition, Snapshot, Table, TableLayout, TransitionEffect,
};
use eoc_show::timeline::{Timeline, Trigger};
use eoc_text::Fonts;

const INCH: u64 = 914_400;
const WHITE: [u8; 4] = [255; 4];

fn square(model: &mut Model, slide: SlideId, left: u64, rgba: [u8; 4]) -> ObjectId {
    let drawing = Drawing {
        left_emu: (left * INCH) as i64,
        top_emu: 0,
        width_emu: 2 * INCH,
        height_emu: INCH,
        shape: Shape::Rectangle,
    };
    let id = model.insert_on_slide(slide, drawing).unwrap();
    let style = DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        ..DrawingStyle::default()
    };
    model.set_drawing_style(id, style).unwrap();
    id
}

fn deck<const N: usize>() -> (Model, [SlideId; N]) {
    let mut model = Model::default();
    let slides = std::array::from_fn(|_| model.begin_slide().unwrap());
    model
        .set_slide_size(SlideSize {
            width_emu: 4 * INCH,
            height_emu: INCH,
        })
        .unwrap();
    (model, slides)
}

const OPTIONS: ImageOptions = ImageOptions {
    dpi: 1,
    background: WHITE,
    color: ColorMode::Color,
};

fn row(page: &PageImage) -> Vec<[u8; 4]> {
    assert_eq!((page.width, page.height), (4, 1));
    let pixels = page.pixels.as_chunks::<3>().0;
    pixels.iter().map(|&[r, g, b]| [r, g, b, 255]).collect()
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

#[test]
fn moving_objects_keep_their_place_between_still_ones() {
    let (mut model, [slide]) = deck();
    square(&mut model, slide, 0, [255, 0, 0, 255]);
    let middle = square(&mut model, slide, 1, [0, 255, 0, 255]);
    square(&mut model, slide, 2, [0, 0, 255, 255]);
    let mut fade = SlideAnimation::new(middle, AnimationEffect::FadeOut);
    fade.duration_ms = 100;
    model.set_slide_animations(slide, vec![fade]).unwrap();
    let source = snapshot(model);
    let mut timeline = Timeline::new(&source, slide).unwrap();
    timeline.trigger(Trigger::Advance, 0).unwrap();
    let mut fonts = Fonts::default();
    let options = Options::default();
    let mut output = Output::new(&source, &[slide], &mut fonts, &options).unwrap();
    let mut at = |ms| {
        let frame = timeline.sample(ms).unwrap();
        row(&output
            .frame_image(&frame, None, &OPTIONS, &mut || false)
            .unwrap())
    };
    let (red, green, blue) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
    assert_eq!(at(0), [red, green, blue, blue]);
    let half = at(50);
    assert!(
        half[1][0].abs_diff(128) < 3 && half[1][1].abs_diff(128) < 3,
        "{half:?}"
    );
    assert_eq!(at(100), [red, red, blue, blue]);
    let whole = output.image(0, 1, WHITE, &mut || false).unwrap();
    assert_eq!(whole.rgba.as_chunks::<4>().0, [red, green, blue, blue]);
}

#[test]
fn a_transition_mixes_both_pages_and_separate_parts_are_refused() {
    let (mut model, [first, second]) = deck();
    square(&mut model, first, 0, [255, 0, 0, 255]);
    let title = model
        .insert_on_slide(
            second,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: INCH,
                height_emu: INCH,
                shape: Shape::TextBox("A".into()),
            },
        )
        .unwrap();
    let source = snapshot(model);
    let transition = SlideTransition {
        effect: TransitionEffect::FadeSmoothly,
        duration_ms: Some(200),
        ..SlideTransition::default()
    };
    let mut fonts = Fonts::default();
    let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(font.as_slice().into()).unwrap();
    let frame =
        |snapshot: &Snapshot, slide| Timeline::new(snapshot, slide).unwrap().sample(0).unwrap();
    let options = Options::default();
    let mut output = Output::new(&source, &[first, second], &mut fonts, &options).unwrap();
    let (from, to) = (frame(&source, first), frame(&source, second));
    let entrance = |elapsed_ms| Entrance {
        from: &from,
        transition: &transition,
        elapsed_ms,
    };
    let mut mixed = |ms| {
        row(&output
            .frame_image(&to, Some(entrance(ms)), &OPTIONS, &mut || false)
            .unwrap())
    };
    assert_eq!(mixed(0)[1], [255, 0, 0, 255]);
    assert_eq!(mixed(100)[1], [255, 128, 128, 255]);
    assert_eq!(mixed(200)[1], WHITE);

    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 4 * INCH,
            height_emu: INCH,
        })
        .unwrap();
    let text = source.model().object(title).unwrap().clone();
    let id = model.insert(text).unwrap();
    let mut words = SlideAnimation::new(id, AnimationEffect::FadeIn);
    words.build = AnimationBuild::Words;
    model.set_slide_animations(slide, vec![words]).unwrap();
    let source = snapshot(model);
    let mut output = Output::new(&source, &[slide], &mut fonts, &options).unwrap();
    let moment = frame(&source, slide);
    assert_eq!(
        output.frame_image(&moment, None, &OPTIONS, &mut || false),
        Err(FrameError::UnsupportedPart(id))
    );
}

#[test]
fn a_morph_moves_shapes_and_draws_tables_from_the_exporter() {
    let (mut model, [first, second]) = deck();
    let red = [255, 0, 0, 255];
    for (slide, left) in [(first, 0), (second, 2)] {
        let id = square(&mut model, slide, left, red);
        // Morph pairs objects of the same name when it starts with "!!".
        let settings = SlideObjectSettings {
            name: "!!a".into(),
            ..SlideObjectSettings::default()
        };
        model.set_slide_object_settings(id, settings).unwrap();
    }
    let source = snapshot(model);
    let transition = SlideTransition {
        effect: TransitionEffect::Morph(MorphMode::Object),
        duration_ms: Some(200),
        ..SlideTransition::default()
    };
    let moment = |source: &Snapshot, elapsed_ms| {
        let still = |slide| Timeline::still(source, slide).unwrap().sample(0).unwrap();
        let slides = source.model().slides();
        let (from, to) = (still(slides[0]), still(slides[1]));
        let mut fonts = Fonts::default();
        let options = Options::default();
        let mut output = Output::new(source, slides, &mut fonts, &options).unwrap();
        let entrance = Entrance {
            from: &from,
            transition: &transition,
            elapsed_ms,
        };
        row(&output
            .frame_image(&to, Some(entrance), &OPTIONS, &mut || false)
            .unwrap())
    };
    assert_eq!(moment(&source, 0), [red, red, WHITE, WHITE]);
    assert_eq!(moment(&source, 100), [WHITE, red, red, WHITE]);
    assert_eq!(moment(&source, 200), [WHITE, WHITE, red, red]);

    let (mut model, slides) = deck::<2>();
    for (slide, left) in slides.into_iter().zip([0, 2]) {
        let mut layout = TableLayout::default();
        let cell = CellLayout {
            fill: Some([0, 0, 255]),
            ..CellLayout::default()
        };
        layout.cells.insert((0, 0), cell);
        let mut table = Table::new(1, 1).unwrap();
        table.set_document_layout(layout).unwrap();
        let bounds = SlideRect {
            left_emu: (left * INCH) as i64,
            top_emu: 0,
            width_emu: 2 * INCH,
            height_emu: INCH,
        };
        let table = Object::Table(table);
        model.insert_slide_structure(slide, bounds, table).unwrap();
    }
    let source = snapshot(model);
    let blue = [0, 0, 255, 255];
    assert_eq!(moment(&source, 0), [blue, blue, WHITE, WHITE]);
    assert_eq!(moment(&source, 200), [WHITE, WHITE, blue, blue]);
}
