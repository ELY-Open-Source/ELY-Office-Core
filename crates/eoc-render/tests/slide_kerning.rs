//! Kerning over the border of two runs, as Microsoft PowerPoint 16.0.20625 printed "AV" in Arial.
use std::num::NonZeroU32;

use eoc_model::{Drawing, EMU_PER_PT, Format, Model, Shape, TextFormat};
use eoc_render::layout_slide_text;
use eoc_text::Fonts;

/// From the start of the first letter to that of the second, in EMU.
fn step(first: Format, second: Format) -> i64 {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 400 * EMU_PER_PT as u64,
        height_emu: 100 * EMU_PER_PT as u64,
        shape: Shape::TextBox("AV".into()),
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    let sized = |format: Format| Format {
        font_size_hundredths_pt: format.font_size_hundredths_pt.or(NonZeroU32::new(4800)),
        ..format
    };
    let runs = [(0..1, first), (1..2, second)].map(|(bytes, format)| TextFormat {
        bytes,
        format: sized(format),
    });
    model.record_text_formats(id, &runs).unwrap();
    let content = model.effective_box(id).unwrap();
    let layout = layout_slide_text(&mut fonts, &content).unwrap();
    let clusters = &layout.lines[0].payload.line.clusters;
    assert_eq!(clusters.len(), 2);
    clusters[1].start - clusters[0].start
}

#[test]
fn two_runs_of_one_font_and_size_are_kerned_like_one() {
    let plain = Format::default;
    let whole = step(plain(), plain());
    let off = Format {
        kern: Some(0),
        ..plain()
    };
    let apart = step(off.clone(), off.clone());
    assert!(apart - whole > EMU_PER_PT, "{whole} {apart}");
    let language = Format {
        language: Some("zh-CN".into()),
        ..plain()
    };
    assert_eq!(step(language, plain()), whole);
    let raised = Format {
        baseline: Some(30_000),
        ..plain()
    };
    assert_eq!(step(plain(), raised), whole);
    let spaced = Format {
        spacing: Some(20),
        ..plain()
    };
    assert_eq!(step(plain(), spaced), whole);
    // Another size, and a second run without kerning.
    let smaller = Format {
        font_size_hundredths_pt: NonZeroU32::new(4000),
        ..plain()
    };
    assert_eq!(step(plain(), smaller), apart);
    assert_eq!(step(plain(), off), apart);
}

/// The space belongs to the Chinese text before it, and its font still kerns it with the next letter.
#[test]
fn a_space_after_chinese_text_is_kerned_with_the_letter_behind_it() {
    let wide = |text: &str, first: &str| {
        let mut fonts = Fonts::default();
        for data in [
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
            include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
        ] {
            fonts.add_embedded(data.into()).unwrap();
        }
        let mut model = Model::default();
        let page = model.begin_slide().unwrap();
        let drawing = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 400 * EMU_PER_PT as u64,
            height_emu: 100 * EMU_PER_PT as u64,
            shape: Shape::TextBox(text.into()),
        };
        let id = model.insert_on_slide(page, drawing).unwrap();
        // PowerPoint draws the space in the Latin face.
        let latin = text.find(' ').unwrap();
        let runs = [(0..latin, first), (latin..text.len(), "EOC-Latn")];
        let runs = runs.map(|(bytes, family)| TextFormat {
            bytes,
            format: Format {
                font_family: Some(family.into()),
                ..Format::default()
            },
        });
        model.record_text_formats(id, &runs).unwrap();
        let content = model.effective_box(id).unwrap();
        let layout = layout_slide_text(&mut fonts, &content).unwrap();
        let clusters = &layout.lines[0].payload.line.clusters;
        let space = clusters.iter().position(|c| text[c.bytes.clone()] == *" ");
        let space = space.unwrap();
        clusters[space + 1].start - clusters[space].start
    };
    assert_eq!(wide("形 AV", "EOC-Hans"), wide("V AV", "EOC-Latn"));
}
