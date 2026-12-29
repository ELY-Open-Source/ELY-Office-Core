use eoc_model::Table;
use eoc_render::{
    DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, Grid, MAX_EMU, Point, Rect, RenderError, Viewport,
};

const DPI: [f64; 4] = [1., 1.25, 1.5, 2.];

#[test]
fn exact_projected_split_belongs_to_the_first_scrolled_cell_at_every_scale()
-> Result<(), RenderError> {
    let width = 80 * EMU_PER_LOGICAL_PX as u64;
    let height = 24 * EMU_PER_LOGICAL_PX as u64;
    let grid = Grid::new(&Table::new(4, 5).unwrap(), &[height; 4], &[width; 5])?;
    let split = Point::from_logical_px(80., 24.)?;
    let scroll = Point::from_logical_px(160., 24.)?;
    let first = Point::from_logical_px(240., 48.)?;
    for rtl in [false, true] {
        for dpi in DPI {
            for percent in 25..=400 {
                let zoom = f64::from(percent) / 100.;
                let view = Viewport::new(1024, 640, zoom, dpi)?
                    .with_rtl(rtl)
                    .with_frozen(split)?
                    .with_scroll(scroll)?;
                let edge = view.project(first)?.unwrap();
                let fixed = if rtl {
                    edge.x.next_up()
                } else {
                    edge.x.next_down()
                };
                let moving = if rtl {
                    edge.x.next_down()
                } else {
                    edge.x.next_up()
                };
                for (x, column) in [(edge.x, 3), (fixed, 0), (moving, 3)] {
                    for (y, row) in [(edge.y, 2), (edge.y.next_down(), 0), (edge.y.next_up(), 2)] {
                        let point = view.unproject(DevicePoint { x, y })?;
                        assert_eq!(
                            grid.hit(point),
                            Some((row, column)),
                            "{rtl} {dpi} {percent} {point:?} {x} {y}"
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn device_round_trip_including_legacy_twips_stays_within_one_pixel() -> Result<(), RenderError> {
    let mut worst = 0.0_f64;
    for dpi in DPI {
        for percent in 25..=400 {
            let zoom = f64::from(percent) / 100.;
            let view = Viewport::new(1599, 899, zoom, dpi)?
                .with_scroll(Point::from_twips(35671, 10129))?
                .with_frozen(Point::from_twips(997, 352))?;
            for angle in [
                -97 * 60_000,
                -1,
                0,
                24 * 60_000 + 15_000,
                90 * 60_000,
                180 * 60_000,
                270 * 60_000,
            ] {
                for rtl in [true, false] {
                    let view = view.with_rotation(angle).with_rtl(rtl);
                    for (x, y) in [
                        (0.5, 0.5),
                        (153.375, 49.25),
                        (799.5, 449.5),
                        (1598.5, 898.5),
                    ] {
                        let doc = view.unproject(DevicePoint { x, y })?;
                        let projected = view.project(doc)?.unwrap();
                        assert!((x - projected.x).abs() < 1e-8 && (y - projected.y).abs() < 1e-8);
                        let (tx, ty) = view.unproject_twips(DevicePoint { x, y })?;
                        let p = view.project(Point::from_twips(tx, ty))?.unwrap();
                        let error = (x - p.x).hypot(y - p.y);
                        worst = worst.max(error);
                        assert!(error <= 1., "{error} {view:?} {x} {y}");
                    }
                }
            }
        }
    }
    eprintln!("stage=round_trip zoom_count=376 scales=4 max_error_px={worst:.9}");
    Ok(())
}

#[test]
fn clockwise_rotation_uses_the_center_after_scrolling_and_mirroring() -> Result<(), RenderError> {
    let start = Point::from_logical_px(77.0, 34.0)?;
    let view = Viewport::new(200, 120, 1., 2.)?.with_scroll(Point::from_logical_px(7., 4.)?)?;
    for (angle, x, y) in [
        (0, 140., 60.),
        (90, 100., 100.),
        (180, 60., 60.),
        (-90, 100., 20.),
        (450, 100., 100.),
    ] {
        let rotated = view.with_rotation(angle * 60_000);
        let point = DevicePoint { x, y };
        assert_eq!(rotated.project(start)?, Some(point));
        assert_eq!(rotated.unproject(point)?, start);
        assert_eq!(
            rotated.with_rtl(true).project(start)?,
            Some(DevicePoint {
                x: 200. - x,
                y: 120. - y
            })
        );
    }
    let at_45 = view.with_rotation(45 * 60_000).project(start)?.unwrap();
    let d = 20. * std::f64::consts::SQRT_2;
    assert!((100. + d - at_45.x).abs() < 1e-12 && (60. + d - at_45.y).abs() < 1e-12);
    Ok(())
}

#[test]
fn default_tile_edges_use_absolute_indices_and_clip_to_the_view() -> Result<(), RenderError> {
    for dpi in DPI {
        for percent in 25..=400 {
            let zoom = f64::from(percent) / 100.;
            let view = Viewport::new(4091, 3001, zoom, dpi)?;
            let mut previous = 0;
            for i in 0..=64 {
                let area = view.tile_area(i, 0);
                if previous >= 4091 {
                    assert_eq!(area, None);
                    break;
                }
                let area = area.unwrap();
                let edge = ((f64::from(i + 1) * 256.) * (zoom * dpi))
                    .round()
                    .min(4091.) as u32;
                assert_eq!((area.x, area.x + area.width), (previous, edge));
                previous = edge;
            }
            assert_eq!(previous, 4091);
            assert_eq!(view.tile_area(u32::MAX, 0), None);
        }
    }
    let fit = Viewport::new(15, 10, 0.125, 1.)?;
    assert_eq!(
        fit.tile_area(0, 0),
        Some(DeviceRect {
            x: 0,
            y: 0,
            width: 15,
            height: 10
        })
    );
    Ok(())
}

#[test]
fn invalid_transforms_do_not_saturate_into_usable_coordinates() -> Result<(), RenderError> {
    let view = Viewport::new(300, 200, 1., 1.)?;
    let error = RenderError::InvalidGeometry;
    assert_eq!(Viewport::new(0, 1, 1., 1.), Err(error));
    assert_eq!(Viewport::new(1, 0, 1., 1.), Err(error));
    for value in [
        0.,
        -1.,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN_POSITIVE,
    ] {
        assert_eq!(Viewport::new(1, 1, value, 1.), Err(error));
        assert_eq!(Viewport::new(1, 1, 1., value), Err(error));
    }
    for value in [-1., f64::NAN, f64::INFINITY, MAX_EMU as f64 + 1.] {
        assert_eq!(view.with_frozen(Point { x: value, y: 0. }), Err(error));
        assert_eq!(view.with_scroll(Point { x: 0., y: value }), Err(error));
    }
    assert_eq!(
        view.unproject(DevicePoint { x: f64::NAN, y: 0. }),
        Err(error)
    );
    assert_eq!(
        view.project(Point {
            x: 0.,
            y: f64::INFINITY
        }),
        Err(error)
    );
    assert_eq!(
        view.project_rect(Rect {
            left: 0.,
            top: 1.,
            right: 0.,
            bottom: 4.
        }),
        Err(error)
    );
    Ok(())
}

#[test]
fn legacy_integer_positions_stay_in_the_visible_pane() -> Result<(), RenderError> {
    let view = Viewport::new(1024, 700, 4., 2.)?
        .with_frozen(Point::from_twips(150, 375))?
        .with_scroll(Point::from_twips(300, 690))?;
    let before = DevicePoint {
        x: 79.99,
        y: 199.99,
    };
    assert_eq!(view.unproject(before)?.to_twips()?, (150, 375));
    let at = view.unproject_twips(before)?;
    assert_eq!(at, (149, 374));
    let back = view.project(Point::from_twips(at.0, at.1))?.unwrap();
    assert!((back.x - before.x).hypot(back.y - before.y) < 1.);
    let view = view.with_scroll(Point {
        x: 300. * 635. + 100.,
        y: 690. * 635. + 125.,
    })?;
    assert_eq!(
        view.unproject_twips(DevicePoint { x: 80., y: 200. })?,
        (451, 1066)
    );
    Ok(())
}

#[test]
fn rotated_pane_corner_and_adjacent_points_select_the_correct_quadrant() -> Result<(), RenderError>
{
    let width = 80 * EMU_PER_LOGICAL_PX as u64;
    let height = 24 * EMU_PER_LOGICAL_PX as u64;
    let grid = Grid::new(&Table::new(4, 5).unwrap(), &[height; 4], &[width; 5])?;
    for rtl in [true, false] {
        for percent in 25..=400 {
            for dpi in DPI {
                let base = Viewport::new(1024, 640, f64::from(percent) / 100., dpi)?
                    .with_rtl(rtl)
                    .with_frozen(Point::from_logical_px(80., 24.)?)?
                    .with_scroll(Point::from_logical_px(160., 24.)?)?;
                for angle in [
                    37 * 60_000,
                    90 * 60_000,
                    180 * 60_000,
                    270 * 60_000,
                    -120 * 60_000,
                ] {
                    let view = base.with_rotation(angle);
                    for (x, col) in [(240., 3), (80. - 1e-6, 0), (240. + 1e-6, 3)] {
                        for (y, row) in [(48., 2), (24. - 1e-6, 0), (48. + 1e-6, 2)] {
                            let at = view.project(Point::from_logical_px(x, y)?)?.unwrap();
                            let doc = view.unproject(at)?;
                            assert_eq!(
                                grid.hit(doc),
                                Some((row, col)),
                                "{rtl} {percent} {dpi} {angle} {at:?} {doc:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn invalid_device_coordinates_cannot_land_in_a_frozen_pane() -> Result<(), RenderError> {
    let view = Viewport::new(220, 85, 1., 1.)?
        .with_frozen(Point::from_twips(120, 120))?
        .with_scroll(Point::from_twips(140, 100))?;
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for point in [DevicePoint { x, y: 4. }, DevicePoint { x: 0.5, y: x }] {
            assert_eq!(view.unproject(point), Err(RenderError::InvalidGeometry));
            assert_eq!(
                view.with_rotation(90 * 60_000).unproject(point),
                Err(RenderError::InvalidGeometry)
            );
        }
    }
    Ok(())
}

#[test]
fn ordinary_half_pixel_edge_matches_twips_and_the_zero_scroll_split() -> Result<(), RenderError> {
    let grid = Grid::new(&Table::new(1, 2).unwrap(), &[228600], &[204470; 2])?;
    let base = Viewport::new(400, 120, 3., 1.25)?;
    for pixel in 0..400 {
        let center = f64::from(pixel) + 0.5;
        let edge = Point::from_twips(4 * pixel + 2, 0);
        let device = DevicePoint { x: center, y: 0. };
        assert_eq!(base.project(edge)?, Some(device));
        assert_eq!(base.unproject(device)?, edge);
    }
    let edge = Point::from_twips(322, 0);
    let at = DevicePoint { x: 80.5, y: 10.5 };
    for view in [base, base.with_frozen(edge)?] {
        assert_eq!(view.project(edge)?.unwrap().x, at.x);
        let (x, y) = view.unproject_twips(at)?;
        assert_eq!(x, 322);
        assert_eq!(grid.hit(Point::from_twips(x, y)), Some((0, 1)));
        let point = view.unproject(at)?;
        assert_eq!(grid.hit(point), Some((0, 1)), "{point:?}");
        assert_eq!(point.x, edge.x);
        assert!(grid.bounds(0, 1)?.unwrap().contains(point));
    }
    Ok(())
}

#[test]
fn ordinary_grid_edges_keep_their_exact_side_at_every_scale() -> Result<(), RenderError> {
    let grid = Grid::new(&Table::new(2, 2).unwrap(), &[173777; 2], &[204470; 2])?;
    let corner = Point::from_emu(204470, 173777)?;
    let offset = Point {
        x: 12345.75,
        y: 43456.125,
    };
    for dpi in DPI {
        for percent in 25..=400 {
            for rtl in [false, true] {
                let base = Viewport::new(400, 240, f64::from(percent) / 100., dpi)?.with_rtl(rtl);
                let scrolled = base.with_scroll(offset)?;
                for view in [
                    base,
                    scrolled,
                    scrolled.with_frozen(Point::from_twips(100, 50))?,
                    scrolled.with_frozen(Point::from_twips(400, 300))?,
                ] {
                    let edge = view.project(corner)?.unwrap();
                    let (before, after) = if rtl {
                        (edge.x.next_up(), edge.x.next_down())
                    } else {
                        (edge.x.next_down(), edge.x.next_up())
                    };
                    for (x, col) in [(before, 0), (edge.x, 1), (after, 1)] {
                        for (y, row) in
                            [(edge.y.next_down(), 0), (edge.y, 1), (edge.y.next_up(), 1)]
                        {
                            let p = view.unproject(DevicePoint { x, y })?;
                            assert_eq!(grid.hit(p), Some((row, col)), "{view:?} {x} {y} {p:?}");
                            assert!(grid.bounds(row, col)?.unwrap().contains(p));
                        }
                    }
                    for angle in [0, 37, -90, 180] {
                        let rotated = view.with_rotation(angle * 60_000);
                        let at = rotated.project(corner)?.unwrap();
                        assert_eq!(rotated.unproject(at)?, corner, "{rotated:?}");
                    }
                }
            }
        }
    }
    Ok(())
}
