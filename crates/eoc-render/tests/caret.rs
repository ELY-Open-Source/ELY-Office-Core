use eoc_render::{CaretLine, Flow, Point, Rect, RenderError};

const STOPS: &[f64] = &[0.0, 12.5, 52.5, 59.75, 100.0];
const LINE: Rect = Rect {
    left: 100.25,
    top: -40.5,
    right: 200.25,
    bottom: -20.0,
};

#[test]
fn horizontal_hits_follow_unequal_grapheme_advances() -> Result<(), RenderError> {
    let right = CaretLine::new(LINE, Flow::Right, STOPS)?;
    let left = CaretLine::new(LINE, Flow::Left, STOPS)?;
    for (distance, expected) in [
        (0.125, 0),
        (6.125, 0),
        (6.25, 1),
        (12.5, 1),
        (32.375, 1),
        (32.5, 2),
        (56.0, 2),
        (56.125, 3),
        (79.75, 3),
        (79.875, 4),
        (99.875, 4),
    ] {
        let from_left = Point {
            x: LINE.left + distance,
            y: LINE.top,
        };
        let from_right = Point {
            x: LINE.right - distance,
            y: -20.125,
        };
        assert_eq!(right.hit(from_left), Some(expected));
        assert_eq!(left.hit(from_right), Some(expected));
    }
    for (x, forward, reverse) in [
        (LINE.left, Some(0), Some(4)),
        (LINE.right, None, None),
        (LINE.left - 0.125, None, None),
    ] {
        let point = Point { x, y: LINE.top };
        assert_eq!(right.hit(point), forward);
        assert_eq!(left.hit(point), reverse);
    }
    for (line, center) in [(&right, 160.0), (&left, 140.5)] {
        assert_eq!(
            line.caret(3, 1.25)?,
            Rect {
                left: center - 0.625,
                right: center + 0.625,
                ..LINE
            }
        );
        assert_eq!(
            line.hit(Point {
                x: center,
                y: -30.0
            }),
            Some(3)
        );
        assert_eq!(
            line.hit(Point {
                x: center,
                y: LINE.bottom
            }),
            None
        );
    }
    Ok(())
}

#[test]
fn adjacent_vertical_columns_use_their_own_logical_direction() -> Result<(), RenderError> {
    let a = Rect {
        left: -20.0,
        top: 100.125,
        right: 0.25,
        bottom: 200.125,
    };
    let b = Rect {
        left: a.right,
        right: 27.75,
        ..a
    };
    let down = CaretLine::new(a, Flow::Down, STOPS)?;
    let up = CaretLine::new(b, Flow::Up, STOPS)?;
    for (y, forward, reverse) in [
        (100.0, None, None),
        (a.top, Some(0), Some(4)),
        (112.625, Some(1), Some(4)),
        (132.625, Some(2), Some(3)),
        (144.0, Some(2), Some(3)),
        (159.875, Some(3), Some(2)),
        (199.875, Some(4), Some(0)),
        (a.bottom, None, None),
    ] {
        let edge = Point { x: a.right, y };
        assert_eq!(down.hit(edge), None);
        assert_eq!(up.hit(edge), reverse);
        assert_eq!(down.hit(Point { x: a.left, y }), forward);
        assert_eq!(up.hit(Point { x: b.right, y }), None);
    }
    for (line, bounds, index, center) in [
        (&down, a, 0, a.top),
        (&down, a, 1, 112.625),
        (&down, a, 4, a.bottom),
        (&up, b, 0, b.bottom),
        (&up, b, 2, 147.625),
        (&up, b, 4, b.top),
    ] {
        assert_eq!(
            line.caret(index, 3.5)?,
            Rect {
                top: center - 1.75,
                bottom: center + 1.75,
                ..bounds
            }
        );
    }
    Ok(())
}

#[test]
fn invalid_or_indistinguishable_boundaries_are_rejected() {
    let invalid: &[&[f64]] = &[
        &[],
        &[1.0, 100.0],
        &[0.0, 99.0],
        &[0.0, 101.0],
        &[0.0, -1.0, 100.0],
        &[0.0, 70.0, 50.0, 100.0],
        &[0.0, 10.0, 10.0, 100.0],
        &[0.0, 100.0, 100.0],
        &[0.0, f64::NAN, 100.0],
        &[0.0, f64::INFINITY, 100.0],
        &[0.0, f64::NEG_INFINITY, 100.0],
    ];
    for &stops in invalid {
        assert_eq!(
            CaretLine::new(LINE, Flow::Left, stops).err(),
            Some(RenderError::InvalidGeometry)
        );
    }
    for left in [LINE.right, LINE.right + 1.0, f64::NAN, f64::NEG_INFINITY] {
        let bounds = Rect { left, ..LINE };
        assert_eq!(
            CaretLine::new(bounds, Flow::Up, &[0.0, 20.5]).err(),
            Some(RenderError::InvalidGeometry)
        );
    }
    let bounds = Rect {
        left: -f64::MAX,
        right: f64::MAX,
        ..LINE
    };
    assert_eq!(
        CaretLine::new(bounds, Flow::Right, &[0.0, f64::INFINITY]).err(),
        Some(RenderError::InvalidGeometry)
    );
    let origin = 2.0_f64.powi(50);
    let bounds = Rect {
        left: origin,
        right: origin + 100.0,
        ..LINE
    };
    assert_eq!(
        CaretLine::new(bounds, Flow::Right, &[0.0, 0.0625, 100.0]).err(),
        Some(RenderError::InvalidGeometry)
    );
}

#[test]
fn invalid_points_indices_and_thicknesses_do_not_move_the_caret() -> Result<(), RenderError> {
    let line = CaretLine::new(LINE, Flow::Right, &[0.0, 100.0])?;
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(line.hit(Point { x: value, y: -30.0 }), None);
        assert_eq!(
            line.hit(Point {
                x: LINE.left,
                y: value
            }),
            None
        );
    }
    for width in [-1.0, 0.0, f64::from_bits(1), f64::NAN, f64::INFINITY] {
        assert_eq!(line.caret(1, width), Err(RenderError::InvalidGeometry));
    }
    for index in [2, usize::MAX] {
        assert_eq!(line.caret(index, 1.0), Err(RenderError::InvalidGeometry));
    }
    assert_eq!(
        line.hit(Point {
            x: 150.25,
            y: -30.0
        }),
        Some(1)
    );
    Ok(())
}
#[test]
fn a_blank_line_has_one_logical_stop_for_the_whole_line() -> Result<(), RenderError> {
    for flow in [Flow::Right, Flow::Left, Flow::Down, Flow::Up] {
        let line = CaretLine::new(LINE, flow, &[0.0])?;
        assert_eq!(line.stop_count(), 1);
        assert_eq!(
            line.hit(Point {
                x: LINE.left + 0.25,
                y: LINE.top + 0.5
            }),
            Some(0)
        );
        assert_eq!(
            line.hit(Point {
                x: LINE.right,
                y: LINE.bottom
            }),
            None
        );
        line.caret(0, 1.0)?;
        assert_eq!(line.caret(1, 1.0).err(), Some(RenderError::InvalidGeometry));
    }
    Ok(())
}
