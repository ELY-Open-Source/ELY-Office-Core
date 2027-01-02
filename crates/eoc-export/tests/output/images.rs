use super::*;
use eoc_export::image::{ColorMode, ImageOptions, PageError, PageSet};
use eoc_export::screen::{self, Window};
use eoc_export::show::{self, Output};
use eoc_export::{DocumentOutput, PageParity, PageSelection};
use eoc_model::{Crop, DrawingStyle, Equation, Picture, Style};
use eoc_render::{decode_image, picture_data};
use std::io::{self, Write};

fn at(dpi: u32) -> ImageOptions {
    ImageOptions {
        dpi,
        ..Default::default()
    }
}

/// Red on the left half and blue on the right.
fn halves() -> Vec<u8> {
    let row: Vec<_> = (0..8)
        .flat_map(|x| if x < 4 { RED } else { BLUE })
        .collect();
    png(&raster(8, 4, PixelLayout::Rgb, row.repeat(4)))
}

fn pixels(dpi: u32, emu: i64) -> u32 {
    (emu as f64 * f64::from(dpi) / INCH as f64).round() as u32
}

#[test]
fn a_document_image_shows_the_preview_text_fills_pictures_and_formulas_at_every_resolution() {
    let mut model = Model::default();
    let text = paragraph(&mut model, "EOC");
    model
        .set_text_format(
            text,
            0..3,
            eoc_model::Format {
                color_rgb: Some(RED),
                highlight_rgb: Some([0, 255, 0]),
                ..Default::default()
            },
        )
        .unwrap();
    let picture = Picture {
        data: picture_data(halves().into()).unwrap(),
        crop: Crop::new(50_000, 0, 0, 0).unwrap(),
        alt_text: String::new(),
    };
    let drawing = model
        .insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: INCH,
            height_emu: INCH / 2,
            shape: Shape::Picture(picture),
        }))
        .unwrap();
    model
        .set_drawing_style(
            drawing,
            DrawingStyle {
                angle: 30 * 60_000,
                ..Default::default()
            },
        )
        .unwrap();
    let equation = model
        .insert(Object::Equation(Equation::Fraction {
            numerator: Equation::Atom("1".into()).into(),
            denominator: Equation::Atom("2".into()).into(),
        }))
        .unwrap();
    let color = model
        .insert_style(Style {
            parent: None,
            format: eoc_model::Format {
                color_rgb: Some(BLUE),
                ..Default::default()
            },
        })
        .unwrap();
    model.set_style(equation, Some(color)).unwrap();
    let state = snapshot(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&state, &mut fonts, &options()).unwrap();
    let page = &output.preview()[0];
    let line = &page.lines[0];
    let image = page.images[0];
    let formula = &page.equations[0];
    let mut set = PageSet::document(&output, &PageSelection::default()).unwrap();
    assert_eq!(set.version(), state.version());
    for dpi in [96, 300] {
        let shot = set.image(0, &at(dpi), &mut || false).unwrap();
        assert_eq!(
            (shot.width, shot.height, shot.layout),
            (
                pixels(dpi, page.width),
                pixels(dpi, page.height),
                PixelLayout::Rgb
            )
        );
        assert_eq!(pixel(&shot, 0, 0), [255; 3]);
        // The highlight covers exactly its printed rectangles, with the glyphs on top.
        let (first, last) = (page.rects[0], page.rects[page.rects.len() - 1]);
        let (left, top) = (pixels(dpi, first.x), pixels(dpi, first.y));
        let right = pixels(dpi, last.x + last.width);
        assert_eq!(pixel(&shot, left, top), [0, 255, 0]);
        assert_eq!(pixel(&shot, right - 1, top), [0, 255, 0]);
        assert_eq!(pixel(&shot, left - 1, top), [255; 3]);
        assert_eq!(pixel(&shot, right, top), [255; 3]);
        assert_eq!(pixel(&shot, left, top - 1), [255; 3]);
        let baseline = pixels(dpi, line.baseline);
        let bottom = pixels(dpi, first.y + first.height);
        let found = |color: [u8; 3], x: std::ops::Range<u32>, y: std::ops::Range<u32>| {
            y.flat_map(|y| x.clone().map(move |x| (x, y)))
                .any(|(x, y)| pixel(&shot, x, y) == color)
        };
        assert!(found(RED, left..right, top..baseline));
        // The turned picture leaves its own corners free and never samples the cropped half.
        let (x, y) = (pixels(dpi, image.x), pixels(dpi, image.y));
        let (w, h) = (pixels(dpi, image.width), pixels(dpi, image.height));
        assert_eq!(pixel(&shot, x + w / 2, y + h / 2), BLUE);
        assert_eq!(pixel(&shot, x + 1, y + h - 1), [255; 3]);
        let leak = (bottom..shot.height)
            .flat_map(|y| (0..shot.width).map(move |x| (x, y)))
            .find(|&(x, y)| pixel(&shot, x, y)[0] > pixel(&shot, x, y)[2]);
        assert_eq!(leak, None, "line {top}..{bottom} picture {x},{y} {w}x{h}");
        let (x, y) = (pixels(dpi, formula.x), pixels(dpi, formula.y));
        let w = pixels(dpi, formula.layout.width_emu());
        let h = pixels(dpi, formula.layout.height_emu());
        // Hairlines may cover a pixel only in part, but keep the formula's hue.
        let tinted = |x, y| {
            let p = pixel(&shot, x, y);
            p[2] > p[0] && p[2] > p[1]
        };
        assert!((x..x + w).any(|x| (y..y + h).any(|y| tinted(x, y))));
    }
}

#[test]
fn an_exact_line_clips_its_glyphs_to_the_printed_band() {
    let mut model = Model::default();
    let id = paragraph(&mut model, "EOC");
    let mut props = model.paragraph_properties(id).unwrap().clone();
    props.flow.line = Some(eoc_model::LineSpacing::Exact(120));
    model.set_paragraph_properties(id, props).unwrap();
    let state = snapshot(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&state, &mut fonts, &options()).unwrap();
    let line = &output.preview()[0].lines[0];
    assert!(line.clip);
    let selection = PageSelection {
        allow_clipping: true,
        ..Default::default()
    };
    let mut set = PageSet::document(&output, &selection).unwrap();
    let shot = set.image(0, &at(192), &mut || false).unwrap();
    let top = pixels(192, line.baseline - line.line.ascent);
    let bottom = pixels(192, line.baseline - line.line.ascent + line.line.thickness);
    let inked: Vec<_> = (0..shot.height)
        .filter(|&y| (0..shot.width).any(|x| pixel(&shot, x, y) != [255; 3]))
        .collect();
    assert_eq!(inked.first(), Some(&top));
    assert!(*inked.last().unwrap() < bottom);
}

#[test]
fn png_and_jpeg_state_their_density_color_space_and_transparency() {
    let (state, ids) = deck([2 * INCH, INCH], &[RED]);
    let mut fonts = fonts();
    let mut set = PageSet::slides(
        Output::new(&state, &ids, &mut fonts, &show::Options::default()).unwrap(),
        &PageSelection::default(),
    )
    .unwrap();
    let cases = [
        (ColorMode::Color, 255, PixelLayout::Rgb),
        (ColorMode::Color, 0, PixelLayout::Rgba),
        (ColorMode::Grayscale, 255, PixelLayout::Gray),
        (ColorMode::Grayscale, 0, PixelLayout::GrayAlpha),
    ];
    for (color, alpha, layout) in cases {
        let options = ImageOptions {
            dpi: 150,
            background: [255, 255, 255, alpha],
            color,
        };
        let image = set.image(0, &options, &mut || false).unwrap();
        assert_eq!((image.width, image.height), (300, 150));
        assert_eq!(image.layout, layout);
        let data = png(&image);
        let density = data.windows(4).position(|v| v == b"pHYs").unwrap();
        assert_eq!(
            data[density + 4..density + 13],
            [0, 0, 23, 18, 0, 0, 23, 18, 1]
        );
        assert!(data.windows(4).any(|v| v == b"sRGB"));
        let decoded = decode_image(&data, 0).unwrap().page;
        let [r, g, b] = RED;
        // Relative luminance of the red in sRGB, encoded with the same curve.
        let expected = if color == ColorMode::Color {
            [r, g, b, 255]
        } else {
            [102, 102, 102, 255]
        };
        assert_eq!(decoded.rgba[..4], expected);
        let mut jpeg = Vec::new();
        let result = image.encode(Format::Jpeg(90), &mut jpeg, &mut || false);
        if alpha == 0 {
            assert!(matches!(result, Err(PageError::Transparency)));
            assert!(jpeg.is_empty());
            continue;
        }
        result.unwrap();
        assert_eq!(jpeg[6..18], *b"JFIF\0\x01\x02\x01\0\x96\0\x96");
        assert!(jpeg.windows(6).any(|v| v == b"Exif\0\0"));
        let decoded = decode_image(&jpeg, 0).unwrap().page;
        for (a, b) in decoded.rgba[..4].iter().zip(expected) {
            assert!(a.abs_diff(b) <= 3);
        }
        assert!(matches!(
            image.encode(Format::Jpeg(0), &mut Vec::new(), &mut || false),
            Err(PageError::InvalidQuality)
        ));
    }
    assert!(matches!(
        set.image(1, &at(96), &mut || false),
        Err(PageError::InvalidPage)
    ));
    assert!(matches!(
        set.image(0, &at(0), &mut || false),
        Err(PageError::InvalidResolution)
    ));
    assert!(matches!(
        set.image(0, &at(100_000), &mut || false),
        Err(PageError::Limit)
    ));
}

struct Full(usize);

impl Write for Full {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0 == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let count = data.len().min(self.0);
        self.0 -= count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_stopped_encoder_leaves_no_end_marker_and_reports_the_stream_error() {
    let mut seed = 1u32;
    let noise = (0..600 * 600 * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        })
        .collect();
    let image = raster(600, 600, PixelLayout::Rgb, noise);
    for (format, end) in [
        (Format::Png, b"IEND".as_slice()),
        (Format::Jpeg(95), &[0xff, 0xd9]),
    ] {
        let mut whole = Vec::new();
        image.encode(format, &mut whole, &mut || false).unwrap();
        assert!(
            whole[whole.len() - 12..]
                .windows(end.len())
                .any(|v| v == end)
        );
        let mut part = Vec::new();
        let mut calls = 0;
        let result = image.encode(format, &mut part, &mut || {
            calls += 1;
            calls == 3
        });
        assert!(matches!(result, Err(PageError::Cancelled)));
        assert_eq!(calls, 3);
        assert!(!part.is_empty() && part.len() < whole.len());
        assert_eq!(part, whole[..part.len()]);
        assert!(decode_image(&part, 0).is_err());
        assert!(matches!(
            image.encode(format, &mut Full(50_000), &mut || false),
            Err(PageError::Io(e)) if e.kind() == io::ErrorKind::StorageFull
        ));
    }
}

#[test]
fn slide_selection_keeps_physical_numbers_and_drops_other_pages_from_images_and_pdf() {
    let (state, ids) = deck([2 * INCH, INCH], &[RED, BLUE, RED, BLUE]);
    let mut fonts = fonts();
    let output = Output::new(&state, &ids, &mut fonts, &show::Options::default()).unwrap();
    let selection = PageSelection {
        ranges: vec![2..=3, 4..=4],
        parity: PageParity::Even,
        allow_clipping: false,
        allow_omissions: false,
    };
    let mut set = PageSet::slides(output, &selection).unwrap();
    let pages = set.pages();
    assert_eq!(pages.iter().map(|p| p.physical).collect::<Vec<_>>(), [2, 4]);
    for index in 0..2 {
        let image = set.image(index, &at(48), &mut || false).unwrap();
        assert_eq!(pixel(&image, 40, 20), BLUE);
    }
    let pdf = set.pdf(&mut || false).unwrap();
    let pdf = plain::plain(&pdf);
    let pdf = String::from_utf8_lossy(&pdf);
    assert_eq!(pdf.matches("/Type /Page ").count(), 2);
    let mut calls = 0;
    assert!(matches!(
        set.image(0, &at(48), &mut || {
            calls += 1;
            calls == 3
        }),
        Err(PageError::Cancelled)
    ));
}

#[test]
fn a_window_shows_exactly_the_pixels_of_that_part_of_the_whole_page() {
    let mut model = Model::default();
    let text = paragraph(&mut model, &"Window ".repeat(60));
    let highlight = eoc_model::Format {
        highlight_rgb: Some([0, 255, 0]),
        ..Default::default()
    };
    model.set_text_format(text, 7..200, highlight).unwrap();
    model
        .insert(Object::Equation(Equation::Fraction {
            numerator: Equation::Atom("1".into()).into(),
            denominator: Equation::Atom("2".into()).into(),
        }))
        .unwrap();
    for angle in [0, 30 * 60_000] {
        let picture = Picture {
            data: picture_data(halves().into()).unwrap(),
            crop: Crop::default(),
            alt_text: String::new(),
        };
        let drawing = model
            .insert(Object::Drawing(Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: INCH,
                height_emu: INCH / 2,
                shape: Shape::Picture(picture),
            }))
            .unwrap();
        let style = DrawingStyle {
            angle,
            ..Default::default()
        };
        model.set_drawing_style(drawing, style).unwrap();
    }
    let state = snapshot(model);
    let mut fonts = fonts();
    let mut pagination = eoc_doc::Pagination::default();
    pagination
        .through(&state, &mut fonts, &options(), 1)
        .unwrap();
    let page = pagination.page(&state, 1).unwrap();
    assert_eq!((page.images.len(), page.equations.len()), (2, 1));
    for dpi in [96., 131.7] {
        let scale = dpi / INCH as f64;
        let draw = |origin: [i64; 2], width, height| {
            let window = Window {
                origin,
                width,
                height,
                scale,
            };
            screen::page(&state, &fonts, page, &window, [255; 4], &mut || false).unwrap()
        };
        let [width, height] = [page.width, page.height].map(|v| (v as f64 * scale) as u32);
        let whole = draw([0; 2], width, height);
        // Window edges at every step cut each letter, the formula and both pictures somewhere.
        for step in 0..23 {
            let origin = [step * 37 - 20, step * 23 - 15];
            let part = draw(origin, 150, 90);
            for (at, shown) in part.rgba.as_chunks::<4>().0.iter().enumerate() {
                let x = origin[0] + (at % 150) as i64;
                let y = origin[1] + (at / 150) as i64;
                let inside =
                    (0..i64::from(width)).contains(&x) && (0..i64::from(height)).contains(&y);
                if inside {
                    let expected = (y as usize * width as usize + x as usize) * 4;
                    let expected = &whole.rgba[expected..expected + 4];
                    assert_eq!(shown, expected, "dpi {dpi} {origin:?} at {x},{y}");
                }
            }
        }
    }
}
