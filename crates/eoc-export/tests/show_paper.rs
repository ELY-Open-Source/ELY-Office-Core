#[path = "support/plain.rs"]
mod plain;
use std::{collections::BTreeMap, fmt::Write, num::NonZeroU32, sync::Arc};

use PlaceholderKind::{Body, Date, Footer, Header, SlideImage, SlideNumber};
use eoc_export::show::{Error, Master, Mode, Options, Order, Output};
use eoc_model::{
    BoxProperties, Document, Drawing, DrawingStyle, EMU_PER_PT, Fill, Format, Model, PageDesign,
    PaperPlaceholder, Placeholder, PlaceholderKind, Shape, SlideDesign, SlideId, SlideLayout,
    SlideMaster, SlidePaint, SlidePaper, SlideRect, SlideSetup, SlideSize, Snapshot,
};
use eoc_render::ImagePage;
use eoc_text::Fonts;

const UNIT: u64 = EMU_PER_PT as u64;
const SLIDE: SlideSize = size(360, 180);
const PAPER: SlideSize = size(432, 576);
const BACKGROUND: [u8; 3] = [231, 240, 250];

const fn size(w: u64, h: u64) -> SlideSize {
    SlideSize {
        width_emu: w * UNIT,
        height_emu: h * UNIT,
    }
}

fn rect(x: i64, y: i64, w: u64, h: u64) -> SlideRect {
    SlideRect {
        left_emu: x * EMU_PER_PT,
        top_emu: y * EMU_PER_PT,
        width_emu: w * UNIT,
        height_emu: h * UNIT,
    }
}

fn deck<const N: usize>() -> (Model, [SlideId; N]) {
    let mut model = Model::default();
    let ids = std::array::from_fn(|_| model.begin_slide().unwrap());
    model.set_slide_size(SLIDE).unwrap();
    model
        .set_slide_setup(SlideSetup {
            first_number: 13,
            notes_size: Some(PAPER),
        })
        .unwrap();
    (model, ids)
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
}

fn placeholder(frame: SlideRect, text: &str, color: [u8; 3]) -> PaperPlaceholder {
    PaperPlaceholder {
        frame: Some(frame),
        text: Some(text.into()),
        format: Format {
            font_family: Some("EOC-Latn".into()),
            color_rgb: Some(color),
            font_size_hundredths_pt: NonZeroU32::new(1400),
            ..Format::default()
        },
        visibility: Some(true),
    }
}

fn notes_master() -> SlidePaper {
    SlidePaper {
        background: Some(BACKGROUND),
        fields: BTreeMap::from([
            (
                Header,
                placeholder(rect(22, 24, 140, 24), "EOC", [220, 0, 0]),
            ),
            (
                Date,
                placeholder(rect(292, 24, 120, 24), "2026", [0, 0, 170]),
            ),
            (
                SlideImage,
                placeholder(rect(65, 80, 300, 150), "111", [0; 3]),
            ),
            (
                Body,
                placeholder(rect(36, 280, 320, 30), "222", [0, 140, 0]),
            ),
            (
                Footer,
                placeholder(rect(22, 525, 140, 24), "456", [100, 0, 45]),
            ),
            (
                SlideNumber,
                placeholder(rect(350, 525, 50, 24), "333", [0; 3]),
            ),
        ]),
        ..SlidePaper::default()
    }
}

fn notes() -> Options {
    Options {
        mode: Mode::Notes,
        ..Options::default()
    }
}

fn pdf(output: &Output<'_>) -> String {
    String::from_utf8_lossy(&plain::plain(&output.pdf(&mut || false).unwrap())).into_owned()
}

fn actual(value: &str) -> String {
    let mut result = String::from("/ActualText <FEFF");
    for unit in value.encode_utf16() {
        write!(result, "{unit:04X}").unwrap();
    }
    result.push('>');
    result
}

fn sample(image: &ImagePage, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * image.width + x) * 4) as usize;
    image.rgba[at..at + 4].try_into().unwrap()
}

fn has_ink(image: &ImagePage, area: SlideRect, color: [u8; 3]) -> bool {
    let left = (area.left_emu / EMU_PER_PT) as u32;
    let top = (area.top_emu / EMU_PER_PT) as u32;
    let width = (area.width_emu / UNIT) as u32;
    let height = (area.height_emu / UNIT) as u32;
    (top..top + height).any(|y| (left..left + width).any(|x| sample(image, x, y)[..3] == color))
}

#[test]
fn notes_use_master_fields_by_type_and_the_source_slide_number_in_a_reordered_range() {
    let (mut model, [a, b]) = deck();
    model
        .record_paper_masters(notes_master(), SlidePaper::default())
        .unwrap();
    model.set_slide_notes(a, "789".into()).unwrap();
    model.set_slide_notes(b, "123".into()).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[b], &mut fonts, &notes()).unwrap();
    assert_eq!(output.pages().len(), 1);
    assert_eq!(output.pages()[0].size, PAPER);
    assert_eq!(output.pages()[0].slides[0].bounds, rect(65, 80, 300, 150));
    let text = pdf(&output);
    for s in ["EOC", "2026", "123", "456", "14"] {
        assert_eq!(text.matches(&actual(s)).count(), 1);
    }
    for s in ["111", "222", "333", "789", "13"] {
        assert!(!text.contains(&actual(s)));
    }
    let image = output.image(0, 72, [255; 4], &mut || false).unwrap();
    assert_eq!((image.width, image.height), (432, 576));
    assert_eq!(sample(&image, 0, 0), [231, 240, 250, 255]);
    for kind in [Header, Footer, Date, SlideNumber, Body] {
        let field = &snap.model().notes_master().fields[&kind];
        assert!(
            has_ink(
                &image,
                field.frame.unwrap(),
                field.format.color_rgb.unwrap()
            ),
            "{kind:?}"
        );
    }
    let plain = Output::new(&snap, &[a, b], &mut fonts, &Options::default()).unwrap();
    assert!(!pdf(&plain).contains("/ActualText"));
}

#[test]
fn local_note_paper_continues_without_repeating_a_thumbnail_or_suppressed_fields() {
    let (mut model, [id]) = deck();
    let mut local = notes_master();
    model
        .record_paper_masters(local.clone(), SlidePaper::default())
        .unwrap();
    local.size = Some(size(500, 600));
    local.fields.get_mut(&Body).unwrap().frame = Some(rect(85, 300, 200, 15));
    local.fields.get_mut(&SlideImage).unwrap().frame = Some(rect(20, 70, 310, 155));
    local.fields.get_mut(&Header).unwrap().visibility = Some(false);
    local.fields.get_mut(&SlideNumber).unwrap().visibility = Some(false);
    model.record_notes_layout(id, Arc::new(local)).unwrap();
    model.set_slide_notes(id, "1\n2\n3".into()).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[id], &mut fonts, &notes()).unwrap();
    assert_eq!(output.pages().len(), 3);
    assert_eq!(output.pages()[0].slides[0].bounds, rect(20, 70, 310, 155));
    for i in 0..3 {
        let page = &output.pages()[i];
        assert_eq!(page.size, size(500, 600));
        assert_eq!(page.continuation, (i != 0).then_some(id));
        assert_eq!(page.slides.len(), usize::from(i == 0));
        let image = output.image(i, 72, [255; 4], &mut || false).unwrap();
        assert!(has_ink(&image, rect(85, 300, 200, 15), [0, 140, 0]));
    }
    let text = pdf(&output);
    assert_eq!(text.matches(&actual("456")).count(), 3);
    assert_eq!(text.matches(&actual("2026")).count(), 3);
    assert!(!text.contains(&actual("13")));
    assert!(!text.contains(&actual("EOC")));
}

fn solid(model: &mut Model, id: SlideId, rgba: [u8; 4]) {
    let object = model
        .insert_on_slide(
            id,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: SLIDE.width_emu,
                height_emu: SLIDE.height_emu,
                shape: Shape::Rectangle,
            },
        )
        .unwrap();
    model
        .set_drawing_style(
            object,
            DrawingStyle {
                fill: Some(Fill::Solid(rgba)),
                ..DrawingStyle::default()
            },
        )
        .unwrap();
}

#[test]
fn a_hidden_slide_image_contributes_no_artwork_or_links_and_hidden_notes_do_not_leak() {
    let (mut model, [a, b]) = deck();
    let mut paper = notes_master();
    paper.fields.get_mut(&SlideImage).unwrap().visibility = Some(false);
    model
        .record_paper_masters(paper.clone(), SlidePaper::default())
        .unwrap();
    paper.fields.get_mut(&Body).unwrap().visibility = Some(false);
    model.record_notes_layout(b, Arc::new(paper)).unwrap();
    model.set_slide_notes(a, "123".into()).unwrap();
    model.set_slide_notes(b, "初版往返校验文本".into()).unwrap();
    solid(&mut model, a, [20, 40, 70, 255]);
    let object = model
        .insert_on_slide(
            a,
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: SLIDE.width_emu,
                height_emu: SLIDE.height_emu,
                shape: Shape::TextBox("形式".into()),
            },
        )
        .unwrap();
    model.set_slide_link(object, Some(b)).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[a, b], &mut fonts, &notes()).unwrap();
    assert_eq!(output.pages().len(), 2);
    assert!(output.pages().iter().all(|page| page.slides.is_empty()));
    assert!(output.omitted_links().next().is_none());
    let text = pdf(&output);
    assert!(text.contains(&actual("123")));
    assert!(!text.contains("/Subtype /Link"));
    for hidden in ["形式", "初版往返校验文本"] {
        assert!(!text.contains(&actual(hidden)));
    }
    for i in 0..2 {
        let image = output.image(i, 72, [255; 4], &mut || false).unwrap();
        assert_eq!(sample(&image, 80, 100), [231, 240, 250, 255]);
    }
    let overridden = Options {
        override_master: true,
        ..notes()
    };
    let mut output = Output::new(&snap, &[a, b], &mut fonts, &overridden).unwrap();
    assert!(output.pages().iter().all(|p| p.slides.is_empty()));
    let text = pdf(&output);
    assert!(text.contains(&actual("123")));
    assert!(!text.contains("/Subtype /Link"));
    assert!(!text.contains(&actual("形式")));
    assert!(!text.contains(&actual("初版往返校验文本")));
    let hidden = output.image(1, 72, [255; 4], &mut || false).unwrap();
    assert!(hidden.rgba.iter().all(|v| *v == 255));
}

#[test]
fn handout_slots_follow_print_order_after_filtering_and_use_separate_master_fields() {
    let (mut model, [a, b, c, d, e]) = deck();
    let slots = [
        rect(32, 56, 240, 120),
        rect(312, 56, 240, 120),
        rect(32, 198, 240, 120),
        rect(312, 198, 240, 120),
    ];
    let paper = SlidePaper {
        size: Some(size(576, 360)),
        background: Some([247, 236, 200]),
        fields: BTreeMap::from([
            (
                Header,
                placeholder(rect(32, 20, 120, 20), "456", [0, 0, 180]),
            ),
            (
                SlideNumber,
                placeholder(rect(495, 334, 40, 24), "999", [0; 3]),
            ),
        ]),
        thumbnails: slots.iter().rev().copied().collect(),
    };
    model.record_paper_masters(notes_master(), paper).unwrap();
    model.set_slide_hidden(b, true).unwrap();
    model.set_slide_notes(a, "789".into()).unwrap();
    solid(&mut model, c, [30, 70, 180, 255]);
    let snap = snapshot(model);
    let mut fonts = fonts();
    for order in [Order::AcrossThenDown, Order::DownThenAcross] {
        let options = Options {
            mode: Mode::Handouts { per_page: 4, order },
            break_before: [e].into(),
            ..Options::default()
        };
        let mut out = Output::new(&snap, &[a, b, c, d, e], &mut fonts, &options).unwrap();
        assert_eq!(out.pages().len(), 2);
        let page = &out.pages()[0];
        assert_eq!(page.size, size(576, 360));
        assert_eq!(page.slides.len(), 3);
        assert_eq!(page.slides[0].bounds, slots[0]);
        assert_eq!(page.slides[1].slide, c);
        let expected = if order == Order::AcrossThenDown {
            slots[1]
        } else {
            slots[2]
        };
        assert_eq!(page.slides[1].bounds, expected);
        assert_eq!(out.pages()[1].slides[0].bounds, slots[0]);
        let text = pdf(&out);
        assert_eq!(text.matches(&actual("456")).count(), 2);
        assert!(text.contains(&actual("1")) && text.contains(&actual("2")));
        for absent in ["EOC", "999", "789", "2026"] {
            assert!(!text.contains(&actual(absent)));
        }
        let image = out.image(0, 72, [255; 4], &mut || false).unwrap();
        assert_eq!(sample(&image, 0, 0), [247, 236, 200, 255]);
        let x = (expected.left_emu / EMU_PER_PT + 120) as u32;
        let y = (expected.top_emu / EMU_PER_PT + 60) as u32;
        assert_eq!(sample(&image, x, y), [30, 70, 180, 255]);
    }
}

#[test]
fn explicit_print_values_override_individual_fields_or_replace_the_complete_master() {
    let (mut model, [id]) = deck();
    model
        .record_paper_masters(notes_master(), SlidePaper::default())
        .unwrap();
    model.set_slide_notes(id, "123".into()).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut options = notes();
    options.master.header = "789".into();
    options.master.background = Some([230, 225, 250]);
    let mut out = Output::new(&snap, &[id], &mut fonts, &options).unwrap();
    assert_eq!(out.pages()[0].size, PAPER);
    let text = pdf(&out);
    assert!(!text.contains(&actual("EOC")));
    assert!(text.contains(&actual("789")));
    assert!(text.contains(&actual("456")));
    let image = out.image(0, 72, [255; 4], &mut || false).unwrap();
    assert_eq!(sample(&image, 0, 0), [230, 225, 250, 255]);
    options.override_master = true;
    options.master = Master::default();
    let out = Output::new(&snap, &[id], &mut fonts, &options).unwrap();
    assert_eq!(out.pages()[0].size, Master::default().paper);
    let text = pdf(&out);
    assert!(text.contains(&actual("123")));
    for missing in ["789", "EOC", "456", "13", "2026"] {
        assert!(!text.contains(&actual(missing)));
    }
}

#[test]
fn slide_master_fields_use_their_frame_in_both_outputs_and_local_visibility_removes_them() {
    let (mut model, [a, b]) = deck();
    let mut master = SlideMaster::default();
    for (index, kind, frame) in [
        (5, Footer, rect(12, 130, 120, 32)),
        (6, SlideNumber, rect(305, 130, 42, 32)),
    ] {
        let key = Placeholder {
            kind,
            index: Some(index),
        };
        let mut properties = BoxProperties::default();
        properties.paragraph.format.color_rgb = Some([220, 0, 0]);
        properties.paragraph.format.font_family = Some("EOC-Latn".into());
        properties.fill = Some(SlidePaint::Fill(Fill::Solid([230, 255, 205, 255])));
        master.layer.placeholders.insert(key, properties);
        master.layer.placeholder_frames.insert(key, frame);
        if kind == Footer {
            master.layer.placeholder_text.insert(key, "EOC".into());
        }
    }
    model
        .set_slide_design(SlideDesign {
            masters: BTreeMap::from([("1".into(), master)]),
            layouts: BTreeMap::from([(
                "1".into(),
                SlideLayout {
                    master: "1".into(),
                    ..SlideLayout::default()
                },
            )]),
            ..SlideDesign::default()
        })
        .unwrap();
    let mut page = PageDesign {
        layout: Some("1".into()),
        ..PageDesign::default()
    };
    model.set_page_design(a, page.clone()).unwrap();
    page.layer.show_footer = Some(false);
    page.layer.show_slide_number = Some(false);
    model.set_page_design(b, page).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut out = Output::new(&snap, &[a, b], &mut fonts, &Options::default()).unwrap();
    let text = pdf(&out);
    assert_eq!(text.matches(&actual("EOC")).count(), 1);
    assert_eq!(text.matches(&actual("13")).count(), 1);
    assert!(!text.contains(&actual("14")));
    assert!(!text.contains("/Subtype /Image"));
    let image = out.image(0, 72, [255; 4], &mut || false).unwrap();
    assert_eq!(sample(&image, 112, 140), [230, 255, 205, 255]);
    assert!(has_ink(&image, rect(12, 130, 120, 32), [220, 0, 0]));
    let hidden = out.image(1, 72, [255; 4], &mut || false).unwrap();
    assert!(hidden.rgba.iter().all(|&v| v == 255));
}

#[test]
fn notes_without_a_body_slot_continue_after_a_full_sheet_thumbnail() {
    let (mut model, [empty, annotated]) = deck();
    let bounds = rect(0, 0, 360, 180);
    let paper = SlidePaper {
        size: Some(SLIDE),
        fields: BTreeMap::from([(SlideImage, placeholder(bounds, "", [0; 3]))]),
        ..SlidePaper::default()
    };
    model
        .record_paper_masters(paper, SlidePaper::default())
        .unwrap();
    model.set_slide_notes(annotated, "123".into()).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let out = Output::new(&snap, &[empty, annotated], &mut fonts, &notes()).unwrap();
    let [first, second, continuation] = out.pages() else {
        panic!()
    };
    assert_eq!(first.slides[0].bounds, bounds);
    assert_eq!(second.slides[0].bounds, bounds);
    assert!(continuation.slides.is_empty());
    assert_eq!(continuation.continuation, Some(annotated));
    assert_eq!(pdf(&out).matches(&actual("123")).count(), 1);
}

#[test]
fn impossible_note_frames_refuse_printing_instead_of_truncating_or_looping() {
    for frame in [rect(10, 300, 120, 3), rect(420, 300, 100, 15)] {
        let (mut model, [id]) = deck();
        let mut paper = notes_master();
        paper.fields.get_mut(&Body).unwrap().frame = Some(frame);
        model
            .record_paper_masters(paper, SlidePaper::default())
            .unwrap();
        model.set_slide_notes(id, "123".into()).unwrap();
        let snap = snapshot(model);
        let mut fonts = fonts();
        assert!(matches!(
            Output::new(&snap, &[id], &mut fonts, &notes()),
            Err(Error::InvalidLayout)
        ));
        assert!(Output::new(&snap, &[id], &mut fonts, &Options::default()).is_ok());
    }
}

#[test]
fn a_local_slide_number_uses_the_deck_number_and_a_suppressed_one_has_no_ink() {
    let (mut model, [a, b]) = deck();
    for id in [a, b] {
        let object = model
            .insert_on_slide(
                id,
                Drawing {
                    left_emu: 8 * EMU_PER_PT,
                    top_emu: 8 * EMU_PER_PT,
                    width_emu: 100 * UNIT,
                    height_emu: 35 * UNIT,
                    shape: Shape::TextBox("999".into()),
                },
            )
            .unwrap();
        model
            .set_box_design(
                object,
                eoc_model::BoxDesign {
                    placeholder: Some(Placeholder {
                        kind: SlideNumber,
                        index: None,
                    }),
                    ..eoc_model::BoxDesign::default()
                },
            )
            .unwrap();
    }
    let mut local = PageDesign::default();
    local.layer.show_slide_number = Some(false);
    model.set_page_design(a, local).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut out = Output::new(&snap, &[b, a], &mut fonts, &Options::default()).unwrap();
    let text = pdf(&out);
    assert!(text.contains(&actual("14")));
    assert!(!text.contains(&actual("13")));
    assert!(!text.contains(&actual("999")));
    let visible = out.image(0, 72, [255; 4], &mut || false).unwrap();
    let hidden = out.image(1, 72, [255; 4], &mut || false).unwrap();
    assert!(visible.rgba.iter().any(|&v| v != 255));
    assert!(hidden.rgba.iter().all(|&v| v == 255));
}

#[test]
fn sideways_and_upright_sources_are_selectable_in_vertical_vector_output() {
    let (mut model, [slide]) = deck();
    let id = model
        .insert_on_slide(
            slide,
            Drawing {
                left_emu: 140 * EMU_PER_PT,
                top_emu: 20 * EMU_PER_PT,
                width_emu: 58 * UNIT,
                height_emu: 120 * UNIT,
                shape: Shape::TextBox("形A式".into()),
            },
        )
        .unwrap();
    let mut design = eoc_model::BoxDesign::default();
    design.properties.writing = Some(eoc_model::BoxWriting::EastAsianVertical);
    design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(1800);
    model.set_box_design(id, design).unwrap();
    let snap = snapshot(model);
    let mut faces = fonts();
    let mut out = Output::new(&snap, &[slide], &mut faces, &Options::default()).unwrap();
    let text = pdf(&out);
    assert!(!text.contains("/Subtype /Image"));
    let first = text.find(&actual("形")).unwrap();
    let second = text.find(&actual("A")).unwrap();
    let third = text.find(&actual("式")).unwrap();
    assert!(first < second && second < third);
    let image = out.image(0, 72, [255; 4], &mut || false).unwrap();
    assert!(has_ink(&image, rect(168, 20, 30, 60), [0; 3]));
}
