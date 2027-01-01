use super::*;
use crate::PdfOptions;
use eoc_doc::WrapRect;
use eoc_model::{Document, Drawing, EMU_PER_PT, Snapshot};
use eoc_render::picture_data;
const PT: i64 = EMU_PER_PT;

const QUARTER: i32 = 90 * 60_000;
const SVG:&[u8]=br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2">
    <rect width="1" height="1" fill="#ff0000"/><rect x="1" width="1" height="1" fill="#00ff00"/>
    <rect x="2" width="1" height="1" fill="#0000ff"/><rect x="3" width="1" height="1" fill="#ffffff"/>
    <rect y="1" width="1" height="1" fill="#00ffff"/><rect x="1" y="1" width="1" height="1" fill="#ff00ff"/>
    <rect x="2" y="1" width="1" height="1" fill="#ffff00"/><rect x="3" y="1" width="1" height="1" fill="#000000"/>
    </svg>"##;

fn sample(style: DrawingStyle, crop: Crop, x: i64, y: i64) -> (Snapshot, OutputPage) {
    let mut model = Model::default();
    let (width, height) = (40 * PT, 20 * PT);
    let object = model
        .insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: width as u64,
            height_emu: height as u64,
            shape: Shape::Picture(Picture {
                data: picture_data(SVG.into()).unwrap(),
                crop,
                alt_text: "EOC".into(),
            }),
        }))
        .unwrap();
    let (cos, sin) = Rotation::new(style.angle).apply(1., 0., 0., 0.);
    model.set_drawing_style(object, style).unwrap();
    let half_width = ((width as f64 * cos.abs() + height as f64 * sin.abs()) * 0.5).ceil() as i64;
    let half_height = ((height as f64 * cos.abs() + width as f64 * sin.abs()) * 0.5).ceil() as i64;
    let (x, y) = (x * PT, y * PT);
    let (cx, cy) = (x + width / 2, y + height / 2);
    let image = PrintedImage {
        object,
        x,
        y,
        width,
        height,
        behind: false,
        repeated: false,
        bounds: WrapRect {
            left: cx - half_width,
            right: cx + half_width,
            top: cy - half_height,
            bottom: cy + half_height,
        },
    };
    let page = OutputPage {
        physical: 1,
        section: None,
        in_section: 1,
        displayed: "1".into(),
        parity_blank: false,
        width: 100 * PT,
        height: 100 * PT,
        images: vec![image].into(),
        overflow: Default::default(),
        flow: Default::default(),
        unread: Default::default(),
        fragments: Default::default(),
        review_area: None,
        balloons: Default::default(),
        lines: Default::default(),
        rects: Default::default(),
        equations: Default::default(),
        unfinished: Default::default(),
        marker_printer_fallbacks: Default::default(),
    };
    (Document::new(model).unwrap().snapshot().unwrap(), page)
}

fn encode(snapshot: &Snapshot, page: &OutputPage) -> Result<Vec<u8>> {
    super::super::tracked(|uses| {
        super::super::encode(
            snapshot,
            &Fonts::default(),
            &[page],
            &PdfOptions::default(),
            uses,
            &mut || false,
        )
    })
    .1
    .map(|file| file.bytes)
}

fn contains(output: &[u8], bytes: &[u8]) -> bool {
    output.windows(bytes.len()).any(|item| item == bytes)
}

#[test]
fn pdf_matrices_rotate_clockwise_in_page_coordinates_after_each_flip() {
    for (angle, flip_x, flip_y, expected) in [
        (0, false, false, "40 0 0 20 20 50 cm"),
        (QUARTER, false, false, "0 -40 20 0 30 80 cm"),
        (-QUARTER, false, false, "0 40 -20 0 50 40 cm"),
        (2 * QUARTER, false, false, "-40 0 0 -20 60 70 cm"),
        (0, true, false, "-40 0 0 20 60 50 cm"),
        (0, false, true, "40 0 0 -20 20 70 cm"),
        (QUARTER, true, false, "0 40 20 0 30 40 cm"),
        (QUARTER, false, true, "0 -40 -20 0 50 80 cm"),
    ] {
        let (snapshot, page) = sample(
            DrawingStyle {
                angle,
                flip_x,
                flip_y,
                ..Default::default()
            },
            Crop::default(),
            20,
            30,
        );
        let pdf = encode(&snapshot, &page).unwrap();
        assert!(contains(&pdf, expected.as_bytes()));
        let corners = if angle.abs() == QUARTER {
            "30 40 20 40 re W n"
        } else {
            "20 50 40 20 re W n"
        };
        assert!(contains(&pdf, corners.as_bytes()));
        assert!(contains(&pdf, b"/Width 4 /Height 2"));
        assert!(contains(&pdf, b"/Alt <FEFF0045004F0043>"));
    }
}

#[test]
fn quarter_turn_clips_the_correct_source_axis_even_when_the_original_frame_is_off_page() {
    for (flip_x, colors, expected) in [
        (false, [255, 255, 255, 0, 0, 0], "0 -10 20 0 30 100 cm"),
        (true, [255, 0, 0, 0, 255, 255], "0 10 20 0 30 90 cm"),
    ] {
        let (snapshot, page) = sample(
            DrawingStyle {
                angle: QUARTER,
                flip_x,
                ..Default::default()
            },
            Crop::default(),
            20,
            -20,
        );
        let pdf = encode(&snapshot, &page).unwrap();
        assert!(contains(&pdf, b"30 90 20 10 re W n"));
        assert!(contains(&pdf, b"/Width 1 /Height 2"));
        assert!(contains(&pdf, expected.as_bytes()));
        assert!(contains(
            &pdf,
            &[&b"stream\n"[..], &colors, &b"\nendstream"[..]].concat()
        ));
    }
    let (snapshot, page) = sample(
        DrawingStyle {
            angle: QUARTER,
            ..Default::default()
        },
        Crop::default(),
        -34,
        30,
    );
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(!contains(&pdf, b"/Subtype /Image"));
}

#[test]
fn fractional_crops_extend_only_the_image_matrix_and_preserve_the_rotated_clip() {
    let crop = Crop::new(12_500, 0, 12_500, 0).unwrap();
    let (snapshot, page) = sample(
        DrawingStyle {
            angle: QUARTER,
            ..Default::default()
        },
        crop,
        20,
        30,
    );
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(contains(
        &pdf,
        b"30 40 20 40 re W n\n0 -53.3333333 20 0 30 86.6666667 cm"
    ));
    let crop = Crop::new(25_000, 0, 25_000, 0).unwrap();
    let (snapshot, page) = sample(
        DrawingStyle {
            angle: QUARTER,
            flip_y: true,
            ..Default::default()
        },
        crop,
        20,
        30,
    );
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(contains(&pdf, b"/Width 2 /Height 2"));
    assert!(contains(
        &pdf,
        b"stream\n\x00\xff\x00\x00\x00\xff\xff\x00\xff\xff\xff\x00\nendstream"
    ));
}

#[test]
fn a_diagonal_clip_excludes_samples_wholly_beyond_the_page() {
    let style = DrawingStyle {
        angle: 45 * 60_000,
        ..Default::default()
    };
    let (snapshot, page) = sample(style.clone(), Crop::default(), 20, 30);
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(contains(
        &pdf,
        b"h W n\n28.2842712 -28.2842712 14.1421356 14.1421356 18.7867966 67.0710678 cm"
    ));
    for x in [-20, -21] {
        let (snapshot, page) = sample(style.clone(), Crop::default(), x, 40);
        let pdf = encode(&snapshot, &page).unwrap();
        assert!(contains(&pdf, b"/Width 3 /Height 2"));
        assert!(contains(
            &pdf,
            b"stream\n\xff\xff\xff\x00\xff\xff\nendstream"
        ));
        assert!(contains(&pdf,b"stream\n\x00\xff\x00\x00\x00\xff\xff\xff\xff\x00\x00\x00\xff\xff\x00\x00\x00\x00\nendstream"));
    }
}

#[test]
fn an_odd_extent_keeps_the_half_emu_pivot_not_the_rounded_wrap_bounds() {
    let (snapshot, mut page) = sample(
        DrawingStyle {
            angle: QUARTER,
            ..Default::default()
        },
        Crop::default(),
        20,
        30,
    );
    let image = &mut page.images[0];
    image.width += 1;
    image.bounds.right += 1;
    image.bounds.top -= 1;
    image.bounds.bottom += 1;
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(contains(
        &pdf,
        b"30.0000394 39.9999606 20 40.0000787 re W n"
    ));
    assert!(contains(
        &pdf,
        b"0 -40.0000787 20 0 30.0000394 80.0000394 cm"
    ));
}

#[test]
fn unsupported_effects_and_overflow_are_reported_before_embedding() {
    let (snapshot, page) = sample(
        DrawingStyle {
            opacity: 127,
            ..Default::default()
        },
        Crop::default(),
        1,
        2,
    );
    assert_eq!(
        encode(&snapshot, &page),
        Err(PdfError::Unsupported(page.images[0].object))
    );
    let (snapshot, mut page) = sample(DrawingStyle::default(), Crop::default(), 1, 2);
    page.images[0].x = i64::MAX;
    assert_eq!(encode(&snapshot, &page), Err(PdfError::ResourceLimit));
}
