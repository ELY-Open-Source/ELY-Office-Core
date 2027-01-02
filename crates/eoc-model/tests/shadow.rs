use eoc_model::Shadow;

/// Turn in degrees, mirrored sides, size in percent, slant in degrees, anchor, turns with the
/// shape, distance in points and its direction, then the extents that PowerPoint 16.0.20625 drew.
type Case = (
    f64,
    [bool; 2],
    [i32; 2],
    [i32; 2],
    [u8; 2],
    bool,
    [f64; 2],
    [f64; 4],
);

const PLAIN: [bool; 2] = [false; 2];
const DOWN: [f64; 2] = [120., 90.];

#[rustfmt::skip]
const CASES: [Case; 21] = [
    (0., PLAIN, [50, 50], [0, 0], [0, 0], false, DOWN, [180., 180., 239.75, 220.]),
    (0., PLAIN, [50, 50], [0, 0], [2, 2], false, DOWN, [240., 220., 299.75, 260.]),
    (0., PLAIN, [50, 50], [0, 0], [1, 1], false, DOWN, [210., 200., 269.75, 240.]),
    (0., PLAIN, [50, 50], [0, 0], [2, 1], false, DOWN, [240., 200., 299.75, 240.]),
    (30., PLAIN, [50, 100], [0, 0], [1, 1], false, DOWN, [194., 155.75, 246., 284.5]),
    (30., PLAIN, [50, 100], [0, 0], [1, 2], false, DOWN, [194., 155.75, 246., 284.5]),
    (30., PLAIN, [50, 100], [0, 0], [0, 0], false, DOWN, [168., 155.75, 220., 284.5]),
    (30., PLAIN, [50, 100], [0, 0], [1, 1], true, DOWN, [134.25, 154.5, 186., 253.5]),
    (30., PLAIN, [50, 100], [0, 0], [1, 2], true, DOWN, [134.25, 154.5, 186., 253.5]),
    (90., PLAIN, [50, 100], [0, 0], [1, 2], false, DOWN, [220., 160., 260., 279.75]),
    (0., [true, false], [50, 50], [0, 0], [0, 0], false, [120., 45.], [265.25, 145., 325., 185.]),
    (0., [false, true], [100, 50], [0, 0], [1, 2], false, DOWN, [180., 220., 299.75, 260.]),
    (30., [true, false], [50, 100], [0, 0], [1, 1], false, DOWN, [204.25, 215.5, 276., 284.5]),
    (0., [true, false], [50, 50], [0, 0], [0, 0], true, [120., 45.], [155.5, 145., 215.25, 185.]),
    (30., [true, false], [50, 100], [0, 0], [1, 1], true, DOWN, [134.25, 184.5, 225.75, 253.5]),
    (0., PLAIN, [100, 100], [30, 0], [1, 2], false, DOWN, [134., 180.25, 299.75, 260.]),
    (0., PLAIN, [100, 23], [-20, 0], [0, 2], false, DOWN, [180.25, 241.75, 299.25, 260.]),
    (0., PLAIN, [100, 100], [0, 20], [1, 1], false, DOWN, [180., 158.25, 299.75, 281.75]),
    (30., PLAIN, [100, 100], [30, 0], [1, 2], false, DOWN, [133.5, 155.5, 271.75, 284.5]),
    (30., PLAIN, [100, 100], [30, 0], [1, 2], true, DOWN, [108., 116.5, 211.75, 268.5]),
    (0., PLAIN, [100, -50], [0, 0], [1, 2], false, [20., 90.], [180., 160., 299.75, 200.]),
];

#[test]
fn shadows_of_a_triangle_lie_where_powerpoint_draws_them() {
    // A right triangle of 120 by 80 points around this center.
    let center = [240., 100.];
    let corners = [[-60., -40.], [60., 40.], [-60., 40.]];
    for case in CASES {
        let (turn, [across, down], scale, skew, anchor, turns, [distance, direction], drawn) = case;
        let (sin, cos) = f64::to_radians(turn).sin_cos();
        let sign = |mirrored: bool| if mirrored { -1. } else { 1. };
        let axes = [
            [cos * sign(across), sin * sign(across)],
            [-sin * sign(down), cos * sign(down)],
        ];
        let (rise, run) = f64::to_radians(direction).sin_cos();
        let shadow = Shadow {
            offset_emu: [run, rise].map(|part| (part * distance * 12_700.).round() as i64),
            scale: scale.map(|percent| percent * 1000),
            skew: skew.map(|degrees| degrees * 60_000),
            anchor,
            turns,
            ..Shadow::default()
        };
        let outline = corners.map(|[x, y]| [x * 12_700., y * 12_700.]);
        let [xx, xy, yx, yy, dx, dy] = shadow.place(&outline, axes).unwrap();
        let mut found = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for [x, y] in outline {
            let (u, v) = (xx * x + xy * y + dx, yx * x + yy * y + dy);
            for axis in 0..2 {
                let at = axes[0][axis] * u + axes[1][axis] * v;
                let at = at / 12_700. + center[axis];
                found[axis] = found[axis].min(at);
                found[axis + 2] = found[axis + 2].max(at);
            }
        }
        // The sharp corner of a slanted shadow fills no whole pixel.
        for (found, drawn) in found.into_iter().zip(drawn) {
            assert!((found - drawn).abs() <= 1., "{case:?}\n{found:?} {drawn}");
        }
    }
}
