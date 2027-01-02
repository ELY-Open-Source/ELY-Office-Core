use std::num::NonZeroU32;
use std::sync::Arc;

use eoc_model::{
    BoxDesign, BoxOverflow, BoxWriting, Drawing, ListLevel, ListSuffix, Marker, Model,
    NumberFormat, Numbering, Shape,
};
use eoc_render::{
    EMU_PER_LOGICAL_PX as PX, GlyphCanvas, Point, SlideTextInk, SlideTextLine, layout_slide_text,
};
use eoc_text::Fonts;

const SCALE: u32 = 4;

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf"),
        include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf"),
    ] {
        fonts.add_embedded(Arc::from(data)).unwrap();
    }
    fonts
}

fn content(text: &str, [width, height]: [u64; 2], design: BoxDesign) -> eoc_model::ResolvedBox {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let id = model
        .insert_on_slide(
            page,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: width * PX as u64,
                height_emu: height * PX as u64,
                shape: Shape::TextBox(text.into()),
            },
        )
        .unwrap();
    model.set_box_design(id, design).unwrap();
    model.effective_box(id).unwrap()
}

fn extent(points: impl IntoIterator<Item = Point>) -> [f64; 4] {
    points
        .into_iter()
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |e, p| {
            [e[0].min(p.x), e[1].min(p.y), e[2].max(p.x), e[3].max(p.y)]
        })
}

fn ink_and_pixels(body: &eoc_model::ResolvedBox) -> (Vec<SlideTextInk>, [f64; 4]) {
    let mut fonts = fonts();
    let layout = layout_slide_text(&mut fonts, body).unwrap();
    let width = (layout.width / PX as u64) as u32 * SCALE;
    let height = (layout.height / PX as u64) as u32 * SCALE;
    let ink = SlideTextLine::ink(&fonts, body, layout.clone()).unwrap();
    let mut canvas = GlyphCanvas::new(width, height, GlyphCanvas::MAX_BYTES).unwrap();
    canvas
        .slide_text(&fonts, body, layout, [0, 0, 0, 255])
        .unwrap();
    let pixels = canvas.premultiplied_rgba().as_chunks::<4>().0;
    let unit = PX as f64 / f64::from(SCALE);
    let painted = pixels
        .iter()
        .enumerate()
        .filter(|(_, p)| p[3] != 0)
        .flat_map(|(i, _)| {
            let (x, y) = (i as u32 % width, i as u32 / width);
            [(x, y), (x + 1, y + 1)].map(|(x, y)| Point {
                x: f64::from(x) * unit,
                y: f64::from(y) * unit,
            })
        });
    (ink, extent(painted))
}

#[test]
fn measured_ink_matches_painted_pixels_in_every_writing_mode_with_rotation_and_columns() {
    for writing in [
        BoxWriting::Horizontal,
        BoxWriting::Vertical,
        BoxWriting::Vertical270,
        BoxWriting::EastAsianVertical,
        BoxWriting::MongolianVertical,
        BoxWriting::WordArtVertical,
        BoxWriting::WordArtVerticalRtl,
    ] {
        for (columns, rotation) in [(1, 0), (2, 0), (1, 30 * 60_000)] {
            let mut design = BoxDesign::default();
            design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(1200);
            let mut body = content("Ag形\nBy式", [200, 200], design);
            body.margins = [50 * PX as u64; 4];
            body.writing = writing;
            body.columns = columns;
            body.rotation = rotation;
            body.paragraphs[1].flow.column_break_before = (columns == 2).then_some(true);
            let (ink, painted) = ink_and_pixels(&body);
            let mut bytes = ink.iter().map(|i| i.bytes.clone()).collect::<Vec<_>>();
            bytes.sort_by_key(|r| r.start);
            assert_eq!(bytes, [0..1, 1..2, 2..5, 6..7, 7..8, 8..11]);
            let measured = extent(ink.iter().flat_map(|i| i.corners));
            // Rotated bounding boxes may exceed the curved outlines inside them.
            let slack = if rotation == 0 { 1. } else { 4. } * PX as f64;
            for side in 0..4 {
                assert!(
                    (measured[side] - painted[side]).abs() <= slack,
                    "{writing:?} {columns} {rotation}: {measured:?} {painted:?}"
                );
            }
        }
    }
}

#[test]
fn spaces_have_no_ink_and_markers_and_right_to_left_text_keep_source_positions() {
    let mut design = BoxDesign::default();
    let level = ListLevel {
        marker: Marker::Number(NumberFormat::Decimal),
        pattern: "%1".into(),
        start: 1,
        restart_after: None,
        suffix: ListSuffix::Tab,
        alignment: None,
        tab: None,
        format: Default::default(),
        indent: Some(360),
        first_line: Some(-360),
    };
    design.paragraphs.entry(1).or_default().flow.numbering = Some(Numbering {
        instance: "L1".into(),
        level: 0,
        levels: vec![level].into(),
        restart: None,
    });
    let body = content("A B\nאב", [200, 100], design);
    let (ink, _) = ink_and_pixels(&body);
    let mut text = ink
        .iter()
        .map(|i| (i.marker, i.bytes.clone()))
        .collect::<Vec<_>>();
    text.sort_by_key(|(marker, bytes)| (bytes.start, !marker));
    text.dedup();
    assert_eq!(
        text,
        [
            (false, 0..1),
            (false, 2..3),
            (true, 4..4),
            (false, 4..6),
            (false, 6..8)
        ]
    );
}

#[test]
fn overflow_settings_do_not_change_layout() {
    let mut fonts = fonts();
    let mut body = content("AAAA\nBBBB\nCCCC", [40, 20], BoxDesign::default());
    let plain = layout_slide_text(&mut fonts, &body).unwrap();
    body.vertical_overflow = BoxOverflow::Clip;
    body.clip_horizontal = true;
    assert_eq!(layout_slide_text(&mut fonts, &body).unwrap(), plain);
}
