use eoc::model::{Drawing, Model, Object, ObjectId, Shape};
use eoc::render::{
    CaretLine, DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Flow, Overlay,
    Point, Rect, RenderError, Target, Viewport,
};
use eoc::{Layout, Session, View};
use std::num::NonZeroU64;

const UNIT: i64 = EMU_PER_LOGICAL_PX;
const WHITE: [u8; 4] = [255; 4];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(1024 * UNIT as u64).unwrap(),
    content_height_emu: NonZeroU64::new(768 * UNIT as u64).unwrap(),
};

fn shape(kind: Shape, x: i64, y: i64, w: u64, h: u64) -> Object {
    Object::Drawing(Drawing {
        shape: kind,
        left_emu: x * UNIT,
        top_emu: y * UNIT,
        width_emu: w * UNIT as u64,
        height_emu: h * UNIT as u64,
    })
}

fn fill(id: ObjectId, angle: i32, rgba: [u8; 4]) -> Draw {
    Draw::Drawing { id, angle, rgba }
}

fn mark(id: ObjectId, role: Overlay, bounds: Rect, rgba: [u8; 4]) -> Draw {
    Draw::Overlay {
        id,
        role,
        bounds,
        rgba,
    }
}

fn sample(
    session: &Session<'_>,
    view: &View,
    frame: &DisplayList,
    at: DevicePoint,
    expected: Option<Target>,
    color: [u8; 4],
) -> Result<(), RenderError> {
    let x = at.x.floor() as u32;
    let y = at.y.floor() as u32;
    let center = DevicePoint {
        x: f64::from(x) + 0.5,
        y: f64::from(y) + 0.5,
    };
    let pixel = frame.paint(
        DeviceRect {
            x,
            y,
            width: 1,
            height: 1,
        },
        4,
    )?;
    session.check_frame(view, pixel.key())?;
    assert_eq!(session.hit_test(view, frame, at)?, expected, "{at:?}");
    assert_eq!(
        session.hit_test(view, frame, center)?,
        expected,
        "{center:?}"
    );
    assert_eq!(pixel.pixels(), color, "{center:?}");
    Ok(())
}

#[test]
fn pointer_caret_comment_and_handle_match_raster_across_all_scales() -> Result<(), RenderError> {
    let mut model = Model::default();
    let id = model.insert(shape(Shape::Rectangle, 125, 100, 300, 300))?;
    let mut session = Session::default();
    let doc = session.add_document(model, None)?;
    let mut view = session.attach_view(doc, LAYOUT)?;
    let baseline = session.bind_view(&view)?;
    let emu = UNIT as f64;
    let column = Rect::from_emu(174 * UNIT, 160 * UNIT, 32 * UNIT as u64, 104 * UNIT as u64)?;
    let line = CaretLine::new(column, Flow::Down, &[0., 16. * emu, 56. * emu, 104. * emu])?;
    let comment = Rect::from_emu(212 * UNIT, 250 * UNIT, 24 * UNIT as u64, 28 * UNIT as u64)?;
    let handle = Rect::from_emu(260 * UNIT, 268 * UNIT, 24 * UNIT as u64, 24 * UNIT as u64)?;
    let scroll = Point::from_logical_px(16., 24.)?;
    let frozen = Point::from_logical_px(48., 32.)?;
    for dpi in [1., 1.25, 1.5, 2.] {
        for zoom in 25..=400 {
            let z = f64::from(zoom) / 100.;
            let ratio = z * dpi;
            let size = (512. * ratio).ceil() as u32;
            let thickness = 1.5 * emu / ratio;
            let caret = line.caret(2, thickness)?;
            let draws = [
                fill(id, 0, WHITE),
                mark(id, Overlay::Comment, comment, BLUE),
                mark(id, Overlay::DragHandle(7), handle, GREEN),
                mark(id, Overlay::Caret(2), caret, RED),
            ];
            for (rtl, angle) in [
                (false, 0),
                (true, 0),
                (false, 37 * 60_000),
                (true, -90 * 60_000),
            ] {
                let viewport = Viewport::new(size, size, z, dpi)?
                    .with_scroll(scroll)?
                    .with_frozen(frozen)?
                    .with_rtl(rtl)
                    .with_rotation(angle);
                let frame = session.frame(&mut view, viewport, &draws)?;
                let project = |x, y| {
                    viewport
                        .project(Point::from_logical_px(x, y).unwrap())
                        .unwrap()
                        .unwrap()
                };
                let stop = project(190., 216.);
                assert_eq!(line.hit(viewport.unproject(stop)?), Some(2));
                sample(
                    &session,
                    &view,
                    &frame,
                    stop,
                    Some(Target::Overlay(id, Overlay::Caret(2))),
                    RED,
                )?;
                sample(
                    &session,
                    &view,
                    &frame,
                    project(224., 264.),
                    Some(Target::Overlay(id, Overlay::Comment)),
                    BLUE,
                )?;
                sample(
                    &session,
                    &view,
                    &frame,
                    project(272., 280.),
                    Some(Target::Overlay(id, Overlay::DragHandle(7))),
                    GREEN,
                )?;
                sample(
                    &session,
                    &view,
                    &frame,
                    project(300., 240.),
                    Some(Target::Drawing(id)),
                    WHITE,
                )?;
                if angle == 0 && !rtl {
                    let boundary = viewport.tile_area(1, 1).unwrap();
                    for x in [boundary.x - 1, boundary.x] {
                        for y in [boundary.y - 1, boundary.y] {
                            let at = DevicePoint {
                                x: f64::from(x) + 0.5,
                                y: f64::from(y) + 0.5,
                            };
                            sample(
                                &session,
                                &view,
                                &frame,
                                at,
                                Some(Target::Overlay(id, Overlay::DragHandle(7))),
                                GREEN,
                            )?;
                        }
                    }
                }
            }
        }
    }
    let current = session.bind_view(&view)?;
    assert!(session.is_current(&view, &baseline)?);
    assert_eq!(
        baseline.snapshot().content_id(),
        current.snapshot().content_id()
    );
    assert_eq!(current.layout(), LAYOUT);
    assert_eq!(
        current.snapshot().model().object(id)?,
        &shape(Shape::Rectangle, 125, 100, 300, 300)
    );
    Ok(())
}

#[test]
fn rotated_shape_contours_and_hit_order_use_the_painted_geometry() -> Result<(), RenderError> {
    let mut model = Model::default();
    let bottom = model.insert(shape(Shape::Rectangle, 0, 0, 96, 80))?;
    let body = model.insert(shape(Shape::Ellipse, 24, 30, 48, 20))?;
    let mut session = Session::default();
    let doc = session.add_document(model, None)?;
    let mut view = session.attach_view(doc, LAYOUT)?;
    let viewport = Viewport::new(96, 80, 1., 1.)?;
    let frame = session.frame(
        &mut view,
        viewport,
        &[
            fill(bottom, 0, BLUE),
            fill(body, 90 * 60_000, RED),
            fill(bottom, 0, [0; 4]),
        ],
    )?;
    assert_eq!(
        frame.commands()[1].device_bounds(viewport),
        Some(DeviceRect {
            x: 38,
            y: 16,
            width: 20,
            height: 48
        })
    );
    for (x, y) in [(48., 40.), (48., 20.), (47., 62.)] {
        sample(
            &session,
            &view,
            &frame,
            DevicePoint { x, y },
            Some(Target::Drawing(body)),
            RED,
        )?;
    }
    for (x, y) in [(39., 17.), (57., 62.), (30., 40.), (60., 40.), (60., 79.)] {
        sample(
            &session,
            &view,
            &frame,
            DevicePoint { x, y },
            Some(Target::Drawing(bottom)),
            BLUE,
        )?;
    }
    for (x, y) in [(-1., 30.), (96., 0.), (2., 80.), (48., -0.1)] {
        assert_eq!(session.hit_test(&view, &frame, DevicePoint { x, y })?, None);
    }
    for (x, y) in [(f64::NAN, 0.), (0., f64::INFINITY)] {
        assert_eq!(
            frame.hit(DevicePoint { x, y }),
            Err(RenderError::InvalidGeometry)
        );
    }
    Ok(())
}

#[test]
fn pixel_centers_match_visible_targets_with_clipping_and_rotation() -> Result<(), RenderError> {
    let mut model = Model::default();
    let a = model.insert(shape(Shape::Rectangle, -8, 8, 58, 36))?;
    let b = model.insert(shape(Shape::Ellipse, 25, 14, 55, 22))?;
    let mut session = Session::default();
    let doc = session.add_document(model, None)?;
    let mut view = session.attach_view(doc, LAYOUT)?;
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 87,
        height: 59,
    };
    for angle in [0, 16 * 60_000 + 1, 90 * 60_000, -93 * 60_000] {
        let viewport = Viewport::new(area.width, area.height, 0.78, 1.25)?
            .with_frozen(Point::from_logical_px(12.5, 17.)?)?
            .with_scroll(Point::from_logical_px(14.5, 8.)?)?
            .with_rtl(true)
            .with_rotation(angle);
        let frame = session.frame(
            &mut view,
            viewport,
            &[fill(a, -11 * 60_000, GREEN), fill(b, 24 * 60_000, BLUE)],
        )?;
        let image = frame.paint(area, 87 * 59 * 4)?;
        let mut counts = [0; 3];
        for (i, &pixel) in image.pixels().as_chunks::<4>().0.iter().enumerate() {
            let point = DevicePoint {
                x: (i % 87) as f64 + 0.5,
                y: (i / 87) as f64 + 0.5,
            };
            let (index, color) = match frame.hit(point)? {
                Some(Target::Drawing(id)) if id == a => (0, GREEN),
                Some(Target::Drawing(id)) if id == b => (1, BLUE),
                None => (2, [0; 4]),
                unexpected => panic!("{unexpected:?}"),
            };
            counts[index] += 1;
            assert_eq!(pixel, color, "{angle} {point:?}");
        }
        assert!(counts.into_iter().all(|n| n > 0));
    }
    Ok(())
}

#[test]
fn ordinary_shared_edge_paints_and_selects_the_same_rectangle() -> Result<(), RenderError> {
    let rect = |left_emu| {
        Object::Drawing(Drawing {
            shape: Shape::Rectangle,
            left_emu,
            top_emu: 0,
            width_emu: 204470,
            height_emu: 228600,
        })
    };
    let mut model = Model::default();
    let a = model.insert(rect(0))?;
    let b = model.insert(rect(204470))?;
    let mut session = Session::default();
    let doc = session.add_document(model, None)?;
    let mut view = session.attach_view(doc, LAYOUT)?;
    let base = Viewport::new(400, 120, 3., 1.25)?;
    for viewport in [base, base.with_frozen(Point::from_twips(322, 0))?] {
        for rtl in [false, true] {
            let frame = session.frame(
                &mut view,
                viewport.with_rtl(rtl),
                &[fill(b, 0, GREEN), fill(a, 0, RED)],
            )?;
            for (x, id, color) in [(79.5, a, RED), (80.5, b, GREEN), (81.5, b, GREEN)] {
                let x = if rtl { 400. - x } else { x };
                let at = DevicePoint { x, y: 10.5 };
                sample(
                    &session,
                    &view,
                    &frame,
                    at,
                    Some(Target::Drawing(id)),
                    color,
                )?;
            }
        }
    }
    Ok(())
}
