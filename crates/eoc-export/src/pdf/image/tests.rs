use super::*;
use crate::{PdfOptions, PdfPictures};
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
    sample_of(SVG, style, crop, x, y)
}

fn sample_of(
    source: &[u8],
    style: DrawingStyle,
    crop: Crop,
    x: i64,
    y: i64,
) -> (Snapshot, OutputPage) {
    let mut model = Model::default();
    let (width, height) = (40 * PT, 20 * PT);
    let object = model
        .insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: width as u64,
            height_emu: height as u64,
            shape: Shape::Picture(Picture {
                data: picture_data(source.into()).unwrap(),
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
    encode_as(snapshot, page, PdfPictures::Lossless)
}

fn encode_as(snapshot: &Snapshot, page: &OutputPage, pictures: PdfPictures) -> Result<Vec<u8>> {
    let options = PdfOptions {
        pictures,
        ..PdfOptions::default()
    };
    super::super::tracked(|uses| {
        super::super::encode(
            snapshot,
            &Fonts::default(),
            &[page],
            &options,
            uses,
            &mut || false,
        )
    })
    .1
    .map(|file| super::super::tests::plain::plain(&file.bytes))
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
        // White above black takes one bit for each sample.
        (false, &[128, 0][..], "0 -10 20 0 30 100 cm"),
        (true, &[255, 0, 0, 0, 255, 255], "0 10 20 0 30 90 cm"),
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
            &[&b"stream\n"[..], colors, &b"\nendstream"[..]].concat()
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
fn cut_pictures_fill_their_turned_frame_with_whole_samples() {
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
    assert!(contains(&pdf, b"30 40 20 40 re W n\n0 -40 20 0 30 80 cm"));
    assert!(contains(&pdf, b"/Width 3 /Height 2"));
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

const SIZE: [u32; 2] = [48, 32];

/// A picture with soft colors, which deflates well only with predictors.
fn scene() -> ::image::RgbImage {
    ::image::RgbImage::from_fn(SIZE[0], SIZE[1], |x, y| {
        ::image::Rgb([(x * 5) as u8, (y * 7) as u8, (x * 2 + y * 3) as u8])
    })
}

/// JPEG data with an Exif orientation, a secret in its metadata and another one behind its end.
fn camera(orientation: u8) -> Vec<u8> {
    let mut plain = Vec::new();
    ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 90)
        .encode_image(&scene())
        .unwrap();
    let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".to_vec();
    exif.extend([orientation, 0, 0, 0, 0, 0, 0]);
    exif.extend(b"SECRET PLACE");
    let mut data = vec![0xff, 0xd8, 0xff, 0xe1];
    data.extend((exif.len() as u16 + 2).to_be_bytes());
    data.extend(exif);
    data.extend(&plain[2..]);
    data.extend(b"SECRET FILM");
    data
}

/// The data of the only stream with this attribute.
fn stream<'a>(pdf: &'a [u8], attribute: &[u8]) -> &'a [u8] {
    let find = |from: usize, part: &[u8]| {
        from + pdf[from..]
            .windows(part.len())
            .position(|w| w == part)
            .unwrap()
    };
    let start = find(find(0, attribute), b"stream\n") + 7;
    &pdf[start..find(start, b"\nendstream")]
}

fn count(pdf: &[u8], part: &[u8]) -> usize {
    pdf.windows(part.len()).filter(|w| *w == part).count()
}

#[test]
fn a_photograph_keeps_its_own_samples_but_no_metadata() {
    let source = camera(6);
    let (snapshot, page) = sample_of(&source, Default::default(), Crop::default(), 20, 30);
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(contains(&pdf, b"/Width 48 /Height 32"));
    assert!(contains(&pdf, b"40 0 0 20 20 50 cm\n0 -1 1 0 0 1 cm\n/Im"));
    assert!(!contains(&pdf, b"SECRET") && !contains(&pdf, b"Exif"));
    let kept = ::image::load_from_memory(stream(&pdf, b"/DCTDecode")).unwrap();
    let original = ::image::load_from_memory(&source).unwrap();
    assert_eq!(kept.into_rgb8(), original.into_rgb8());
}

#[test]
fn every_camera_position_is_drawn_upright() {
    use ::image::metadata::Orientation;
    let mut raw = ::image::RgbImage::new(3, 2);
    for (index, pixel) in raw.pixels_mut().enumerate() {
        pixel.0 = [index as u8; 3];
    }
    for exif in 1..=8 {
        let found = stored::photograph(&camera(exif)).unwrap();
        let matrix: Vec<f64> = found
            .turn
            .unwrap_or("1 0 0 1 0 0")
            .split(' ')
            .map(|number| number.parse().unwrap())
            .collect();
        let mut upright = ::image::DynamicImage::ImageRgb8(raw.clone());
        upright.apply_orientation(Orientation::from_exif(exif).unwrap());
        let upright = upright.into_rgb8();
        for (x, y, pixel) in raw.enumerate_pixels() {
            // PDF counts from the lower left corner.
            let (u, v) = ((f64::from(x) + 0.5) / 3., 1. - (f64::from(y) + 0.5) / 2.);
            let at = [0, 1].map(|i| matrix[i] * u + matrix[i + 2] * v + matrix[i + 4]);
            let (w, h) = upright.dimensions();
            let column = (at[0] * f64::from(w)) as u32;
            let row = ((1. - at[1]) * f64::from(h)) as u32;
            assert_eq!(upright.get_pixel(column, row), pixel, "{exif}");
        }
    }
}

#[test]
fn a_cropped_photograph_does_not_take_its_hidden_part_along() {
    let crop = Crop::new(50_000, 0, 0, 0).unwrap();
    let (snapshot, page) = sample_of(&camera(1), Default::default(), crop, 20, 30);
    let pdf = encode(&snapshot, &page).unwrap();
    assert!(!contains(&pdf, b"/DCTDecode"));
    assert!(contains(&pdf, b"/Width 24 /Height 32") && contains(&pdf, b"/FlateDecode"));
}

#[test]
fn unusual_jpeg_data_is_decoded_here() {
    let plain = camera(1);
    assert!(stored::photograph(&plain).is_some());
    let frame = plain.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    // Components named R, G and B are not converted by every reader.
    let mut named = plain.clone();
    for (index, name) in b"RGB".iter().enumerate() {
        named[frame + 10 + 3 * index] = *name;
    }
    assert!(stored::photograph(&named).is_none());
    let mut lossless = plain.clone();
    lossless[frame + 1] = 0xc3;
    assert!(stored::photograph(&lossless).is_none());
    let end = plain.windows(2).rposition(|w| w == [0xff, 0xd9]).unwrap();
    for cut in 0..end {
        assert!(stored::photograph(&plain[..cut]).is_none(), "{cut}");
    }
}

#[test]
fn deflated_samples_are_the_decoded_ones() {
    use std::io::Read;
    let mut png = std::io::Cursor::new(Vec::new());
    scene()
        .write_to(&mut png, ::image::ImageFormat::Png)
        .unwrap();
    let (snapshot, page) = sample_of(png.get_ref(), Default::default(), Crop::default(), 20, 30);
    let pdf = encode(&snapshot, &page).unwrap();
    let mut rows = Vec::new();
    flate2::read::ZlibDecoder::new(stream(&pdf, b"/FlateDecode"))
        .read_to_end(&mut rows)
        .unwrap();
    let width = SIZE[0] as usize * 3;
    let mut samples: Vec<u8> = Vec::new();
    for row in rows.chunks_exact(width + 1) {
        let start = samples.len();
        for (i, value) in row[1..].iter().enumerate() {
            let left = if i < 3 { 0 } else { samples[start + i - 3] };
            let above = start.checked_sub(width).map_or(0, |up| samples[up + i]);
            let corner = match start.checked_sub(width) {
                Some(up) if i >= 3 => samples[up + i - 3],
                _ => 0,
            };
            let guess = match row[0] {
                0 => 0,
                1 => left,
                2 => above,
                4 => {
                    let [a, b, c] = [left, above, corner].map(i32::from);
                    let near = [(a, left), (b, above), (c, corner)];
                    near.into_iter()
                        .min_by_key(|(side, _)| (a + b - c - side).abs())
                        .unwrap()
                        .1
                }
                other => panic!("{other}"),
            };
            samples.push(value.wrapping_add(guess));
        }
    }
    assert!(samples == scene().into_raw());
    assert!(rows.len() > 5 * stream(&pdf, b"/FlateDecode").len());
}

#[test]
fn a_repeated_picture_is_stored_once() {
    let (snapshot, mut page) = sample_of(&camera(1), Default::default(), Crop::default(), 20, 30);
    let mut second = page.images[0];
    second.y += 25 * PT;
    page.images.push(second);
    let pdf = encode(&snapshot, &page).unwrap();
    assert_eq!(count(&pdf, b"/Subtype /Image"), 1);
    assert_eq!(count(&pdf, b" Do\n"), 2);
    // A page names each resource once.
    assert_eq!(count(&pdf, b"/XObject << /Im"), 1);
    assert_eq!(count(&pdf, b" 0 R /Im"), 0);
}

// What Word 16.0.20625 made of pictures that are two inches wide.
#[test]
fn detail_is_reduced_where_word_reduces_it() {
    let inch = 914_400.;
    for (samples, length, expected) in [
        (300, 2., 300),
        (540, 2., 540),
        (550, 2., 400),
        (602, 2., 400),
        (602, 3., 602),
        (1600, 2., 400),
        (412, 1.5, 412),
        (1600, 1600. / 432., 740),
        (5, 0.001, 1),
    ] {
        assert_eq!(
            reduced::target(samples, length * inch),
            expected,
            "{samples} {length}"
        );
    }
}

fn large(format: ::image::ImageFormat) -> Vec<u8> {
    let mut data = std::io::Cursor::new(Vec::new());
    ::image::RgbImage::from_fn(400, 200, |x, y| {
        // Detail that neither form of compression can leave out.
        let mixed = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
        let noise = (mixed ^ (mixed >> 15)).wrapping_mul(0x2C1B_3C6D) >> 26;
        ::image::Rgb([(x / 2) as u8, y as u8, noise as u8])
    })
    .write_to(&mut data, format)
    .unwrap();
    data.into_inner()
}

#[test]
fn reduced_pictures_become_small_jpeg_data_and_lossless_stays_the_default() {
    use ::image::ImageFormat::{Jpeg, Png};
    for (format, filter) in [(Jpeg, &b"/DCTDecode"[..]), (Png, b"/FlateDecode")] {
        let (snapshot, mut page) =
            sample_of(&large(format), Default::default(), Crop::default(), 20, 30);
        let full = encode(&snapshot, &page).unwrap();
        assert!(contains(&full, b"/Width 400 /Height 200"));
        // 40 by 20 points at 200 samples per inch.
        let small = encode_as(&snapshot, &page, PdfPictures::Reduced).unwrap();
        assert!(contains(&small, b"/Width 111 /Height 55"));
        assert!(stream(&small, b"/DCTDecode").len() < stream(&full, filter).len() / 2);
        let kept = ::image::load_from_memory(stream(&small, b"/DCTDecode"))
            .unwrap()
            .into_rgb8();
        assert_eq!(kept.dimensions(), (111, 55));
        // The middle has the mean color of the samples around it.
        let [r, g, _] = kept.get_pixel(55, 27).0;
        assert!(r.abs_diff(100) < 8 && g.abs_diff(100) < 8, "{r} {g}");
        // The same picture at another size needs other samples.
        let mut second = page.images[0];
        (second.width, second.height) = (20 * PT, 10 * PT);
        page.images.push(second);
        let both = encode_as(&snapshot, &page, PdfPictures::Reduced).unwrap();
        assert!(contains(&both, b"/Width 111 ") && contains(&both, b"/Width 55 /Height 27"));
        assert_eq!(
            count(&encode(&snapshot, &page).unwrap(), b"/Subtype /Image"),
            1
        );
    }
}

#[test]
fn reduced_cuts_leave_their_hidden_part_out_and_keep_transparency() {
    let mut picture = ::image::RgbaImage::new(400, 200);
    for (x, _, pixel) in picture.enumerate_pixels_mut() {
        // The left half is hidden later, the last quarter is transparent white.
        pixel.0 = match x {
            0..200 => [0, 0, 255, 255],
            200..300 => [250, 120, (x % 50) as u8, 255],
            _ => [255, 255, 255, 0],
        };
    }
    let mut png = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut png, ::image::ImageFormat::Png)
        .unwrap();
    let page = ImagePage {
        width: 400,
        height: 200,
        rgba: picture.into_raw(),
    };
    let mut never = || false;
    let mut out = Writer::new(&mut never).unwrap();
    let made = pixels(&mut out, page, &[200..400, 0..200], &[]).unwrap();
    let mut small = reduced::shrink(&mut out, &made, [50, 50]).unwrap();
    assert!(!small.opaque);
    let alpha = &small.alpha[..50];
    assert!(alpha[..25].iter().all(|&a| a == 255) && alpha[25..].iter().all(|&a| a == 0));
    assert!(
        small.rgb.as_chunks::<3>().0[..25]
            .iter()
            .all(|c| c[0] == 250 && c[1] == 120)
    );
    let (data, gray) = reduced::jpeg(&mut small).unwrap();
    assert!(!gray);
    let kept = ::image::load_from_memory(&data).unwrap().into_rgb8();
    for (x, _, color) in kept.enumerate_pixels().filter(|(x, _, _)| *x < 25) {
        // No dark rim beside the transparent part, no blue from the hidden one.
        assert!(color[0] > 225 && color[2] < 70, "{x} {color:?}");
    }
    let crop = Crop::new(50_000, 0, 0, 0).unwrap();
    let (snapshot, page) = sample_of(png.get_ref(), Default::default(), crop, 20, 30);
    let pdf = encode_as(&snapshot, &page, PdfPictures::Reduced).unwrap();
    assert!(contains(&pdf, b"/SMask ") && contains(&pdf, b"/Width 111 /Height 55"));
}

#[test]
fn a_palette_keeps_every_sample() {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, 400, 200);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_palette(vec![0, 0, 0, 255, 0, 0, 0, 255, 0]);
    let mut writer = encoder.write_header().unwrap();
    let rows: Vec<u8> = (0..400 * 200).map(|i| (i / 7 % 3) as u8).collect();
    writer.write_image_data(&rows).unwrap();
    writer.finish().unwrap();
    assert!(reduced::stays_sharp(&data));
    let (snapshot, page) = sample_of(&data, Default::default(), Crop::default(), 20, 30);
    let pdf = encode_as(&snapshot, &page, PdfPictures::Reduced).unwrap();
    assert!(pdf == encode(&snapshot, &page).unwrap());
    assert!(contains(&pdf, b"/Width 400 /Height 200"));
}

// The PDFs of Word, Excel and PowerPoint 16.0.20625 agree on a picture of 300 by 200 samples.
#[test]
fn cuts_at_broken_samples_are_those_of_office() {
    for (pixels, [first, last], kept) in [
        (300, [3_433, 0], 10..300),
        (300, [3_500, 0], 10..300),
        (300, [3_567, 0], 11..300),
        (300, [0, 3_433], 0..290),
        (300, [0, 3_500], 0..290),
        (300, [0, 3_567], 0..289),
        (300, [3_433, 3_433], 10..289),
        (300, [3_567, 3_567], 11..290),
        (300, [3_467, 3_467], 10..289),
        (300, [3_533, 3_533], 11..290),
        (300, [3_433, 3_533], 10..289),
        (300, [3_533, 3_433], 11..290),
        (200, [5_150, 0], 10..200),
        (200, [5_350, 0], 11..200),
        (200, [0, 5_150], 0..190),
        (200, [0, 5_350], 0..189),
        (200, [5_200, 5_200], 10..189),
        (200, [5_300, 5_300], 11..190),
        (200, [5_150, 5_300], 10..189),
        (200, [5_300, 5_150], 11..190),
    ] {
        assert_eq!(cut(pixels, [first, last]), kept, "{pixels} {first} {last}");
    }
    for (pixels, cuts) in [(1, [99_999, 0]), (1, [0, 99_999]), (3, [50_000, 49_999])] {
        let kept = cut(pixels, cuts);
        assert!(kept.len() == 1 && kept.end <= pixels as usize, "{kept:?}");
    }
}

#[test]
fn black_and_white_takes_one_bit_for_each_sample() {
    let lit = |x: u32, y: u32| x == y || x == 9;
    let mut picture = ::image::RgbaImage::new(10, 3);
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        pixel.0 = if lit(x, y) { [255; 4] } else { [0, 0, 0, 255] };
    }
    let encoded = |picture: &::image::RgbaImage| {
        let mut png = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut png, ::image::ImageFormat::Png)
            .unwrap();
        let (snapshot, page) =
            sample_of(png.get_ref(), Default::default(), Crop::default(), 20, 30);
        encode(&snapshot, &page).unwrap()
    };
    let form =
        b"/Width 10 /Height 3 /BitsPerComponent 1 /Interpolate false /ColorSpace /DeviceGray";
    let pdf = encoded(&picture);
    assert!(contains(&pdf, form));
    assert!(contains(
        &pdf,
        b"stream\n\x80\x40\x40\x40\x20\x40\nendstream"
    ));
    picture.get_pixel_mut(5, 1).0[3] = 128;
    let pdf = encoded(&picture);
    assert!(contains(&pdf, form) && contains(&pdf, b"/SMask "));
    picture.get_pixel_mut(5, 1).0[0] = 1;
    assert!(contains(
        &encoded(&picture),
        b"/BitsPerComponent 8 /Interpolate true /ColorSpace /DeviceRGB"
    ));
}

#[test]
fn one_bit_samples_are_never_reduced_to_a_photograph() {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, 400, 200);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::One);
    let mut writer = encoder.write_header().unwrap();
    let rows: Vec<u8> = (0..50 * 200).map(|i| (i * 37 % 251) as u8).collect();
    writer.write_image_data(&rows).unwrap();
    writer.finish().unwrap();
    let (snapshot, page) = sample_of(&data, Default::default(), Crop::default(), 20, 30);
    let pdf = encode_as(&snapshot, &page, PdfPictures::Reduced).unwrap();
    assert!(contains(
        &pdf,
        b"/Width 400 /Height 200 /BitsPerComponent 1"
    ));
}
