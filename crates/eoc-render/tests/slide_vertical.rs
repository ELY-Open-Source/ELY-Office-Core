//! Text that runs downwards stands where Microsoft PowerPoint 16.0.20625 printed it.
use std::sync::Arc;

use eoc_model::{
    BoxDesign, BoxWriting, Drawing, EMU_PER_PT, Format, LineSpacing, Model, Shape, TextFormat,
};
use eoc_render::{SlideTextLine, layout_slide_text};
use eoc_text::Fonts;

const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");

/// The test font with the Windows ascent and descent of the measured one, in parts of its em.
fn font(data: &[u8], [above, below]: [f64; 2]) -> Arc<[u8]> {
    let mut data = data.to_vec();
    let tables = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let entry = (0..tables).map(|i| 12 + 16 * i);
    let entry = entry.clone().find(|&at| &data[at..at + 4] == b"OS/2");
    let at = entry.unwrap() + 8;
    let table = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    // Both test fonts have 1000 units.
    for (place, value) in [(74, above), (76, below)] {
        let bytes = ((value * 1000.).round() as u16).to_be_bytes();
        data[table + place..table + place + 2].copy_from_slice(&bytes);
    }
    data.into()
}

const CALIBRI: [f64; 2] = [0.9521, 0.2686];
const ARIAL: [f64; 2] = [0.9053, 0.2119];
const TIMES: [f64; 2] = [0.8911, 0.2163];
const VERDANA: [f64; 2] = [1.0054, 0.21];
const DENGXIAN: [f64; 2] = [0.8101, 0.2319];
const SIMSUN: [f64; 2] = [0.8594, 0.1406];
const YAHEI: [f64; 2] = [1.0581, 0.2617];

/// The baseline of a turned letter and the middle of an upright one in points, from the edge of the
/// text where the first line lies.
fn places(fonts: [[f64; 2]; 2], writing: BoxWriting, percent: u32, sizes: [u32; 2]) -> [f64; 2] {
    let mut all = Fonts::default();
    all.add_embedded(font(LATIN, fonts[0])).unwrap();
    all.add_embedded(font(HANS, fonts[1])).unwrap();
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 220 * EMU_PER_PT as u64,
        height_emu: 390 * EMU_PER_PT as u64,
        shape: Shape::TextBox("A形".into()),
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    let mut design = BoxDesign::default();
    design.properties.writing = Some(writing);
    design.properties.margins = [Some(0); 4];
    if percent != 100 {
        design.properties.paragraph.flow.line = Some(LineSpacing::Auto(percent * 240 / 100));
    }
    model.set_box_design(id, design).unwrap();
    let run = |bytes, size: u32| TextFormat {
        bytes,
        format: Format {
            font_size_hundredths_pt: std::num::NonZeroU32::new(size * 100),
            ..Format::default()
        },
    };
    let runs = [run(0..1, sizes[0]), run(1..4, sizes[1])];
    model.record_text_formats(id, &runs).unwrap();
    let content = model.effective_box(id).unwrap();
    let layout = layout_slide_text(&mut all, &content).unwrap();
    let ink = SlideTextLine::ink(&all, &content, layout).unwrap();
    assert_eq!(ink.len(), 2);
    let edges = |at: usize| {
        let x = ink[at].corners.iter().map(|point| point.x);
        let (low, high) = x.fold((f64::MAX, f64::MIN), |(low, high), x| {
            (low.min(x), high.max(x))
        });
        [low, high].map(|x| x / EMU_PER_PT as f64)
    };
    let mut face = ttf_parser::Face::parse(HANS, 0).unwrap();
    let weight = ttf_parser::Tag::from_bytes(b"wght");
    face.set_variation(weight, 400.).unwrap();
    let glyph = face.glyph_index('形').unwrap();
    let bounds = face.glyph_bounding_box(glyph).unwrap();
    let aside = f64::from(bounds.x_min + bounds.x_max) / 2. - 500.;
    let [low, high] = edges(1);
    let middle = (low + high) / 2. - aside / 1000. * f64::from(sizes[1]);
    // The foot of the letter A lies on its baseline, which is its left side after the turn.
    [edges(0)[0], middle].map(|x| {
        if writing == BoxWriting::MongolianVertical {
            x
        } else {
            220. - x
        }
    })
}

#[test]
fn letters_of_a_line_that_runs_downwards_lie_where_powerpoint_prints_them() {
    use BoxWriting::{EastAsianVertical as Asian, MongolianVertical as Mongolian};
    for (fonts, writing, percent, sizes, [baseline, middle]) in [
        ([CALIBRI, DENGXIAN], Asian, 100, [44, 44], [41.36, 27.14]),
        ([CALIBRI, SIMSUN], Asian, 100, [44, 44], [41.35, 26.16]),
        ([ARIAL, YAHEI], Asian, 100, [44, 44], [41.59, 33.42]),
        ([TIMES, SIMSUN], Asian, 100, [44, 44], [41.20, 26.22]),
        ([VERDANA, YAHEI], Asian, 100, [44, 44], [43.87, 33.42]),
        ([CALIBRI, DENGXIAN], Asian, 80, [44, 44], [33.44, 19.20]),
        ([CALIBRI, DENGXIAN], Asian, 150, [44, 44], [67.72, 53.58]),
        ([ARIAL, YAHEI], Asian, 80, [44, 44], [33.67, 25.49]),
        ([ARIAL, YAHEI], Asian, 150, [44, 44], [67.92, 59.80]),
        // Each letter is centred with its own size.
        ([CALIBRI, DENGXIAN], Asian, 100, [20, 44], [33.20, 27.14]),
        ([CALIBRI, DENGXIAN], Asian, 100, [44, 20], [41.35, 26.63]),
        (
            [CALIBRI, DENGXIAN],
            Mongolian,
            100,
            [44, 44],
            [11.40, 25.62],
        ),
        ([CALIBRI, DENGXIAN], Mongolian, 80, [44, 44], [8.83, 22.99]),
        (
            [CALIBRI, DENGXIAN],
            Mongolian,
            150,
            [44, 44],
            [11.40, 25.62],
        ),
        ([ARIAL, YAHEI], Mongolian, 80, [44, 44], [8.62, 16.71]),
    ] {
        let found = places(fonts, writing, percent, sizes);
        let case = format!("{fonts:?} {writing:?} {percent} {sizes:?}: {found:?}");
        assert!((found[0] - baseline).abs() < 0.15, "{case}, {baseline}");
        assert!((found[1] - middle).abs() < 0.3, "{case}, {middle}");
    }
}
