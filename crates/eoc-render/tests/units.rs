use eoc_render::{
    DEFAULT_TILE_TWIPS, EMU_PER_LOGICAL_PX, EMU_PER_PT, EMU_PER_TWIP, MAX_EMU, Point, Rect,
    RenderError::{self, InvalidGeometry},
    TWIPS_PER_INCH, TWIPS_PER_LOGICAL_PX,
};

#[test]
fn inch_and_default_tile_agree_in_each_unit() -> Result<(), RenderError> {
    assert_eq!(TWIPS_PER_INCH, 1440);
    assert_eq!(TWIPS_PER_LOGICAL_PX, 15);
    assert_eq!(DEFAULT_TILE_TWIPS, 3840);
    assert_eq!(EMU_PER_TWIP, 635);
    assert_eq!(EMU_PER_PT, 12_700);
    assert_eq!(EMU_PER_LOGICAL_PX, 9525);

    let inch = Point::from_emu(914_400, -914_400)?;
    assert_eq!(Point::from_twips(1440, -1440), inch);
    assert_eq!(Point::from_points(72.0, -72.0)?, inch);
    assert_eq!(Point::from_logical_px(96.0, -96.0)?, inch);
    assert_eq!(inch.to_logical_px()?, (96.0, -96.0));
    assert_eq!(inch.to_twips()?, (1440, -1440));

    let tile = Point::from_twips(DEFAULT_TILE_TWIPS, TWIPS_PER_LOGICAL_PX);
    assert_eq!(tile, Point::from_emu(2_438_400, 9525)?);
    assert_eq!(tile, Point::from_points(192.0, 0.75)?);
    assert_eq!(tile.to_logical_px()?, (256.0, 1.0));
    Ok(())
}

#[test]
fn fractional_points_and_pixels_keep_sub_emu_positions() -> Result<(), RenderError> {
    let points = Point::from_points(1.125, -0.375)?;
    assert_eq!(points.to_logical_px()?, (1.5, -0.5));
    assert_eq!(points.to_twips()?, (23, -8));
    assert_eq!((points.x, points.y), (14_287.5, -4762.5));
    let pixels = Point::from_logical_px(-0.0625, 1.125)?;
    assert_eq!((pixels.x, pixels.y), (-595.3125, 10_715.625));
    assert_eq!(pixels.to_logical_px()?, (-0.0625, 1.125));
    assert_eq!(pixels.to_twips()?, (-1, 17));
    Ok(())
}

#[test]
fn twip_half_steps_round_away_from_zero() -> Result<(), RenderError> {
    for (emu, twips) in [
        (0.0, 0),
        (317.499, 0),
        (317.5, 1),
        (317.501, 1),
        (952.499, 1),
        (952.5, 2),
        (1587.5, 3),
    ] {
        let point = Point { x: emu, y: -emu };
        assert_eq!(point.to_twips()?, (twips, -twips));
    }
    Ok(())
}

#[test]
fn twip_range_is_checked_after_rounding_without_saturation() -> Result<(), RenderError> {
    let edge = Point::from_twips(i32::MIN, i32::MAX);
    assert_eq!(
        (edge.x, edge.y),
        (-1_363_652_116_480.0, 1_363_652_115_845.0)
    );
    assert_eq!(edge.to_twips()?, (i32::MIN, i32::MAX));
    let inside = Point {
        x: edge.x - 317.25,
        y: edge.y + 317.25,
    };
    assert_eq!(inside.to_twips()?, (i32::MIN, i32::MAX));
    let low = Point {
        x: edge.x - 317.5,
        ..edge
    };
    let high = Point {
        y: edge.y + 317.5,
        ..edge
    };
    assert_eq!(low.to_twips(), Err(InvalidGeometry));
    assert_eq!(high.to_twips(), Err(InvalidGeometry));
    Ok(())
}

#[test]
fn ooxml_coordinates_keep_single_emu_differences_at_the_limit() -> Result<(), RenderError> {
    let clip = Rect::from_emu(1_968_000, 1_600_000, 8_256_000, 4_644_000)?;
    let offset = Point::from_emu(1_968_000, 1_600_000)?;
    assert_eq!(offset.to_twips()?, (3099, 2520));
    assert_ne!(Point::from_twips(3099, 2520), offset);
    assert_eq!((clip.left, clip.top), (offset.x, offset.y));
    assert_eq!((clip.right, clip.bottom), (10_224_000.0, 6_244_000.0));

    let limit = MAX_EMU as i64;
    let edge = Point::from_emu(-limit, limit)?;
    let neighbor = Point::from_emu(1 - limit, limit - 1)?;
    assert_eq!((edge.x, edge.y), (-(limit as f64), limit as f64));
    assert_eq!((neighbor.x - edge.x, edge.y - neighbor.y), (1.0, 1.0));
    assert_eq!(edge.to_twips(), Err(InvalidGeometry));
    for out in [-limit - 1, limit + 1, i64::MIN, i64::MAX] {
        assert_eq!(Point::from_emu(out, 0), Err(InvalidGeometry));
        assert_eq!(Point::from_emu(0, out), Err(InvalidGeometry));
    }
    Ok(())
}

#[test]
fn invalid_coordinates_do_not_convert_to_pixels_or_twips() {
    for value in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        -f64::MAX,
        MAX_EMU as f64 + 1.0,
    ] {
        for (x, y) in [(value, 1.0), (-1.0, value)] {
            let point = Point { x, y };
            assert_eq!(point.to_twips(), Err(InvalidGeometry));
            assert_eq!(point.to_logical_px(), Err(InvalidGeometry));
            assert_eq!(Point::from_points(x, y), Err(InvalidGeometry));
            assert_eq!(Point::from_logical_px(x, y), Err(InvalidGeometry));
        }
    }
}

#[test]
fn neighboring_rectangles_share_an_edge_without_sharing_hits() -> Result<(), RenderError> {
    let a = Rect::from_emu(-635, -9525, 914_400, 12_700)?;
    let b = Rect::from_emu(913_765, -9525, 1, 12_700)?;
    assert_eq!(
        (a.left, a.top, a.right, a.bottom),
        (-635.0, -9525.0, 913_765.0, 3175.0)
    );
    assert!(a.contains(Point {
        x: a.left,
        y: a.top
    }));
    assert!(a.contains(Point {
        x: a.right - 0.25,
        y: a.bottom - 0.25
    }));
    let edge = Point { x: a.right, y: 0.0 };
    assert!(!a.contains(edge));
    assert!(b.contains(edge));
    for (x, y) in [
        (0.0, a.bottom),
        (a.left - 0.25, 0.0),
        (0.0, a.top - 0.25),
        (f64::NAN, 0.0),
    ] {
        assert!(!a.contains(Point { x, y }));
    }
    Ok(())
}

#[test]
fn rectangle_checks_dimensions_addition_and_both_corners() -> Result<(), RenderError> {
    let limit = MAX_EMU as i64;
    let extent = 2 * MAX_EMU;
    let full = Rect::from_emu(-limit, -limit, extent, extent)?;
    assert_eq!((full.right, full.bottom), (limit as f64, limit as f64));
    for (x, y, w, h) in [
        (0, 0, 0, 1),
        (0, 0, 1, 0),
        (-limit - 1, 0, 2, 1),
        (0, -limit - 1, 1, 2),
        (limit, 0, 1, 1),
        (0, limit, 1, 1),
        (1, 0, u64::MAX, 1),
        (0, 1, 1, u64::MAX),
    ] {
        assert_eq!(Rect::from_emu(x, y, w, h), Err(InvalidGeometry));
    }
    for invalid in [
        Rect {
            left: full.right,
            ..full
        },
        Rect {
            top: 0.0,
            bottom: -1.0,
            ..full
        },
        Rect {
            top: f64::NEG_INFINITY,
            ..full
        },
        Rect {
            right: f64::INFINITY,
            ..full
        },
        Rect {
            bottom: f64::NAN,
            ..full
        },
    ] {
        assert_eq!(invalid.validate(), Err(InvalidGeometry));
    }
    Ok(())
}
