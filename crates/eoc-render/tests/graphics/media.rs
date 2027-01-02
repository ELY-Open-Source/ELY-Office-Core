use super::*;
use eoc_model::{Crop, Format, Picture, PictureData};
use eoc_render::{ImageError, ImageNotice, picture_data};
use eoc_text::{Fonts, LayoutError};
use std::{io::Cursor, sync::Arc};
use tiff::encoder::{TiffEncoder, colortype};

fn pages() -> Arc<[u8]> {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut data).unwrap();
    encoder
        .new_image::<colortype::RGB8>(2, 1)
        .unwrap()
        .write_data(&[255, 0, 0, 0, 0, 255])
        .unwrap();
    encoder
        .new_image::<colortype::RGB8>(1, 1)
        .unwrap()
        .write_data(&[0, 255, 0])
        .unwrap();
    data.into_inner().into()
}

fn image(data: PictureData, crop: Crop) -> Shape {
    Shape::Picture(Picture {
        data,
        crop,
        alt_text: String::new(),
    })
}

fn display(model: Model, id: ObjectId) -> (Snapshot, Layout, Viewport, Draw) {
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(80 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(48 * PX as u64).unwrap(),
    };
    (
        snapshot,
        layout,
        Viewport::new(80, 48, 1., 1.).unwrap(),
        layer(id),
    )
}

/// How much of the cut off pixel Word, Excel and PowerPoint 16.0.20625 show beside a cut, 40
/// pixels wide. The rest shows nothing of it.
const CUT: [u8; 20] = [
    123, 115, 107, 100, 92, 85, 77, 70, 62, 55, 49, 42, 36, 30, 24, 18, 14, 10, 5, 2,
];

fn beside_cut(place: f64) -> f64 {
    let at = (place * 40. - 0.5).max(0.);
    let value = |index: usize| f64::from(CUT.get(index).copied().unwrap_or(0));
    let first = at.floor();
    value(first as usize) + (value(first as usize + 1) - value(first as usize)) * (at - first)
}

#[test]
fn subset_notice_tracks_the_rendered_ifd_and_crop_does_not_rewrite_the_original() {
    let mut model = Model::default();
    let data = pages();
    let shape = image(
        picture_data(data.clone()).unwrap(),
        Crop::new(50_000, 0, 0, 0).unwrap(),
    );
    let id = insert(&mut model, shape, [2, 2, 22, 16], DrawingStyle::default());
    let (snapshot, layout, v, first) = display(model, id);
    let page = |page_index| Draw::PicturePage {
        id,
        angle: 0,
        page_index,
        opacity: 255,
    };
    for (draw, current, expected) in [(first, 1, BLUE), (page(0), 1, BLUE), (page(1), 2, GREEN)] {
        let rendered = frame(&snapshot, v, &[draw]);
        assert_eq!(
            rendered.notices(),
            &[(id, ImageNotice::PageSubset { current, total: 2 })]
        );
        let tile = full(&rendered);
        for x in 2..24 {
            // The first page has a red pixel behind the cut.
            let red = if expected == BLUE {
                beside_cut((f64::from(x) - 1.5) / 22.)
            } else {
                0.
            };
            let wanted = [
                red,
                f64::from(expected[1]),
                f64::from(expected[2]) - red,
                255.,
            ];
            let drawn = pixel(&tile, x, 9);
            let close = (drawn.iter().zip(wanted)).all(|(a, b)| (f64::from(*a) - b).abs() <= 2.);
            assert!(close, "{x}: {drawn:?} {wanted:?}");
            assert_eq!(hit(&rendered, x, 9), Some(Target::Drawing(id)));
        }
        compare_tiles(&rendered, &tile, [11, 5]);
    }
    assert_eq!(
        DisplayList::new(&snapshot, 0, layout, v, &[page(2)]).err(),
        Some(RenderError::Image(ImageError::InvalidPage))
    );
    let Object::Drawing(Drawing {
        shape: Shape::Picture(pic),
        ..
    }) = snapshot.model().object(id).unwrap()
    else {
        panic!()
    };
    assert_eq!(pic.data.bytes(), &*data);
    assert_eq!((pic.data.width_px(), pic.data.height_px()), (2, 1));
}

#[test]
fn choosing_another_page_cannot_hide_mismatched_source_dimensions() {
    let mut model = Model::default();
    let forged = PictureData::new(pages(), 1, 1).unwrap();
    let id = insert(
        &mut model,
        image(forged, Crop::default()),
        [0, 0, 3, 3],
        DrawingStyle::default(),
    );
    let (snapshot, layout, v, first) = display(model, id);
    for draw in [
        first,
        Draw::PicturePage {
            id,
            angle: 0,
            page_index: 1,
            opacity: 255,
        },
    ] {
        assert_eq!(
            DisplayList::new(&snapshot, 0, layout, v, &[draw]).err(),
            Some(RenderError::Image(ImageError::DimensionMismatch))
        );
    }
}

#[test]
fn vector_detail_smaller_than_a_source_pixel_survives_zoom_and_crop() {
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect x="1.25" width=".25" height="1" fill="red"/></svg>"#;
    let mut model = Model::default();
    let picture = image(
        picture_data(Arc::from(svg.as_slice())).unwrap(),
        Crop::new(50_000, 0, 0, 0).unwrap(),
    );
    let id = insert(&mut model, picture, [0, 0, 10, 5], DrawingStyle::default());
    let (snapshot, _, _, draw) = display(model, id);
    let list = frame(&snapshot, Viewport::new(48, 24, 4., 1.).unwrap(), &[draw]);
    assert!(list.notices().is_empty());
    let tile = full(&list);
    for x in 0..40 {
        let inside = (10..20).contains(&x);
        assert_eq!(pixel(&tile, x, 6), if inside { RED } else { CLEAR });
        assert_eq!(hit(&list, x, 6), inside.then_some(Target::Drawing(id)));
    }
    compare_tiles(&list, &tile, [7, 9]);
}

#[test]
fn transparent_raster_samples_composite_over_their_fill_before_layer_opacity() {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, 2, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&[0, 0, 255, 0, 0, 255, 0, 128])
        .unwrap();
    let mut model = Model::default();
    let data = picture_data(png.into()).unwrap();
    let id = insert(
        &mut model,
        image(data, Crop::default()),
        [0, 0, 2, 1],
        DrawingStyle {
            opacity: 128,
            ..filled(Fill::Solid(RED))
        },
    );
    let view = list(model, &[layer(id)]);
    let tile = full(&view);
    assert_eq!(pixel(&tile, 0, 0), [128, 0, 0, 128]);
    assert_eq!(pixel(&tile, 1, 0), [64, 64, 0, 128]);
    assert_eq!(hit(&view, 0, 0), Some(Target::Drawing(id)));
}

#[test]
fn text_boxes_draw_colored_shaped_outlines_with_explicit_fonts_and_fill() {
    let mut model = Model::default();
    let id = insert(
        &mut model,
        Shape::TextBox("AA".into()),
        [1, 1, 64, 43],
        filled(Fill::Solid(BLUE)),
    );
    for (i, [r, g, b, _]) in [RED, GREEN].into_iter().enumerate() {
        model
            .set_text_format(
                id,
                i..i + 1,
                Format {
                    color_rgb: Some([r, g, b]),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let (snapshot, layout, v, draw) = display(model, id);
    assert_eq!(
        DisplayList::new(&snapshot, 0, layout, v, &[draw]).err(),
        Some(RenderError::Layout(LayoutError::MissingFont))
    );
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    let list = DisplayList::with_fonts(&snapshot, 1, layout, v, &[draw], &mut fonts).unwrap();
    let tile = full(&list);
    let mut colors = [0, 0];
    for [r, g, _, a] in tile.pixels().as_chunks::<4>().0 {
        if *r > 0 || *g > 0 {
            assert_eq!(*a, 255);
            colors[usize::from(*g > *r)] += 1;
        }
    }
    assert!(colors.iter().all(|&n| n > 5), "{colors:?}");
    assert_eq!(pixel(&tile, 62, 40), BLUE);
    assert_eq!(pixel(&tile, 0, 0), CLEAR);
    compare_tiles(&list, &tile, [9, 10]);
}

#[test]
fn highlighted_script_runs_use_the_selected_fonts_offsets_and_own_only_their_cells() {
    use eoc_model::Script;
    let mut model = Model::default();
    let id = insert(
        &mut model,
        Shape::TextBox("AAA".into()),
        [1, 1, 64, 43],
        filled(Fill::Solid(BLUE)),
    );
    for (i, script) in [Script::Superscript, Script::Baseline, Script::Subscript]
        .into_iter()
        .enumerate()
    {
        model
            .set_text_format(
                id,
                i..i + 1,
                Format {
                    color_rgb: Some([255, 0, 0]),
                    highlight_rgb: (i == 1).then_some([0, 255, 0]),
                    script: Some(script),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let (snapshot, layout, v, draw) = display(model, id);
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    let list = DisplayList::with_fonts(&snapshot, 1, layout, v, &[draw], &mut fonts).unwrap();
    let tile = full(&list);
    let shade: Vec<_> = (1..64).filter(|&x| pixel(&tile, x, 1) == GREEN).collect();
    assert!(shade.len() > 5);
    let a = shade[0];
    let b = *shade.last().unwrap();
    assert!(a > 1 && b < 63);
    assert_eq!(shade.len(), (b - a + 1) as usize);
    let first_ink = |start, end| {
        (1..42)
            .find(|&y| (start..end).any(|x| pixel(&tile, x, y)[0] > 127))
            .unwrap()
    };
    assert!(first_ink(1, a) < first_ink(b + 1, 64));
    assert_eq!(pixel(&tile, 62, 1), BLUE);
    compare_tiles(&list, &tile, [4, 6]);
}
