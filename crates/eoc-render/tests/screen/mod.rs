use std::num::NonZeroU64;
use std::sync::Arc;

use eoc_model::{
    ColorStop, Crop, Document, Drawing, DrawingStyle, Fill, Model, Object, ObjectId, Picture,
    Segment, Shadow, Shape, SlideObjectSettings, SlideRect, Stroke, VectorPath,
};
use eoc_render::{
    DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Overlay, Point, Rect,
    Viewport, picture_data,
};
use eoc_text::Fonts;

pub const WIDTH: u32 = 700;
pub const HEIGHT: u32 = 520;

/// What differs between two versions of the test page.
#[derive(Clone, Copy, Default)]
pub struct Page {
    pub moved: i64,
    pub caret: Option<i64>,
    pub tint: u8,
}

fn insert(
    model: &mut Model,
    shape: Shape,
    [x, y, w, h]: [i64; 4],
    style: DrawingStyle,
) -> ObjectId {
    let id = model
        .insert(Object::Drawing(Drawing {
            left_emu: x * PX,
            top_emu: y * PX,
            width_emu: (w * PX) as u64,
            height_emu: (h * PX) as u64,
            shape,
        }))
        .unwrap();
    model.set_drawing_style(id, style).unwrap();
    id
}

/// A picture whose border is fully transparent and still carries color.
fn picture() -> Shape {
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, 24, 16);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels: Vec<u8> = (0..16u8)
        .flat_map(|y| {
            (0..24u8).flat_map(move |x| {
                let edge = x < 2 || y < 2 || x > 21 || y > 13;
                [x * 10, y * 15, 200, if edge { 0 } else { 90 + x * 7 }]
            })
        })
        .collect();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    Shape::Picture(Picture {
        data: picture_data(data.into()).unwrap(),
        crop: Crop::default(),
        alt_text: String::new(),
    })
}

fn star() -> Shape {
    let points = [[60, 0], [95, 110], [0, 40], [120, 40], [25, 110]];
    let mut segments = vec![Segment::Move(points[0].map(|n| n * PX))];
    segments.extend(points[1..].iter().map(|p| Segment::Line(p.map(|n| n * PX))));
    segments.push(Segment::Close);
    Shape::Path(VectorPath {
        segments,
        even_odd: true,
    })
}

pub fn list(page: Page, viewport: Viewport) -> Arc<DisplayList> {
    let mut model = Model::default();
    let plain = DrawingStyle::default;
    let stop = |offset, rgba| ColorStop { offset, rgba };
    let mut draws = Vec::new();
    let mut draw = |id, angle, rgba| draws.push(Draw::Drawing { id, angle, rgba });

    let white = insert(&mut model, Shape::Rectangle, [0, 0, 350, 2000], plain());
    draw(white, 0, [255; 4]);
    let black = insert(&mut model, Shape::Rectangle, [350, 0, 350, 2000], plain());
    draw(black, 0, [0, 0, 0, 255]);
    let red = insert(&mut model, Shape::Rectangle, [200, 40, 300, 320], plain());
    draw(red, 0, [255, 0, 0, 128]);
    let ellipse = insert(&mut model, Shape::Ellipse, [230, 220, 190, 90], plain());
    draw(ellipse, 0, [0, 90, 255, 128]);
    let gradient = DrawingStyle {
        fill: Some(Fill::Linear {
            angle: 0,
            stops: vec![stop(0, [255, 220, 0, 255]), stop(100_000, [0, 160, 80, 0])],
        }),
        stroke: Some(Stroke {
            width_emu: 3 * PX as u64,
            rgba: [20, 20, 120, 200],
        }),
        ..plain()
    };
    let path = insert(&mut model, star(), [440, 180, 120, 110], gradient);
    draw(path, 0, [255; 4]);
    let turned = insert(&mut model, Shape::Rectangle, [60, 380, 120, 60], plain());
    draw(turned, 30 * 60_000, [180, 0, 200, 160]);
    let shadow = DrawingStyle {
        shadow: Some(Shadow {
            offset_emu: [6 * PX, 9 * PX],
            blur_emu: 7 * PX as u64,
            rgba: [30, 30, 30, 180],
            ..Shadow::default()
        }),
        fill: Some(Fill::Solid([240, 140, page.tint, 255])),
        ..plain()
    };
    let area = [40 + page.moved, 60, 70, 50];
    let lifted = insert(&mut model, Shape::Rectangle, area, shadow);
    draw(lifted, 0, [255; 4]);
    let flipped = DrawingStyle {
        flip_x: true,
        ..plain()
    };
    let image = insert(&mut model, picture(), [300, 120, 130, 90], flipped);
    draw(image, 0, [255; 4]);
    let text = Shape::TextBox("Tiles A B C".into());
    let text = insert(&mut model, text, [210, 230, 200, 60], plain());
    draw(text, 0, [0, 60, 0, 255]);
    let below = insert(&mut model, Shape::Ellipse, [100, 900, 400, 300], plain());
    draw(below, 0, [0, 128, 128, 200]);

    let selection = Rect::from_emu(210 * PX, 235 * PX, 90 * PX as u64, 20 * PX as u64).unwrap();
    draws.push(Draw::Overlay {
        id: text,
        role: Overlay::Selection,
        bounds: selection,
        rgba: [40, 120, 255, 90],
    });
    if let Some(x) = page.caret {
        draws.push(Draw::Overlay {
            id: text,
            role: Overlay::Caret(0),
            bounds: Rect::from_emu(x * PX, 235 * PX, 2 * PX as u64, 20 * PX as u64).unwrap(),
            rgba: [0, 0, 0, 255],
        });
    }
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(1400 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(2000 * PX as u64).unwrap(),
    };
    let mut fonts = Fonts::default();
    let font = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(Arc::from(font.as_slice())).unwrap();
    Arc::new(DisplayList::with_fonts(&snapshot, 0, layout, viewport, &draws, &mut fonts).unwrap())
}

/// Slide objects whose ink leaves their frames, in groups that scale, turn and flip.
pub fn slide(moved: i64, viewport: Viewport) -> Arc<DisplayList> {
    let mut model = Model::default();
    model.begin_slide().unwrap();
    let mut draws = Vec::new();
    let mut top = 20;
    for (angle, flip_x, flip_y) in [(0, true, false), (90, false, true), (37, true, false)] {
        let stroke = |rgba| {
            Some(Stroke {
                width_emu: 9 * PX as u64,
                rgba,
            })
        };
        let first = DrawingStyle {
            fill: Some(Fill::Solid([20, 90, 200, 255])),
            stroke: stroke([250, 200, 0, 140]),
            shadow: Some(Shadow {
                offset_emu: [5 * PX, 8 * PX],
                blur_emu: 4 * PX as u64,
                rgba: [0, 0, 0, 160],
                ..Shadow::default()
            }),
            angle: 20 * 60_000,
            ..DrawingStyle::default()
        };
        let second = DrawingStyle {
            fill: Some(Fill::Solid([200, 40, 60, 170])),
            stroke: stroke([0, 0, 0, 255]),
            flip_y: true,
            ..DrawingStyle::default()
        };
        let one = insert(&mut model, Shape::Ellipse, [10, 10, 70, 50], first);
        let two = insert(&mut model, star(), [70, 30, 60, 60], second);
        let style = DrawingStyle {
            angle: angle * 60_000,
            flip_x,
            flip_y,
            ..DrawingStyle::default()
        };
        let members = Shape::Group(vec![one, two]);
        let group = insert(&mut model, members, [30 + moved, top, 210, 110], style);
        let space = SlideRect {
            left_emu: 0,
            top_emu: 0,
            width_emu: 140 * PX as u64,
            height_emu: 100 * PX as u64,
        };
        let settings = SlideObjectSettings {
            child_space: Some(space),
            ..SlideObjectSettings::default()
        };
        model.set_slide_object_settings(group, settings).unwrap();
        // The group as a whole and one member alone take different paths to the screen.
        for (id, alpha) in [(group, 255), (two, 200)] {
            draws.push(Draw::Drawing {
                id,
                angle: 0,
                rgba: [0, 0, 0, alpha],
            });
        }
        top += 150;
    }
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(700 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(520 * PX as u64).unwrap(),
    };
    Arc::new(DisplayList::new(&snapshot, 0, layout, viewport, &draws).unwrap())
}

pub fn view(zoom: f64) -> Viewport {
    Viewport::new(WIDTH, HEIGHT, zoom, 1.).unwrap()
}

pub fn scrolled(view: Viewport, x: f64, y: f64) -> Viewport {
    view.with_scroll(Point::from_logical_px(x, y).unwrap())
        .unwrap()
}

pub fn views() -> Vec<(&'static str, Viewport)> {
    let frozen = Point::from_logical_px(90.3, 70.).unwrap();
    vec![
        ("plain", view(1.)),
        ("fraction", scrolled(view(1.25), 13.37, 7.61)),
        ("small", view(0.33)),
        ("large", scrolled(view(2.), 180., 100.)),
        ("scroll", scrolled(view(1.5), 100., 640.)),
        ("borders", scrolled(view(1.5), 1., 1.)),
        ("borders down", view(0.9)),
        (
            "frozen",
            scrolled(view(1.), 45., 33.).with_frozen(frozen).unwrap(),
        ),
        ("mirrored", scrolled(view(1.), 21., 9.).with_rtl(true)),
        (
            "mirrored frozen",
            scrolled(view(1.25), 45., 33.)
                .with_frozen(frozen)
                .unwrap()
                .with_rtl(true),
        ),
        ("quarter", view(1.).with_rotation(90 * 60_000)),
        (
            "turned",
            scrolled(view(1.), 30., 20.).with_rotation(11 * 60_000),
        ),
    ]
}

pub fn reference(list: &DisplayList) -> Vec<u8> {
    let view = list.key().viewport;
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: view.width(),
        height: view.height(),
    };
    list.paint(area, usize::MAX).unwrap().pixels().to_vec()
}
