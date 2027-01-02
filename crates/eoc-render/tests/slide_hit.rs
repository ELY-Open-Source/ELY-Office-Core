use std::num::NonZeroU64;
use std::sync::Arc;

use eoc_model::{
    BoxDesign, BoxFit, Crop, Document, Drawing, DrawingStyle, Fill, Model, Object, ObjectId,
    Picture, Segment, Shadow, Shape, SlideId, SlideObjectSettings, SlideRect, Snapshot, Stroke,
    Table, VectorPath,
};
use eoc_render::{
    DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, RenderError,
    SlideHitMap, Target, Viewport, picture_data,
};
use eoc_text::Fonts;

const W: u32 = 200;
const H: u32 = 140;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    fonts
}

fn rect(x: i64, y: i64, w: i64, h: i64) -> SlideRect {
    SlideRect {
        left_emu: x * PX,
        top_emu: y * PX,
        width_emu: (w * PX) as u64,
        height_emu: (h * PX) as u64,
    }
}

fn add(model: &mut Model, at: SlideRect, shape: Shape, style: DrawingStyle) -> ObjectId {
    let id = model
        .insert(Object::Drawing(Drawing {
            left_emu: at.left_emu,
            top_emu: at.top_emu,
            width_emu: at.width_emu,
            height_emu: at.height_emu,
            shape,
        }))
        .unwrap();
    model.set_drawing_style(id, style).unwrap();
    id
}

fn group(
    model: &mut Model,
    at: SlideRect,
    space: SlideRect,
    members: Vec<ObjectId>,
    style: DrawingStyle,
) -> ObjectId {
    let id = add(model, at, Shape::Group(members), style);
    model
        .set_slide_object_settings(
            id,
            SlideObjectSettings {
                child_space: Some(space),
                ..Default::default()
            },
        )
        .unwrap();
    id
}

fn solid(rgba: [u8; 4]) -> DrawingStyle {
    DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        ..Default::default()
    }
}

fn turned(style: DrawingStyle, degrees: i32, flip_x: bool, flip_y: bool) -> DrawingStyle {
    DrawingStyle {
        angle: degrees * 60_000,
        flip_x,
        flip_y,
        ..style
    }
}

fn stroke(px: i64, rgba: [u8; 4]) -> Option<Stroke> {
    Some(Stroke {
        width_emu: (px * PX) as u64,
        rgba,
    })
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn list(snapshot: &Snapshot, ids: &[ObjectId]) -> DisplayList {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(u64::from(W) * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(u64::from(H) * PX as u64).unwrap(),
    };
    let draws: Vec<_> = ids
        .iter()
        .map(|&id| Draw::Drawing {
            id,
            angle: 0,
            rgba: [0, 0, 0, 255],
        })
        .collect();
    let view = Viewport::new(W, H, 1., 1.).unwrap();
    DisplayList::with_fonts(snapshot, 0, layout, view, &draws, &mut fonts()).unwrap()
}

fn paint(snapshot: &Snapshot, ids: &[ObjectId]) -> Vec<[u8; 4]> {
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: W,
        height: H,
    };
    let tile = list(snapshot, ids).paint(area, usize::MAX).unwrap();
    tile.pixels().as_chunks::<4>().0.to_vec()
}

fn pixel(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * W + x) as usize]
}

fn at(x: u32, y: u32) -> [f64; 2] {
    [x, y].map(|v| (f64::from(v) + 0.5) * PX as f64)
}

// Values may differ only where a neighbouring pixel already differs, that is on an edge.
fn same_away_from_edges<T: PartialEq + Copy + std::fmt::Debug>(reference: &[T], other: &[T]) {
    let mut edges = 0;
    for y in 1..H - 1 {
        for x in 1..W - 1 {
            let get = |x: u32, y: u32| reference[(y * W + x) as usize];
            let value = get(x, y);
            if other[(y * W + x) as usize] == value {
                continue;
            }
            edges += 1;
            let edge = (y - 1..=y + 1).any(|v| (x - 1..=x + 1).any(|u| get(u, v) != value));
            assert!(
                edge,
                "({x},{y}) {value:?} {:?}",
                other[(y * W + x) as usize]
            );
        }
    }
    assert!(edges < 400, "{edges}");
}

fn nested(model: &mut Model) -> (SlideId, [ObjectId; 7]) {
    let slide = model.begin_slide().unwrap();
    let back = add(model, rect(5, 5, 120, 90), Shape::Rectangle, solid(RED));
    let oval = add(
        model,
        rect(100, 100, 40, 20),
        Shape::Ellipse,
        turned(solid(GREEN), 25, false, false),
    );
    let triangle = add(
        model,
        rect(120, 105, 40, 30),
        Shape::Path(VectorPath {
            segments: vec![
                Segment::Move([0, 0]),
                Segment::Line([40 * PX, 0]),
                Segment::Cubic([40 * PX, 20 * PX], [10 * PX, 20 * PX], [0, 30 * PX]),
                Segment::Close,
            ],
            even_odd: false,
        }),
        DrawingStyle {
            stroke: stroke(3, GREEN),
            ..solid(BLUE)
        },
    );
    let inner = group(
        model,
        rect(10, 10, 60, 40),
        rect(100, 100, 60, 40),
        vec![oval, triangle],
        turned(DrawingStyle::default(), 0, true, false),
    );
    let outer = group(
        model,
        rect(50, 30, 120, 80),
        rect(10, 10, 60, 40),
        vec![inner],
        turned(DrawingStyle::default(), -20, false, true),
    );
    let ring = add(
        model,
        rect(20, 60, 50, 50),
        Shape::Ellipse,
        DrawingStyle {
            fill: Some(Fill::Solid(CLEAR)),
            stroke: stroke(6, BLUE),
            ..Default::default()
        },
    );
    let line = add(
        model,
        rect(0, 0, 1, 1),
        Shape::Connector {
            start: back,
            end: oval,
        },
        DrawingStyle {
            stroke: stroke(4, RED),
            ..turned(DrawingStyle::default(), 45, true, false)
        },
    );
    (slide, [back, oval, triangle, inner, outer, ring, line])
}

#[test]
fn outline_hits_agree_with_painted_pixels_through_nested_turns_flips_and_scales() {
    let mut model = Model::default();
    let (slide, [back, oval, triangle, _, outer, ring, line]) = nested(&mut model);
    let snap = snapshot(model);
    let map = SlideHitMap::new(&snap, slide, &mut fonts()).unwrap();
    let frame = list(&snap, &[back, outer, ring, line]);
    let mut painted = Vec::new();
    let mut outlined = Vec::new();
    let mut leaves = std::collections::BTreeSet::new();
    for y in 0..H {
        for x in 0..W {
            let device = DevicePoint {
                x: f64::from(x) + 0.5,
                y: f64::from(y) + 0.5,
            };
            painted.push(match frame.hit(device).unwrap() {
                Some(Target::Drawing(id)) => Some(id),
                other => {
                    assert_eq!(other, None);
                    None
                }
            });
            let hit = map.hit(at(x, y), 0.).unwrap();
            outlined.push(hit.map(|h| h.root));
            leaves.extend(hit.map(|h| h.id));
        }
    }
    same_away_from_edges(&painted, &outlined);
    assert_eq!(
        leaves,
        [back, oval, triangle, ring, line].into_iter().collect()
    );
    // The hole of the ring belongs to what lies behind it, not to its bounding box.
    let center = map.hit(at(45, 85), 0.).unwrap().unwrap();
    assert_ne!(center.root, ring);
    assert_eq!(map.hit(at(21, 109), 0.).unwrap(), None);
    // The reported local position maps back onto the same slide point.
    let transform = snap.model().slide_transform(triangle).unwrap();
    let hit = (0..W * H)
        .filter_map(|i| Some((at(i % W, i / W), map.hit(at(i % W, i / W), 0.).unwrap()?)))
        .find(|(_, h)| h.id == triangle)
        .unwrap();
    let back = transform.apply(hit.1.local_emu);
    assert!((back[0] - hit.0[0]).abs() < 1e-3 && (back[1] - hit.0[1]).abs() < 1e-3);
}

#[test]
fn a_member_drawn_alone_lands_on_the_pixels_its_group_gives_it() {
    let mut model = Model::default();
    let (_, [_, oval, triangle, inner, outer, ..]) = nested(&mut model);
    let doc = Document::new(model).unwrap();
    let all = doc.snapshot().unwrap();
    let hide = |id: ObjectId| {
        all.preview_edit(|tx| {
            let mut settings = tx.model().slide_object_settings(id)?.clone();
            settings.hidden = true;
            tx.set_slide_object_settings(id, settings)
        })
        .unwrap()
    };
    for (alone, other) in [(oval, triangle), (triangle, oval)] {
        let reference = paint(&hide(other), &[outer]);
        assert!(reference.iter().any(|p| p[3] == 255));
        same_away_from_edges(&reference, &paint(&all, &[alone]));
    }
    same_away_from_edges(&paint(&all, &[outer]), &paint(&all, &[inner]));
    let hidden = hide(outer);
    assert!(paint(&hidden, &[oval]).iter().all(|p| *p == CLEAR));
}

#[test]
fn strokes_and_members_outside_the_frame_are_painted_and_reachable() {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let shape = add(
        &mut model,
        rect(20, 20, 40, 30),
        Shape::Rectangle,
        DrawingStyle {
            stroke: stroke(10, BLUE),
            ..solid(RED)
        },
    );
    let member = add(
        &mut model,
        rect(60, 0, 20, 20),
        Shape::Rectangle,
        solid(GREEN),
    );
    let owner = group(
        &mut model,
        rect(100, 60, 50, 50),
        rect(0, 0, 50, 50),
        vec![member],
        DrawingStyle::default(),
    );
    let snap = snapshot(model);
    let pixels = paint(&snap, &[shape, owner]);
    let map = SlideHitMap::new(&snap, slide, &mut fonts()).unwrap();
    for (x, y, color, id) in [
        (16, 30, BLUE, Some(shape)),
        (40, 53, BLUE, Some(shape)),
        (40, 35, RED, Some(shape)),
        (13, 30, CLEAR, None),
        (170, 70, GREEN, Some(member)),
        (120, 70, CLEAR, None),
    ] {
        assert_eq!(pixel(&pixels, x, y), color, "{x} {y}");
        assert_eq!(map.hit(at(x, y), 0.).unwrap().map(|h| h.id), id, "{x} {y}");
    }
    // The tolerance widens the stroke and nothing else.
    assert!(map.hit(at(13, 30), 3. * PX as f64).unwrap().is_some());
    assert!(map.hit(at(158, 70), 3. * PX as f64).unwrap().is_none());
    assert_eq!(
        map.hit([f64::NAN, 0.], 0.),
        Err(RenderError::InvalidGeometry)
    );
    assert_eq!(map.hit([0., 0.], -1.), Err(RenderError::InvalidGeometry));
}

#[test]
fn pictures_text_and_translucent_shapes_occlude_in_tree_order() {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let data = picture_data(
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="2" height="2" fill="lime"/><rect x="2" width="2" height="2" fill="blue"/></svg>"#
            .as_slice()
            .into(),
    )
    .unwrap();
    let text = add(
        &mut model,
        rect(10, 10, 100, 40),
        Shape::TextBox("AAAAAAAA".into()),
        DrawingStyle::default(),
    );
    // Only the blue half of the source remains after the crop.
    let picture = add(
        &mut model,
        rect(10, 10, 30, 40),
        Shape::Picture(Picture {
            data,
            crop: Crop::new(50_000, 0, 0, 0).unwrap(),
            alt_text: String::new(),
        }),
        DrawingStyle::default(),
    );
    let glass = add(
        &mut model,
        rect(20, 0, 60, 60),
        Shape::Rectangle,
        DrawingStyle {
            opacity: 128,
            ..solid(RED)
        },
    );
    let veil = add(
        &mut model,
        rect(30, 0, 50, 60),
        Shape::Rectangle,
        solid([0, 255, 0, 128]),
    );
    let snap = snapshot(model);
    let order: Vec<_> = snap
        .model()
        .slide_layers(slide)
        .unwrap()
        .into_iter()
        .map(|layer| layer.id)
        .collect();
    assert_eq!(order, [text, picture, glass, veil]);
    let pixels = paint(&snap, &order);
    assert_eq!(pixel(&pixels, 15, 20), BLUE);
    assert_eq!(pixel(&pixels, 25, 20), [128, 0, 127, 255]);
    assert_eq!(pixel(&pixels, 35, 20), [64, 128, 63, 255]);
    assert_eq!(pixel(&pixels, 70, 55), [64, 128, 0, 192]);
    let map = SlideHitMap::new(&snap, slide, &mut fonts()).unwrap();
    let hit = |x, y| map.hit(at(x, y), 0.).unwrap().map(|h| h.id);
    assert_eq!(hit(15, 20), Some(picture));
    assert_eq!(hit(25, 20), Some(glass));
    assert_eq!(hit(35, 20), Some(veil));
    // An unfilled text box is reachable on its text only.
    assert_eq!(hit(82, 14), Some(text));
    assert_eq!(hit(82, 48), None);
}

#[test]
fn flipped_text_stays_readable_and_a_grown_box_turns_about_its_own_corner() {
    let render = |style: DrawingStyle, grouped: bool| {
        let mut model = Model::default();
        model.begin_slide().unwrap();
        let area = rect(40, 40, 80, 30);
        let flips = (style.flip_x, style.flip_y);
        let own = if grouped {
            turned(style.clone(), 0, false, false)
        } else {
            style
        };
        let mut id = add(&mut model, area, Shape::TextBox("AB".into()), own);
        if grouped {
            id = group(
                &mut model,
                area,
                area,
                vec![id],
                turned(DrawingStyle::default(), 0, flips.0, flips.1),
            );
        }
        paint(&snapshot(model), &[id])
    };
    let plain = DrawingStyle::default;
    let upright = render(plain(), false);
    let over = render(turned(plain(), 180, false, false), false);
    assert!(upright.iter().any(|p| p[3] != 0));
    assert_ne!(upright, over);
    for grouped in [false, true] {
        assert_eq!(render(turned(plain(), 0, true, false), grouped), upright);
        assert_eq!(render(turned(plain(), 0, false, true), grouped), over);
        assert_eq!(render(turned(plain(), 0, true, true), grouped), over);
    }

    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let id = add(
        &mut model,
        rect(60, 30, 60, 5),
        Shape::TextBox("A\nB".into()),
        turned(solid(RED), 90, false, false),
    );
    let mut design = BoxDesign::default();
    design.properties.fit = Some(BoxFit::ResizeShape);
    model.set_box_design(id, design).unwrap();
    let snap = snapshot(model);
    let [corner, ..] = snap.model().slide_geometry(id).unwrap().corners_emu;
    let pixels = paint(&snap, &[id]);
    let map = SlideHitMap::new(&snap, slide, &mut fonts()).unwrap();
    let mut hits = Vec::new();
    for y in 0..H {
        for x in 0..W {
            hits.push(if map.hit(at(x, y), 0.).unwrap().is_some() {
                255
            } else {
                0
            });
        }
    }
    same_away_from_edges(&pixels.iter().map(|p| p[3]).collect::<Vec<_>>(), &hits);
    // Growing downwards in the box's own direction moves only its left edge on the slide.
    let right = (0..W * H)
        .filter(|&i| hits[i as usize] != 0)
        .map(|i| i % W)
        .max();
    assert_eq!(right, Some((corner[0] / PX as f64) as u32 - 1));
    assert!(hits.iter().filter(|v| **v != 0).count() > 60 * 20);
}

#[test]
fn clips_shadows_and_frames_of_tables_bound_the_hit_area() {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let table = model
        .insert_slide_structure(
            slide,
            rect(10, 10, 50, 30),
            Object::Table(Table::new(2, 2).unwrap()),
        )
        .unwrap();
    model
        .insert(Object::Table(Table::new(1, 1).unwrap()))
        .unwrap();
    let member = add(
        &mut model,
        rect(100, 10, 60, 40),
        Shape::Rectangle,
        solid(BLUE),
    );
    let half = VectorPath {
        segments: vec![
            Segment::Move([0, 0]),
            Segment::Line([30 * PX, 0]),
            Segment::Line([30 * PX, 40 * PX]),
            Segment::Line([0, 40 * PX]),
            Segment::Close,
        ],
        even_odd: false,
    };
    let owner = group(
        &mut model,
        rect(100, 10, 60, 40),
        rect(100, 10, 60, 40),
        vec![member],
        DrawingStyle {
            clip: Some(half),
            shadow: Some(Shadow {
                offset_emu: [0, 50 * PX],
                blur_emu: 0,
                rgba: RED,
                ..Shadow::default()
            }),
            ..Default::default()
        },
    );
    let snap = snapshot(model);
    let map = SlideHitMap::new(&snap, slide, &mut fonts()).unwrap();
    let hit = |x, y| map.hit(at(x, y), 0.).unwrap();
    assert_eq!(hit(30, 20).unwrap().id, table);
    assert_eq!(
        hit(30, 20).unwrap().local_emu,
        [20.5 * PX as f64, 10.5 * PX as f64]
    );
    assert_eq!(hit(110, 20).unwrap().id, member);
    assert_eq!(hit(110, 20).unwrap().root, owner);
    assert_eq!(hit(145, 20), None);
    assert_eq!(hit(110, 70), None);
    assert_eq!(pixel(&paint(&snap, &[owner]), 110, 70), RED);
    assert_eq!(pixel(&paint(&snap, &[owner]), 145, 70), CLEAR);
}

#[test]
fn a_connector_between_touching_shapes_does_not_block_other_hits() {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let left = add(
        &mut model,
        rect(10, 10, 20, 20),
        Shape::Rectangle,
        solid(RED),
    );
    let right = add(
        &mut model,
        rect(30, 10, 20, 20),
        Shape::Rectangle,
        solid(BLUE),
    );
    let line = add(
        &mut model,
        rect(0, 0, 1, 1),
        Shape::Connector {
            start: left,
            end: right,
        },
        DrawingStyle {
            stroke: stroke(2, GREEN),
            ..Default::default()
        },
    );
    let snap = snapshot(model);
    let [a, b] = snap.model().connector_points(line).unwrap();
    assert_eq!(a, b);
    paint(&snap, &[left, right, line]);
    let map = SlideHitMap::new(&snap, slide, &mut fonts()).unwrap();
    let hit = |x, y| map.hit(at(x, y), 0.).unwrap().map(|h| h.id);
    assert_eq!(hit(15, 15), Some(left));
    assert_eq!(hit(45, 15), Some(right));
    let near = map.hit(at(32, 20), 3. * PX as f64).unwrap().unwrap();
    assert_eq!(near.id, line);
}
