use super::*;

const LATIN: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");

const BOLD: Synthesis = Synthesis {
    bold: true,
    italic: false,
    black: false,
};
const ITALIC: Synthesis = Synthesis {
    bold: false,
    italic: true,
    black: false,
};

fn square(path: &mut Path, [left, low, right, high]: [f32; 4], left_turn: bool) {
    let mut corners = [[left, low], [right, low], [right, high], [left, high]];
    if !left_turn {
        corners.reverse();
    }
    path.move_to(corners[0][0], corners[0][1]);
    for [x, y] in &corners[1..] {
        path.line_to(*x, *y);
    }
    path.line_to(corners[0][0], corners[0][1]);
    path.close();
}

fn reach(contour: &Contour) -> [f32; 4] {
    let edge = |axis: usize, pick: fn(f32, f32) -> f32| {
        let values = contour.points.iter().map(|p| p[axis]);
        values.reduce(pick).unwrap()
    };
    [
        edge(0, f32::min),
        edge(1, f32::min),
        edge(0, f32::max),
        edge(1, f32::max),
    ]
}

#[test]
fn a_stroke_grows_the_letter_and_shrinks_its_hole_in_both_directions_of_turning() {
    for outer in [true, false] {
        let mut path = Path::default();
        square(&mut path, [0.0, 0.0, 100.0, 200.0], outer);
        square(&mut path, [30.0, 40.0, 70.0, 160.0], !outer);
        path.widen(5.0);
        assert_eq!(reach(&path.contours[0]), [-5.0, -5.0, 105.0, 205.0]);
        assert_eq!(reach(&path.contours[1]), [35.0, 45.0, 65.0, 155.0]);
        // The closing point stays on the first one.
        let points = &path.contours[0].points;
        assert_eq!(points.first(), points.last());
    }
}

#[test]
fn sharp_corners_and_short_edges_do_not_run_away() {
    let mut path = Path::default();
    path.move_to(0.0, 0.0);
    path.line_to(1000.0, 1.0);
    path.line_to(0.0, 2.0);
    path.line_to(-0.5, 1.0);
    path.close();
    path.widen(10.0);
    let [left, low, right, high] = reach(&path.contours[0]);
    assert!(left > -101.0 && right < 1101.0 && low > -21.0 && high < 23.0);
    let mut dot = Path::default();
    dot.move_to(3.0, 4.0);
    dot.line_to(3.0, 4.0);
    dot.close();
    dot.widen(10.0);
    assert_eq!(dot.contours[0].points, [[3.0, 4.0], [3.0, 4.0]]);
}

#[test]
fn drawn_styles_keep_to_the_numbers_of_office() {
    let face = Face::parse(LATIN, 0).unwrap();
    let units = f32::from(face.units_per_em());
    let glyph = face.glyph_index('H').unwrap();
    let drawn = |style: Synthesis| {
        let mut path = Path::default();
        assert!(style.outline(&face, glyph, &mut path));
        path
    };
    let plain = drawn(Synthesis::default());
    let [left, low, right, high] = reach(&plain.contours[0]);
    let half = units / 70.0;
    let near = |found: [f32; 4], expected: [f32; 4]| {
        let close = found
            .iter()
            .zip(expected)
            .all(|(a, b)| (a - b).abs() < 0.01);
        assert!(close, "{found:?} {expected:?}");
    };
    let bold = drawn(BOLD);
    let wide = [left - half, low - half, right + half, high + half];
    near(reach(&bold.contours[0]), wide);
    near(BOLD.bounds(&face, glyph).unwrap(), wide);
    assert_eq!(bold.contours[0].segments, plain.contours[0].segments);
    let italic = drawn(ITALIC);
    near(
        reach(&italic.contours[0]),
        [left + low / 3.0, low, right + high / 3.0, high],
    );
    let space = face.glyph_index(' ').unwrap();
    assert!(!BOLD.outline(&face, space, &mut Path::default()));
    assert!((Synthesis::ANGLE.to_radians().tan() + LEAN).abs() < 1e-6);
}
