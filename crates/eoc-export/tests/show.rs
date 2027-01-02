#[path = "support/plain.rs"]
mod plain;
use eoc_export::show::{Error, Master, Mode, Options, Order, Output};
use eoc_model::{
    Comment, CommentReply, CommentTarget, CommentThread, Crop, Document, Drawing, DrawingStyle,
    Fill, MediaKind, MediaSource, Model, ObjectId, Picture, Segment, Shape, SlideId, SlideMedia,
    SlideObjectSettings, SlideSize, Snapshot, VectorPath,
};
use eoc_render::{ImagePage, decode_image, picture_data};
use eoc_text::Fonts;
use std::fmt::Write;

const INCH: u64 = 914_400;
const SIZE: SlideSize = SlideSize {
    width_emu: 8 * INCH,
    height_emu: 4 * INCH,
};
const RED: [u8; 4] = [203, 18, 47, 255];
const BLUE: [u8; 4] = [14, 83, 216, 255];

fn fonts() -> Fonts {
    let mut f = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        f.add_embedded(data.into()).unwrap();
    }
    f
}

fn deck<const N: usize>() -> (Model, [SlideId; N]) {
    let mut model = Model::default();
    let ids = std::array::from_fn(|_| model.begin_slide().unwrap());
    model.set_slide_size(SIZE).unwrap();
    (model, ids)
}

fn drawing(shape: Shape, x: u64, y: u64, w: u64, h: u64) -> Drawing {
    Drawing {
        left_emu: (x * INCH) as i64,
        top_emu: (y * INCH) as i64,
        width_emu: w * INCH,
        height_emu: h * INCH,
        shape,
    }
}

fn label(model: &mut Model, page: SlideId, value: &str) -> ObjectId {
    model
        .insert_on_slide(page, drawing(Shape::TextBox(value.into()), 1, 1, 6, 1))
        .unwrap()
}

fn solid(model: &mut Model, page: SlideId, drawing: Drawing, rgba: [u8; 4]) -> ObjectId {
    let id = model.insert_on_slide(page, drawing).unwrap();
    model
        .set_drawing_style(
            id,
            DrawingStyle {
                fill: Some(Fill::Solid(rgba)),
                ..Default::default()
            },
        )
        .unwrap();
    id
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn pdf(output: &Output<'_>) -> String {
    let bytes = plain::plain(&output.pdf(&mut || false).unwrap());
    assert!(bytes.starts_with(b"%PDF-1.7"));
    let pdf = String::from_utf8_lossy(&bytes).into_owned();
    assert!(pdf.contains(&format!("/Count {} >>", output.pages().len())));
    assert_eq!(pdf.matches("/Type /Page ").count(), output.pages().len());
    pdf
}

fn unicode(text: &str) -> String {
    let mut out = String::from("FEFF");
    for unit in text.encode_utf16() {
        write!(out, "{unit:04X}").unwrap();
    }
    out
}

fn sample(image: &ImagePage, x: u32, y: u32) -> [u8; 4] {
    let i = ((image.width * y + x) * 4) as usize;
    image.rgba[i..i + 4].try_into().unwrap()
}

#[test]
fn range_uses_only_visible_selected_content_and_rebinds_local_links() {
    let (mut model, [first, excluded, last]) = deck();
    let link = label(&mut model, first, "EOC");
    let outside = label(&mut model, last, "形式");
    label(&mut model, excluded, "初版往返校验文本");
    let hidden = label(&mut model, last, "形势");
    model
        .set_slide_object_settings(
            hidden,
            SlideObjectSettings {
                hidden: true,
                ..Default::default()
            },
        )
        .unwrap();
    model.set_slide_link(link, Some(last)).unwrap();
    model.set_slide_link(outside, Some(excluded)).unwrap();
    model
        .set_slide_notes(last, "初版往返校验文本".into())
        .unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let output = Output::new(&snap, &[last, first], &mut fonts, &Options::default()).unwrap();
    assert_eq!(output.pages().len(), 2);
    assert_eq!(output.pages()[0].slides[0].slide, last);
    assert_eq!(output.pages()[1].slides[0].slide, first);
    assert_eq!(output.pages()[1].size, SIZE);
    assert_eq!(output.omitted_links().collect::<Vec<_>>(), [outside]);
    let pdf = pdf(&output);
    assert_eq!(pdf.matches("/Subtype /Link").count(), 1);
    for field in [
        "/MediaBox [0 0 576 288]",
        "/StructTreeRoot",
        "/Outlines",
        "/ToUnicode",
        "/ActualText",
    ] {
        assert!(pdf.contains(field));
    }
    for value in ["EOC", "形式"] {
        assert!(pdf.contains(&unicode(value)));
    }
    for value in ["形势", "初版往返校验文本"] {
        assert!(!pdf.contains(&unicode(value)));
    }
    assert_eq!(snap.version(), output.snapshot().version());
}

#[test]
fn image_uses_slide_geometry_and_png_carries_rgba_density_and_srgb() {
    use eoc_model::{AnimationEffect, SlideAnimation, SlideTransition, TransitionEffect};
    let (mut model, [page]) = deck();
    let id = solid(&mut model, page, drawing(Shape::Rectangle, 1, 1, 4, 2), RED);
    let mut animation = SlideAnimation::new(id, AnimationEffect::FadeIn);
    animation.delay_ms = 1000;
    model.set_slide_animations(page, vec![animation]).unwrap();
    model
        .record_slide_transition(
            page,
            SlideTransition {
                effect: TransitionEffect::CoverLeft,
                duration_ms: Some(500),
                ..Default::default()
            },
        )
        .unwrap();
    solid(&mut model, page, drawing(Shape::Ellipse, 3, 1, 2, 2), BLUE);
    let unit = INCH as i64;
    let path = VectorPath {
        even_odd: true,
        segments: vec![
            Segment::Move([0, 0]),
            Segment::Line([unit, 0]),
            Segment::Line([0, unit]),
            Segment::Close,
        ],
    };
    solid(
        &mut model,
        page,
        drawing(Shape::Path(path), 6, 1, 1, 1),
        RED,
    );
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut out = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    let image = out.image(0, 48, [0; 4], &mut || false).unwrap();
    assert_eq!((image.width, image.height), (384, 192));
    assert_eq!(sample(&image, 0, 0), [0; 4]);
    assert_eq!(sample(&image, 96, 96), RED);
    assert_eq!(sample(&image, 192, 96), BLUE);
    assert_eq!(sample(&image, 300, 60), RED);
    assert_eq!(sample(&image, 328, 88), [0; 4]);
    let png = out.png(0, 48, [0; 4], &mut || false).unwrap();
    assert!(png.windows(5).any(|v| v == b"sRGB\0"));
    let density = png.windows(4).position(|v| v == b"pHYs").unwrap();
    assert_eq!(
        &png[density + 4..density + 13],
        &[0, 0, 7, 98, 0, 0, 7, 98, 1]
    );
    let decoded = decode_image(&png, 0).unwrap();
    assert_eq!(decoded.page.rgba, image.rgba);
    let white = out.image(0, 96, [255; 4], &mut || false).unwrap();
    assert_eq!((white.width, white.height), (768, 384));
    assert_eq!(sample(&white, 0, 0), [255; 4]);
    let pdf = pdf(&out);
    assert!(pdf.contains(" c\n") && pdf.contains("f*\n") && pdf.contains(" re\n"));
    assert!(!pdf.contains("/Subtype /Image"));
}

#[test]
fn page_breaks_and_column_order_apply_after_filtering_hidden_pages() {
    let (mut model, [a, b, c, d, e]) = deck();
    model.set_slide_hidden(d, true).unwrap();
    solid(&mut model, d, drawing(Shape::Rectangle, 0, 0, 8, 4), BLUE);
    label(&mut model, d, "EOC");
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut options = Options {
        mode: Mode::Handouts {
            per_page: 2,
            order: Order::AcrossThenDown,
        },
        ..Options::default()
    };
    let ids = [a, b, c, d, e];
    let out = Output::new(&snap, &ids, &mut fonts, &options).unwrap();
    assert_eq!(out.pages().len(), 2);
    assert_eq!(
        out.pages()[1]
            .slides
            .iter()
            .map(|s| s.slide)
            .collect::<Vec<_>>(),
        [c, e]
    );
    assert!(!pdf(&out).contains(&unicode("EOC")));
    options.mode = Mode::Handouts {
        per_page: 4,
        order: Order::DownThenAcross,
    };
    let out = Output::new(&snap, &[b, c], &mut fonts, &options).unwrap();
    assert_eq!(out.pages().len(), 1);
    let slots = &out.pages()[0].slides;
    assert_eq!(slots[0].bounds.left_emu, slots[1].bounds.left_emu);
    assert!(slots[0].bounds.top_emu < slots[1].bounds.top_emu);
    options.hidden = true;
    options.break_before.insert(b);
    options.mode = Mode::Handouts {
        per_page: 4,
        order: Order::AcrossThenDown,
    };
    let mut out = Output::new(&snap, &ids, &mut fonts, &options).unwrap();
    assert_eq!(out.pages().len(), 2);
    assert_eq!(out.pages()[0].slides.len(), 1);
    let slots = &out.pages()[1].slides;
    assert_eq!(slots.len(), 4);
    assert!(slots[0].bounds.left_emu < slots[1].bounds.left_emu);
    let pos = slots[2].bounds;
    assert_eq!(slots[2].slide, d);
    assert!(pdf(&out).contains(&unicode("EOC")));
    let x = (pos.left_emu as u64 + pos.width_emu / 2) * 32 / INCH;
    let y = (pos.top_emu as u64 + pos.height_emu / 2) * 32 / INCH;
    let image = out.image(1, 32, [255; 4], &mut || false).unwrap();
    assert_eq!(sample(&image, x as u32, y as u32), BLUE);
    options.mode = Mode::Handouts {
        per_page: 5,
        order: Order::DownThenAcross,
    };
    assert!(matches!(
        Output::new(&snap, &ids, &mut fonts, &options),
        Err(Error::InvalidLayout)
    ));
}

#[test]
fn review_and_speaker_text_are_independent_and_long_notes_continue_on_new_pages() {
    let (mut model, [id, other]) = deck();
    model
        .record_comment(
            Comment {
                target: CommentTarget::Slide {
                    slide: id,
                    x_emu: 12700,
                    y_emu: 9525,
                },
                author: "EOC".into(),
                text: "形式".into(),
                created_unix_ms: 1_714_000_000_999,
            },
            CommentThread {
                resolved: false,
                replies: vec![CommentReply {
                    parent: None,
                    author: "EOC".into(),
                    text: "形势".into(),
                    created_unix_ms: 1_714_000_001_000,
                }],
            },
        )
        .unwrap();
    model
        .set_slide_notes(id, "初版往返校验文本".into())
        .unwrap();
    model.set_slide_notes(other, "99999".into()).unwrap();
    let document = Document::new(model).unwrap();
    let snap = document.snapshot().unwrap();
    let mut fonts = fonts();
    let mut options = Options::default();
    let output = Output::new(&snap, &[id], &mut fonts, &options).unwrap();
    let plain = pdf(&output);
    assert!(!plain.contains("/ActualText"));
    options.comments = true;
    let mut output = Output::new(&snap, &[id], &mut fonts, &options).unwrap();
    let reviewed = pdf(&output);
    for value in ["EOC", "形式", "形势"] {
        assert!(reviewed.contains(&unicode(value)));
    }
    assert!(!reviewed.contains(&unicode("初版往返校验文本")));
    let reviewed = output.image(0, 48, [255; 4], &mut || false).unwrap();
    assert!(
        reviewed
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p != &[255; 4])
    );
    options.comments = false;
    options.mode = Mode::Notes;
    options.master = Master {
        header: "EOC".into(),
        footer: "123".into(),
        number_pages: true,
        ..Default::default()
    };
    let output = Output::new(&snap, &[id], &mut fonts, &options).unwrap();
    let notes = pdf(&output);
    for value in ["初版往返校验文本", "EOC", "123 1"] {
        assert!(notes.contains(&unicode(value)));
    }
    let start = notes.find(&unicode("EOC")).unwrap();
    let body = notes.find(&unicode("初版往返校验文本")).unwrap();
    let end = notes.find(&unicode("123 1")).unwrap();
    assert!(start < body && body < end);
    for value in ["形式", "形势", "99999"] {
        assert!(!notes.contains(&unicode(value)));
    }
    let updated = document
        .edit(snap.version(), |tx| {
            tx.set_slide_notes(id, ["形式"; 160].join("\n"))
        })
        .unwrap();
    assert_eq!(pdf(&output), notes);
    let mut output = Output::new(&updated, &[id], &mut fonts, &options).unwrap();
    assert!(output.pages().len() > 1);
    for page in &output.pages()[1..] {
        assert_eq!(page.continuation, Some(id));
        assert!(page.slides.is_empty());
        assert_eq!(page.size, options.master.paper);
    }
    let last = output.pages().len() - 1;
    let image = output.image(last, 48, [255; 4], &mut || false).unwrap();
    assert!(image.rgba.iter().any(|&b| b != 255));
    let long = pdf(&output);
    assert_eq!(long.matches(&unicode("形式")).count(), 160);
    assert!(long.contains(&unicode(&format!("123 {}", last + 1))));
}

fn poster(fonts: &mut Fonts) -> Picture {
    let (mut model, [page]) = deck();
    solid(&mut model, page, drawing(Shape::Rectangle, 0, 0, 4, 4), RED);
    solid(
        &mut model,
        page,
        drawing(Shape::Rectangle, 4, 0, 4, 4),
        BLUE,
    );
    let source = snapshot(model);
    let mut out = Output::new(&source, &[page], fonts, &Options::default()).unwrap();
    let bytes = out.png(0, 1, [0; 4], &mut || false).unwrap();
    Picture {
        data: picture_data(bytes.into()).unwrap(),
        crop: Crop::new(50_000, 0, 0, 0).unwrap(),
        alt_text: "初版往返校验文本".into(),
    }
}

#[test]
fn video_keeps_only_pixels_in_the_visible_poster_crop_and_never_opens_its_source() {
    let (mut model, [page, missing]) = deck();
    let mut fonts = fonts();
    let media = SlideMedia::new(
        MediaKind::Video,
        MediaSource::local("../EOC.mp4".into()).unwrap(),
    );
    let picture = poster(&mut fonts);
    model
        .insert_slide_media(
            page,
            drawing(Shape::Picture(picture), 2, 1, 4, 2),
            media.clone(),
        )
        .unwrap();
    let object = model
        .insert_slide_media(missing, drawing(Shape::Rectangle, 1, 1, 2, 2), media)
        .unwrap();
    let snap = snapshot(model);
    let mut out = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    let image = out.image(0, 48, [0; 4], &mut || false).unwrap();
    assert_eq!(sample(&image, 0, 0), [0; 4]);
    // A picture file of PowerPoint shows 37 % of what lies behind a cut so close beside it.
    let cut = sample(&image, 102, 55);
    for (channel, (red, blue)) in cut.iter().zip(RED.iter().zip(BLUE)) {
        let wanted = f64::from(*red) * 0.37 + f64::from(blue) * 0.63;
        assert!((f64::from(*channel) - wanted).abs() <= 3., "{cut:?}");
    }
    assert_eq!(sample(&image, 285, 141), BLUE);
    let pdf = plain::plain(&out.pdf(&mut || false).unwrap());
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Subtype /Image /Width 4 /Height 4"));
    assert!(pdf.windows(6).any(|v| v == [14, 83, 216, 14, 83, 216]));
    assert!(!pdf.windows(3).any(|v| v == &RED[..3]));
    for value in ["../EOC.mp4", "初版往返校验文本"] {
        assert!(!text.contains(value) && !text.contains(&unicode(value)));
    }
    assert!(
        matches!(Output::new(&snap,&[missing],&mut fonts,&Options::default()),
        Err(Error::MissingPoster(id)) if id==object)
    );
}

#[test]
fn invalid_ranges_limits_and_mid_operation_cancellation_allow_retry() {
    let (mut model, [a, b]) = deck();
    label(&mut model, a, "EOC");
    model.set_slide_hidden(b, true).unwrap();
    let snap = snapshot(model);
    let options = Options::default();
    let mut fonts = fonts();
    let foreign = Model::default().begin_slide().unwrap();
    assert!(matches!(
        Output::new(&snap, &[a, a], &mut fonts, &options),
        Err(Error::InvalidRange)
    ));
    assert!(matches!(
        Output::new(&snap, &[b], &mut fonts, &options),
        Err(Error::EmptyRange)
    ));
    assert!(matches!(
        Output::new(&snap, &[foreign], &mut fonts, &options),
        Err(Error::Model(_))
    ));
    assert!(matches!(
        Output::new_until(&snap, &[a], &mut fonts, &options, &mut || true),
        Err(Error::Cancelled)
    ));
    let mut out = Output::new(&snap, &[a], &mut fonts, &options).unwrap();
    assert!(matches!(
        out.image(1, 48, [0; 4], &mut || false),
        Err(Error::InvalidRange)
    ));
    assert!(matches!(
        out.image(0, 0, [0; 4], &mut || false),
        Err(Error::InvalidResolution)
    ));
    assert!(matches!(
        out.image(0, u32::MAX, [0; 4], &mut || false),
        Err(Error::Limit)
    ));
    let mut calls = 0;
    assert_eq!(
        out.pdf(&mut || {
            calls += 1;
            calls == 5
        }),
        Err(Error::Cancelled)
    );
    assert!(pdf(&out).contains(&unicode("EOC")));
    let mut calls = 0;
    assert_eq!(
        out.png(0, 48, [0; 4], &mut || {
            calls += 1;
            calls == 5
        }),
        Err(Error::Cancelled)
    );
    let png = out.png(0, 48, [0; 4], &mut || false).unwrap();
    assert!(
        decode_image(&png, 0)
            .unwrap()
            .page
            .rgba
            .iter()
            .any(|&v| v != 0)
    );
}

#[test]
fn master_and_layout_paints_survive_page_overrides_and_export_as_native_shadings() {
    use eoc_model::{
        BoxProperties, ColorStop, PageDesign, SlideDesign, SlideLayer, SlideLayout, SlideMaster,
        SlidePaint,
    };
    let (mut model, [a, b]) = deck();
    let stops = vec![
        ColorStop {
            offset: 0,
            rgba: RED,
        },
        ColorStop {
            offset: 50_000,
            rgba: [255; 4],
        },
        ColorStop {
            offset: 100_000,
            rgba: BLUE,
        },
    ];
    let gradient = Fill::Linear {
        angle: 0,
        stops: stops.clone(),
    };
    let master = SlideMaster {
        layer: SlideLayer {
            background: Some(SlidePaint::Fill(gradient)),
            ..Default::default()
        },
        ..Default::default()
    };
    let layout = SlideLayout {
        master: "EOC".into(),
        layer: SlideLayer {
            text: BoxProperties {
                fill: Some(SlidePaint::Fill(Fill::Solid(BLUE))),
                ..Default::default()
            },
            ..Default::default()
        },
    };
    model
        .set_slide_design(SlideDesign {
            masters: [("EOC".into(), master)].into(),
            layouts: [("1".into(), layout)].into(),
            ..Default::default()
        })
        .unwrap();
    model
        .set_page_design(
            a,
            PageDesign {
                layout: Some("1".into()),
                ..Default::default()
            },
        )
        .unwrap();
    model
        .set_page_design(
            b,
            PageDesign {
                layout: Some("1".into()),
                layer: SlideLayer {
                    background: Some(SlidePaint::Fill(Fill::Radial {
                        center: [4 * INCH as i64, 2 * INCH as i64],
                        radius_emu: INCH,
                        stops,
                    })),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap();
    label(&mut model, a, "EOC");
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[a, b], &mut fonts, &Options::default()).unwrap();
    let linear = output.image(0, 40, [0; 4], &mut || false).unwrap();
    assert_eq!(sample(&linear, 240, 64), BLUE);
    let left = sample(&linear, 1, 0);
    let middle = sample(&linear, 160, 0);
    let right = sample(&linear, 318, 0);
    assert!(left[0] > left[2] && right[2] > right[0]);
    assert!(middle[..3].iter().all(|&v| v >= 250));
    let radial = output.image(1, 40, [0; 4], &mut || false).unwrap();
    assert_eq!(sample(&radial, 0, 0), BLUE);
    assert!(sample(&radial, 160, 80)[0] > 190);
    let pdf = pdf(&output);
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("/ShadingType 3"));
    assert!(pdf.contains("/Bounds [ 0.5 ]") && pdf.contains("/FunctionType 3"));
    assert!(!pdf.contains("/Subtype /Image"));
}

#[test]
fn a_pattern_starts_at_the_corner_of_the_slide_and_does_not_turn_with_its_shape() {
    use eoc_model::{PageDesign, SlideLayer, SlidePaint};
    let (mut model, [page]) = deck();
    let rows = [0xC1, 0xE0, 0x70, 0x38, 0x1C, 0x0E, 0x07, 0x83];
    let dot = 9_525;
    let pattern = Fill::Pattern {
        rows,
        foreground: RED,
        background: BLUE,
        unit_emu: dot,
    };
    let design = PageDesign {
        layer: SlideLayer {
            background: Some(SlidePaint::Fill(pattern.clone())),
            ..Default::default()
        },
        ..Default::default()
    };
    model.set_page_design(page, design).unwrap();
    // Three and five dots off the grid of the tiles, and a quarter turn.
    let mut shape = drawing(Shape::Rectangle, 1, 1, 2, 2);
    shape.left_emu += 3 * dot as i64;
    shape.top_emu += 5 * dot as i64;
    let id = model.insert_on_slide(page, shape).unwrap();
    let style = DrawingStyle {
        fill: Some(pattern),
        angle: 90 * 60_000,
        ..Default::default()
    };
    model.set_drawing_style(id, style).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
    for (x, y) in (0..image.width).flat_map(|x| (0..image.height).map(move |y| (x, y))) {
        let inked = rows[y as usize % 8] & (128 >> (x % 8)) != 0;
        assert_eq!(
            sample(&image, x, y),
            if inked { RED } else { BLUE },
            "{x} {y}"
        );
    }
    // Three pixels for two dots: the one in the middle shows half of each.
    let fine = output.image(0, 144, [0; 4], &mut || false).unwrap();
    assert_eq!(sample(&fine, 2, 0), RED);
    let half: [u8; 4] =
        std::array::from_fn(|i| (u16::from(RED[i]) + u16::from(BLUE[i])).div_ceil(2) as u8);
    assert_eq!(sample(&fine, 10, 0), half);
    let pdf = pdf(&output);
    assert_eq!(pdf.matches("/PatternType 1").count(), 2);
    assert_eq!(pdf.matches("/Matrix [0.75 0 0 -0.75 0 288]").count(), 2);
}

#[test]
fn tiles_are_one_pattern_that_turns_with_its_shape_and_all_uses_share_one_picture() {
    use eoc_model::{PictureCover, PictureFill, PictureTiles};
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="2" height="2" fill="#f00"/><rect x="2" width="2" height="1" fill="#00f"/></svg>"##;
    let data = picture_data(svg.as_slice().into()).unwrap();
    let pt = eoc_model::EMU_PER_PT;
    let tiled = PictureFill {
        data: data.clone(),
        crop: [0; 4],
        alpha: 255,
        upright: false,
        cover: PictureCover::Tiled(PictureTiles {
            size_emu: [36 * pt as u64, 18 * pt as u64],
            offset_emu: [5 * pt, -pt],
            anchor: [0; 2],
            mirrored: [true, false],
        }),
    };
    let upright = PictureFill {
        upright: true,
        ..tiled.clone()
    };
    let stretched = PictureFill {
        cover: PictureCover::Stretched([0; 4]),
        ..tiled.clone()
    };
    let cut = PictureFill {
        crop: [25_000, 0, 0, 0],
        ..stretched.clone()
    };
    let written = |fills: &[(&PictureFill, i32)]| {
        let (mut model, [page]) = deck();
        for &(fill, turns) in fills {
            let id = model
                .insert_on_slide(page, drawing(Shape::Rectangle, 1, 1, 2, 2))
                .unwrap();
            let style = DrawingStyle {
                fill: Some(Fill::Picture(fill.clone().into())),
                angle: turns * 90 * 60_000,
                ..Default::default()
            };
            model.set_drawing_style(id, style).unwrap();
        }
        let picture = Shape::Picture(Picture {
            data: data.clone(),
            crop: Crop::default(),
            alt_text: String::new(),
        });
        model
            .insert_on_slide(page, drawing(picture, 4, 1, 2, 1))
            .unwrap();
        let snap = snapshot(model);
        let mut fonts = fonts();
        let output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
        pdf(&output)
    };
    let whole = written(&[(&tiled, 0), (&tiled, 1), (&upright, 1), (&stretched, 0)]);
    // The picture and the mask of its clear quarter.
    assert_eq!(whole.matches("/Subtype /Image").count(), 2);
    assert_eq!(whole.matches("/Width 4 /Height 2").count(), 2);
    assert_eq!(whole.matches("/PatternType 1").count(), 3);
    assert_eq!(
        whole
            .matches("/BBox [0 0 72 18] /XStep 72 /YStep 18")
            .count(),
        3
    );
    // A tile and its mirrored neighbor.
    assert_eq!(whole.matches("\n36 0 0 -18 0 18 cm\n").count(), 3);
    assert_eq!(whole.matches("\n-36 0 0 -18 72 18 cm\n").count(), 3);
    assert_eq!(whole.matches("/Matrix [1 0 0 -1 77 217]").count(), 2);
    assert_eq!(whole.matches("/Matrix [0 -1 -1 0 217 211]").count(), 1);
    let both = written(&[(&cut, 0), (&stretched, 0)]);
    assert_eq!(both.matches("/Width 3 /Height 2").count(), 2);
    assert_eq!(both.matches("/Width 4 /Height 2").count(), 2);
}

#[test]
fn gradients_from_the_inside_reach_the_picture_and_the_pdf() {
    use eoc_model::{CenterForm, ColorStop};
    for (form, kind, shadings) in [
        (CenterForm::Circle, 3, 1),
        (CenterForm::Ellipse, 3, 1),
        (CenterForm::Rectangle, 2, 4),
    ] {
        let (mut model, [page]) = deck();
        let fill = Fill::Center {
            form,
            focus: [50_000; 4],
            area: [0; 4],
            // Three different colors mix evenly.
            stops: [
                (0, [0, 0, 0, 255]),
                (50_000, [100, 0, 50, 255]),
                (100_000, [200, 0, 100, 255]),
            ]
            .map(|(offset, rgba)| ColorStop { offset, rgba })
            .into(),
        };
        solid(
            &mut model,
            page,
            drawing(Shape::Rectangle, 1, 1, 4, 2),
            BLUE,
        );
        let id = model.page_objects().unwrap()[&page][0];
        let style = DrawingStyle {
            fill: Some(fill),
            ..Default::default()
        };
        model.set_drawing_style(id, style).unwrap();
        let snap = snapshot(model);
        let mut fonts = fonts();
        let mut output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
        let image = output.image(0, 40, [255; 4], &mut || false).unwrap();
        let red = |x: u32, y: u32| sample(&image, 40 + x, 40 + y)[0];
        assert!(red(80, 40) < 6, "{form:?}");
        // Halfway to the right edge: half of the way, or a share of half the diagonal.
        let half = if form == CenterForm::Circle { 89 } else { 100 };
        assert!(red(120, 40).abs_diff(half) < 4, "{form:?} {}", red(120, 40));
        let pdf = pdf(&output);
        let count = pdf.matches(&format!("/ShadingType {kind}")).count();
        assert_eq!(count, shadings, "{form:?}");
    }
}

#[test]
fn a_text_box_is_painted_in_its_outline_and_its_text_keeps_to_the_area_for_text() {
    use eoc_model::{Form, FormPath, FormShade, FormStep, Object, Operand};
    let (mut model, [page]) = deck();
    let id = label(&mut model, page, "EOC");
    let mut form = Form::default();
    let [l, t, r, b, hc, vc] =
        ["l", "t", "r", "b", "hc", "vc"].map(|name| form.operand(name).unwrap());
    let corners = |points: [[Operand; 2]; 3]| {
        let [first, rest @ ..] = points;
        let lines = rest.into_iter().map(FormStep::Line);
        std::iter::once(FormStep::Move(first))
            .chain(lines)
            .chain([FormStep::Close])
            .collect()
    };
    // The lower left half, with a darker triangle in the corner.
    form.paths = vec![
        FormPath {
            steps: corners([[l, t], [r, b], [l, b]]),
            ..Default::default()
        },
        FormPath {
            shade: FormShade::Darken,
            steps: corners([[l, vc], [hc, b], [l, b]]),
            ..Default::default()
        },
    ];
    let inset = |form: &Form, model: &mut Model| {
        let style = DrawingStyle {
            fill: Some(Fill::Solid(BLUE)),
            form: Some(std::sync::Arc::new(form.clone())),
            ..Default::default()
        };
        model.set_drawing_style(id, style).unwrap();
        let mut fonts = fonts();
        let content = model.presented_box(id).unwrap();
        let layout = eoc_render::layout_slide_text(&mut fonts, &content).unwrap();
        layout.lines[0].x
    };
    let whole = inset(&form, &mut model);
    form.text = Some([hc, t, r, b]);
    let half = inset(&form, &mut model);
    let Object::Drawing(frame) = model.object(id).unwrap().clone() else {
        panic!()
    };
    assert_eq!(half - whole, frame.width_emu as i64 / 2);
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 40, [255; 4], &mut || false).unwrap();
    let pixel = |x: f64, y: f64| {
        let at = |start: i64, size: u64, part: f64| {
            ((start as f64 + size as f64 * part) / INCH as f64 * 40.) as u32
        };
        sample(
            &image,
            at(frame.left_emu, frame.width_emu, x),
            at(frame.top_emu, frame.height_emu, y),
        )
    };
    assert_eq!(pixel(0.9, 0.1), [255; 4]);
    assert_eq!(pixel(0.1, 0.4), BLUE);
    assert_eq!(pixel(0.05, 0.9), [8, 50, 130, 255]);
    let pdf = pdf(&output);
    // The letters are filled outlines too, but only shapes are marked as decoration.
    assert_eq!(pdf.matches("h\nf\nQ\nEMC\n").count(), 2);
}

#[test]
fn group_members_print_outside_their_group_and_unsupported_selected_objects_fail_closed() {
    use eoc_model::{DiagnosticKind, Location, SlideRect};
    let (mut model, [reaching, unknown, good]) = deck();
    let text = label(&mut model, reaching, "形势");
    let group = model
        .insert_on_slide(reaching, drawing(Shape::Group(vec![text]), 0, 0, 4, 2))
        .unwrap();
    model
        .set_slide_object_settings(
            group,
            SlideObjectSettings {
                child_space: Some(SlideRect {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 4 * INCH,
                    height_emu: 2 * INCH,
                }),
                ..Default::default()
            },
        )
        .unwrap();
    model
        .report_slide(
            unknown,
            DiagnosticKind::UnsupportedObject,
            Location::Source {
                part: "content.xml".into(),
                bytes: 0..5,
                object: None,
            },
        )
        .unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    // PowerPoint shows all of a member that reaches beyond the frame of its group.
    let out = Output::new(&snap, &[reaching], &mut fonts, &Options::default()).unwrap();
    assert!(pdf(&out).contains(&unicode("形势")));
    assert!(
        matches!(Output::new(&snap,&[unknown],&mut fonts,&Options::default()),
        Err(Error::UnsupportedSlide(value)) if value==unknown)
    );
    let out = Output::new(&snap, &[good], &mut fonts, &Options::default()).unwrap();
    assert!(!pdf(&out).contains(&unicode("形势")));
}

#[test]
fn external_and_invalid_actions_are_reported_once_only_for_the_visible_range() {
    use eoc_model::{DiagnosticKind, Location};
    let (mut model, [selected, other]) = deck();
    let first = solid(
        &mut model,
        selected,
        drawing(Shape::Rectangle, 0, 1, 1, 1),
        BLUE,
    );
    let second = label(&mut model, selected, "EOC");
    let third = label(&mut model, other, "形式");
    let fourth = label(&mut model, selected, "形势");
    model
        .set_slide_object_settings(
            fourth,
            SlideObjectSettings {
                hidden: true,
                ..Default::default()
            },
        )
        .unwrap();
    for id in [first, third, fourth] {
        model
            .report(DiagnosticKind::ExternalReference, Location::Object(id))
            .unwrap();
    }
    for id in [first, second] {
        model
            .report(DiagnosticKind::InvalidAction, Location::Object(id))
            .unwrap();
    }
    let snap = snapshot(model);
    let mut fonts = fonts();
    let out = Output::new(&snap, &[selected], &mut fonts, &Options::default()).unwrap();
    assert_eq!(out.omitted_links().collect::<Vec<_>>(), [first, second]);
    let pdf = pdf(&out);
    for action in ["/URI", "/JavaScript", "/Launch", "/Subtype /Link"] {
        assert!(!pdf.contains(action));
    }
}

#[test]
fn fallback_uses_the_real_face_and_reports_the_source_bytes_after_selection() {
    use eoc_model::Format;
    use eoc_text::FontIssueKind;
    let (mut model, [page, other]) = deck();
    let id = label(&mut model, page, "EOC");
    let hidden = label(&mut model, other, "形式");
    model
        .set_text_format(
            id,
            0..3,
            Format {
                font_family: Some("EOC-Hans".into()),
                color_rgb: Some([255, 0, 0]),
                ..Format::default()
            },
        )
        .unwrap();
    model
        .set_text_format(
            hidden,
            0.."形式".len(),
            Format {
                font_family: Some("EOC-Latn".into()),
                ..Format::default()
            },
        )
        .unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    assert_eq!(output.font_issues().len(), 1);
    let issue = &output.font_issues()[0];
    assert_eq!(issue.kind, FontIssueKind::MissingGlyph);
    assert_eq!(issue.bytes, 0..3);
    assert_eq!(issue.requested.as_deref(), Some("EOC-Hans"));
    let used = issue.used;
    let pdf = pdf(&output);
    assert!(pdf.contains("1 0 0 rg") && pdf.contains(&unicode("EOC")));
    assert!(fonts.covers(used, 'E').unwrap());
    assert!(!fonts.covers(used, '形').unwrap());
}

#[test]
fn reopened_native_decks_export_only_the_requested_static_content_and_notes() {
    use eoc_io::{Conformance, FileFormat, OdfVersion, Package};
    for format in [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_3),
        FileFormat::Odp(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4Extended),
    ] {
        let (package, document) = Package::create(format).unwrap();
        let before = document.snapshot().unwrap();
        let page = before.model().slides()[0];
        let changed = document
            .edit(before.version(), |tx| {
                tx.set_slide_size(SIZE)?;
                tx.insert_on_slide(page, drawing(Shape::TextBox("EOC".into()), 1, 1, 6, 1))?;
                tx.set_slide_notes(page, "形式".into())?;
                let private = tx.insert_slide(1)?;
                tx.insert_on_slide(
                    private,
                    drawing(Shape::TextBox("初版往返校验文本".into()), 1, 1, 6, 1),
                )?;
                tx.set_slide_notes(private, "形势".into())?;
                tx.set_slide_hidden(private, true)
            })
            .unwrap();
        let bytes = package.encode(&changed).unwrap();
        let (_, reopened) = Package::open(&bytes).unwrap();
        let snap = reopened.snapshot().unwrap();
        let slides = snap.model().slides();
        assert_eq!(slides.len(), 2);
        let mut fonts = fonts();
        let mut normal = Output::new(&snap, slides, &mut fonts, &Options::default()).unwrap();
        assert_eq!(normal.pages().len(), 1);
        let image = normal.image(0, 72, [255; 4], &mut || false).unwrap();
        assert_eq!((image.width, image.height), (576, 288));
        assert!(image.rgba.iter().any(|&v| v != 255));
        let plain = pdf(&normal);
        assert!(plain.contains(&unicode("EOC")));
        assert!(!plain.contains(&unicode("形式")));
        let options = Options {
            mode: Mode::Notes,
            ..Default::default()
        };
        let notes = Output::new(&snap, slides, &mut fonts, &options).unwrap();
        let speaker = pdf(&notes);
        assert!(speaker.contains(&unicode("形式")));
        for value in ["初版往返校验文本", "形势"] {
            assert!(!plain.contains(&unicode(value)) && !speaker.contains(&unicode(value)));
        }
        assert_eq!(reopened.snapshot().unwrap().version(), snap.version());
    }
}

#[test]
fn blanks_that_hang_past_the_frame_do_not_stop_the_output() {
    let (mut model, [page]) = deck();
    label(&mut model, page, &format!("A{}A", " ".repeat(400)));
    let snap = snapshot(model);
    let mut fonts = fonts();
    let output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    assert_eq!(output.pages().len(), 1);
}

#[test]
fn text_below_its_box_is_drawn_and_named_unless_the_file_clips_it() {
    let build = |overflow| {
        let (mut model, [page]) = deck();
        let id = label(&mut model, page, "EOC\nEOC\nEOC\nEOC\nEOC\nEOC");
        label(&mut model, page, "EOC");
        let mut design = eoc_model::BoxDesign::default();
        design.properties.vertical_overflow = overflow;
        model.set_box_design(id, design).unwrap();
        (snapshot(model), page, id)
    };
    let mut fonts = fonts();
    let (snap, page, id) = build(None);
    let mut output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    assert_eq!(output.overflowing_text().collect::<Vec<_>>(), [id]);
    assert!(pdf(&output).contains(&unicode("EOC")));
    // The box ends at 144 px. Six lines of 18 pt end at 72 + 6 x 21.6 px.
    let image = output.image(0, 72, [255; 4], &mut || false).unwrap();
    let ink = |rows: std::ops::Range<u32>| {
        rows.flat_map(|y| (72..200).map(move |x| (x, y)))
            .any(|(x, y)| sample(&image, x, y) != [255; 4])
    };
    assert!(ink(150..200));
    assert!(!ink(205..288));
    let (snap, page, id) = build(Some(eoc_model::BoxOverflow::Clip));
    assert!(matches!(
        Output::new(&snap, &[page], &mut fonts, &Options::default()),
        Err(Error::TextOverflow(object)) if object == id
    ));
}

/// PowerPoint 16.0.20625.20254 draws an empty box for U+0378, U+E0FFF and U+E123 in slide text.
#[test]
fn a_character_that_no_font_has_is_drawn_as_a_box_and_reported() {
    let (mut model, [page]) = deck();
    label(&mut model, page, "\u{378}\u{378}\u{378}");
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut output = Output::new(&snap, &[page], &mut fonts, &Options::default()).unwrap();
    let issues = output.font_issues();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].kind, eoc_text::FontIssueKind::MissingGlyph);
    assert_eq!(issues[0].bytes, 0..6);
    pdf(&output);
    let image = output.image(0, 72, [255; 4], &mut || false).unwrap();
    assert!(image.rgba.as_chunks::<4>().0.iter().any(|p| p != &[255; 4]));
}

#[test]
fn an_effect_that_cannot_be_played_does_not_stop_still_pages() {
    use eoc_model::{DiagnosticKind, Location};
    let source = || Location::Source {
        part: "ppt/slides/slide1.xml".into(),
        bytes: 0..5,
        object: None,
    };
    let (mut model, [animated, unread, other]) = deck();
    label(&mut model, animated, "EOC");
    for (slide, effect) in [(animated, "emph 27"), (other, "exit 3")] {
        model.report_slide_effect(slide, source(), effect).unwrap();
    }
    model
        .report_slide(unread, DiagnosticKind::UnsupportedObject, source())
        .unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let output = Output::new(&snap, &[animated], &mut fonts, &Options::default()).unwrap();
    assert!(pdf(&output).contains(&unicode("EOC")));
    let named: Vec<_> = output.unfinished().map(|d| d.effect.as_deref()).collect();
    assert_eq!(named, [Some("emph 27")]);
    assert!(matches!(
        Output::new(&snap, &[unread], &mut fonts, &Options::default()),
        Err(Error::UnsupportedSlide(slide)) if slide == unread
    ));
}

#[test]
fn source_that_is_not_on_the_slide_stops_only_the_output_that_would_print_it() {
    use eoc_model::{Impact, Location};
    let (mut model, [silent, noted, _]) = deck();
    for (page, impact) in [
        (silent, Impact::NotOnSlide),
        (noted, Impact::NotesIncomplete),
    ] {
        let location = Location::Source {
            part: "ppt/slides/slide1.xml".into(),
            bytes: 0..5,
            object: None,
        };
        model.report_off_slide(page, location, impact).unwrap();
    }
    let shape = drawing(Shape::Rectangle, 1, 1, 1, 1);
    let sounding = solid(&mut model, silent, shape, BLUE);
    let on = |page| {
        let location = Location::Source {
            part: "ppt/slides/slide1.xml".into(),
            bytes: 7..9,
            object: Some(sounding),
        };
        (page, location, Impact::NotOnSlide)
    };
    let (page, location, impact) = on(noted);
    assert!(model.report_off_slide(page, location, impact).is_err());
    let (page, location, impact) = on(silent);
    model.report_off_slide(page, location, impact).unwrap();
    let snap = snapshot(model);
    let mut fonts = fonts();
    let mut try_with = |page, options: &Options| {
        Output::new(&snap, &[page], &mut fonts, options).map(|output| output.unfinished().count())
    };
    let notes = Options {
        mode: Mode::Notes,
        ..Options::default()
    };
    let comments = Options {
        comments: true,
        ..Options::default()
    };
    for options in [&Options::default(), &notes, &comments] {
        assert_eq!(try_with(silent, options), Ok(0));
    }
    assert_eq!(try_with(noted, &Options::default()), Ok(0));
    for options in [&notes, &comments] {
        assert_eq!(
            try_with(noted, options),
            Err(Error::UnsupportedSlide(noted))
        );
    }
}
