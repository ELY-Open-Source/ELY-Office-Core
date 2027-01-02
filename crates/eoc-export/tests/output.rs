#[path = "output/batch.rs"]
mod batch;
#[path = "output/images.rs"]
mod images;
#[path = "support/plain.rs"]
mod plain;
#[path = "output/print.rs"]
mod print;
#[path = "output/sheet_looks.rs"]
mod sheet_looks;
#[path = "output/sheet_print.rs"]
mod sheet_print;
#[path = "output/sheets.rs"]
mod sheets;

use eoc_doc::PrintOptions;
use eoc_export::image::{Format, PageImage, PixelLayout};
use eoc_model::{
    Document, Drawing, Model, Object, ObjectId, ParagraphFlow, ParagraphProperties, Shape, SlideId,
    SlideSize, Snapshot,
};
use eoc_text::{Fonts, TextStyle};

const INCH: u64 = 914_400;
const RED: [u8; 3] = [203, 18, 47];
const BLUE: [u8; 3] = [14, 83, 216];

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

fn style() -> TextStyle {
    TextStyle {
        families: ["EOC-Latn", "EOC-Hans"].map(str::to_owned).into(),
        ..TextStyle::default()
    }
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: style(),
        ..PrintOptions::default()
    }
}

fn paragraph(model: &mut Model, text: &str) -> ObjectId {
    let next = !model.order().is_empty();
    let id = model.insert(Object::Paragraph(text.into())).unwrap();
    model
        .set_paragraph_properties(
            id,
            ParagraphProperties {
                flow: ParagraphFlow {
                    page_break_before: next.then_some(true),
                    ..ParagraphFlow::default()
                },
                ..ParagraphProperties::default()
            },
        )
        .unwrap();
    id
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn text_pages(count: usize) -> Snapshot {
    let mut model = Model::default();
    for _ in 0..count {
        paragraph(&mut model, "EOC");
    }
    snapshot(model)
}

/// Slides filled edge to edge with one color each.
fn deck(size: [u64; 2], colors: &[[u8; 3]]) -> (Snapshot, Vec<SlideId>) {
    let mut model = Model::default();
    let ids: Vec<_> = colors
        .iter()
        .map(|_| model.begin_slide().unwrap())
        .collect();
    model
        .set_slide_size(SlideSize {
            width_emu: size[0],
            height_emu: size[1],
        })
        .unwrap();
    for (&id, &[r, g, b]) in ids.iter().zip(colors) {
        let drawing = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: size[0],
            height_emu: size[1],
            shape: Shape::Rectangle,
        };
        let object = model.insert_on_slide(id, drawing).unwrap();
        model
            .set_drawing_style(
                object,
                eoc_model::DrawingStyle {
                    fill: Some(eoc_model::Fill::Solid([r, g, b, 255])),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    (snapshot(model), ids)
}

fn pixel(image: &PageImage, x: u32, y: u32) -> &[u8] {
    let channels = image.layout.channels();
    let at = y as usize * image.stride() + x as usize * channels;
    &image.pixels[at..at + channels]
}

fn png(image: &PageImage) -> Vec<u8> {
    let mut data = Vec::new();
    image.encode(Format::Png, &mut data, &mut || false).unwrap();
    data
}

fn raster(width: u32, height: u32, layout: PixelLayout, pixels: Vec<u8>) -> PageImage {
    PageImage {
        width,
        height,
        dpi: 96,
        background: [255; 4],
        layout,
        pixels,
        room: Default::default(),
    }
}
