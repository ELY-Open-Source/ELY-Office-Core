//! Shapes of the icons, drawn for this engine after the kinds that Excel names. A unit is 1/24 of the
//! icon, from its top left.
use std::f64::consts::{FRAC_PI_4, PI, TAU};

use eoc_model::IconSet::{self, *};

type Rgb = [u8; 3];
type Point = [f64; 2];
/// A filled outline with its color.
pub type Piece = (Vec<Point>, Rgb);

const MIDDLE: f64 = 12.;
const WHITE: Rgb = [255; 3];
const RULE: Rgb = [114, 114, 114];

/// Fill and outline.
type Ink = [Rgb; 2];
const RED: Ink = [[214, 85, 50], [158, 56, 28]];
const YELLOW: Ink = [[234, 194, 130], [164, 128, 43]];
const GREEN: Ink = [[104, 164, 144], [50, 111, 91]];
const GRAY: Ink = [[128; 3], [100, 98, 98]];
const BLACK: Ink = [[80; 3], [48; 3]];
const SILVER: Ink = [[177; 3], [114; 3]];
const PINK: Ink = [[237, 178, 163], [170, 115, 100]];
const CORAL: Ink = [[216, 99, 68], [172, 67, 38]];
const BLUE: Ink = [[74, 125, 177], [51, 95, 140]];
const EMPTY: Ink = [[179; 3], RULE];
const CLEAR: Ink = [WHITE, RULE];

fn crossing(a: [Point; 2], b: [Point; 2]) -> Point {
    let [[x1, y1], [x2, y2]] = a;
    let [[x3, y3], [x4, y4]] = b;
    let across = (x1 - x2) * (y3 - y4) - (y1 - y2) * (x3 - x4);
    if across.abs() < 1e-9 {
        return [x2, y2];
    }
    let [p, q] = [x1 * y2 - y1 * x2, x3 * y4 - y3 * x4];
    [
        (p * (x3 - x4) - (x1 - x2) * q) / across,
        (p * (y3 - y4) - (y1 - y2) * q) / across,
    ]
}

/// The same outline with every side moved inwards.
fn inset(points: &[Point], distance: f64) -> Vec<Point> {
    let count = points.len();
    let next = |i: usize| points[(i + 1) % count];
    let area: f64 = (0..count)
        .map(|i| points[i][0] * next(i)[1] - next(i)[0] * points[i][1])
        .sum();
    let distance = distance * area.signum();
    let moved: Vec<[Point; 2]> = (0..count)
        .map(|i| {
            let ([x1, y1], [x2, y2]) = (points[i], next(i));
            let length = (x2 - x1).hypot(y2 - y1);
            let [dx, dy] = [(y1 - y2) / length, (x2 - x1) / length].map(|v| v * distance);
            [[x1 + dx, y1 + dy], [x2 + dx, y2 + dy]]
        })
        .collect();
    (0..count)
        .map(|i| crossing(moved[(i + count - 1) % count], moved[i]))
        .collect()
}

fn framed(points: Vec<Point>, [fill, edge]: Ink) -> Vec<Piece> {
    let inner = inset(&points, 1.);
    vec![(points, edge), (inner, fill)]
}

fn ring(center: Point, radius: f64) -> Vec<Point> {
    const STEPS: u32 = 48;
    (0..STEPS)
        .map(|i| {
            let (sin, cos) = (TAU * f64::from(i) / f64::from(STEPS)).sin_cos();
            [center[0] + radius * cos, center[1] + radius * sin]
        })
        .collect()
}

fn disk(ink: Ink) -> Vec<Piece> {
    let center = [MIDDLE; 2];
    vec![(ring(center, 11.), ink[1]), (ring(center, 10.), ink[0])]
}

fn block(left: f64, top: f64, right: f64, bottom: f64) -> Vec<Point> {
    vec![[left, top], [right, top], [right, bottom], [left, bottom]]
}

/// A straight stroke between two points.
fn stroke(from: Point, to: Point, width: f64) -> Vec<Point> {
    let length = (to[0] - from[0]).hypot(to[1] - from[1]);
    let along = [to[0] - from[0], to[1] - from[1]].map(|v| v / length * width / 2.);
    let [dx, dy] = [-along[1], along[0]];
    let ([x1, y1], [x2, y2]) = (from, to);
    vec![
        [x1 + dx, y1 + dy],
        [x2 + dx, y2 + dy],
        [x2 - dx, y2 - dy],
        [x1 - dx, y1 - dy],
    ]
}

/// Steps of 45 degrees clockwise from upwards.
fn arrow(turn: u8, ink: Ink) -> Vec<Piece> {
    let up: [Point; 9] = [
        [12., 1.],
        [21., 10.],
        [21., 16.],
        [15., 10.],
        [15., 23.],
        [9., 23.],
        [9., 10.],
        [3., 16.],
        [3., 10.],
    ];
    let (sin, cos) = (f64::from(turn) * FRAC_PI_4).sin_cos();
    // The tip of a slanted arrow lies in the corner.
    let shift = if turn % 2 == 1 { 1.2 } else { 0. };
    let moved = [sin.signum() * shift, -cos.signum() * shift];
    let points = up.iter().map(|[x, y]| {
        let [x, y] = [x - MIDDLE, y - MIDDLE];
        [
            MIDDLE + x * cos - y * sin + moved[0],
            MIDDLE + x * sin + y * cos + moved[1],
        ]
    });
    framed(points.collect(), ink)
}

fn flag(ink: Ink) -> Vec<Piece> {
    let mut pieces = vec![(block(5., 1., 7., 23.), RULE)];
    pieces.extend(framed(vec![[8., 2.], [20., 8.], [8., 14.]], ink));
    pieces
}

/// Where the corners of a light are round.
fn rimmed(ink: Ink) -> Vec<Piece> {
    let corner = |x: f64, y: f64, start: f64| {
        (0..=4).map(move |step| {
            let (sin, cos) = (start + PI / 8. * f64::from(step)).sin_cos();
            [x + 2. * cos, y + 2. * sin]
        })
    };
    let frame: Vec<Point> = corner(21., 21., 0.)
        .chain(corner(3., 21., PI / 2.))
        .chain(corner(3., 3., PI))
        .chain(corner(21., 3., PI * 1.5))
        .collect();
    let mut pieces = framed(frame, BLACK);
    pieces.push((ring([MIDDLE; 2], 7.), ink[0]));
    pieces
}

fn cross(reach: f64, width: f64) -> Vec<Point> {
    // One outline for both bars, so that it can have an edge.
    let half = width / 2. * std::f64::consts::SQRT_2;
    let [low, high] = [MIDDLE - reach, MIDDLE + reach];
    vec![
        [low, low + half],
        [low + half, low],
        [MIDDLE, MIDDLE - half],
        [high - half, low],
        [high, low + half],
        [MIDDLE + half, MIDDLE],
        [high, high - half],
        [high - half, high],
        [MIDDLE, MIDDLE + half],
        [low + half, high],
        [low, high - half],
        [MIDDLE - half, MIDDLE],
    ]
}

fn check(points: [Point; 3], width: f64) -> Vec<Point> {
    let [start, low, end] = points;
    let [a, b] = [stroke(start, low, width), stroke(low, end, width)];
    let inner = crossing([a[2], a[3]], [b[2], b[3]]);
    let outer = crossing([a[0], a[1]], [b[0], b[1]]);
    vec![a[0], outer, b[1], b[2], inner, a[3]]
}

fn symbol(index: u8) -> Vec<Piece> {
    let (ink, shapes) = match index {
        0 => (RED, vec![cross(5.5, 2.6)]),
        1 => (
            YELLOW,
            vec![block(10.5, 5., 13.5, 15.), block(10.5, 17., 13.5, 19.5)],
        ),
        _ => (
            GREEN,
            vec![check([[5.5, 12.5], [10., 17.5], [18.5, 7.5]], 2.6)],
        ),
    };
    let mut pieces = disk(ink);
    pieces.extend(shapes.into_iter().map(|shape| (shape, WHITE)));
    pieces
}

fn plain_symbol(index: u8) -> Vec<Piece> {
    match index {
        0 => framed(cross(10.8, 5.), CORAL),
        1 => {
            let mut pieces = framed(vec![[8., 1.], [15., 1.], [13.8, 16.], [9.2, 16.]], YELLOW);
            pieces.push((ring([11.5, 20.], 3.), YELLOW[1]));
            pieces.push((ring([11.5, 20.], 2.), YELLOW[0]));
            pieces
        }
        _ => framed(check([[3., 12.5], [9., 19.], [21., 4.]], 4.2), GREEN),
    }
}

/// The share of the disk that is dark, clockwise from the top.
fn quarters(count: u8) -> Vec<Piece> {
    let mut pieces = disk(if count == 4 { BLACK } else { CLEAR });
    if (1..4).contains(&count) {
        let mut sector = vec![[MIDDLE; 2]];
        let steps = u32::from(count) * 12;
        for step in 0..=steps {
            let (sin, cos) = (TAU * f64::from(step) / 48.).sin_cos();
            sector.push([MIDDLE + 10. * sin, MIDDLE - 10. * cos]);
        }
        pieces.push((sector, BLACK[0]));
    }
    pieces
}

fn star(filled: u8) -> Vec<Piece> {
    let points = |count: std::ops::Range<u32>| {
        count.map(|i| {
            let reach = if i % 2 == 0 { 11.5 } else { 4.6 };
            let (sin, cos) = (PI * f64::from(i) / 5.).sin_cos();
            [MIDDLE + reach * sin, 12.6 - reach * cos]
        })
    };
    let mut pieces = framed(
        points(0..10).collect(),
        if filled == 2 { YELLOW } else { CLEAR },
    );
    if filled == 1 {
        // The left half, from the lowest point to the tip.
        let half: Vec<_> = points(5..11).collect();
        pieces.extend(framed(half, YELLOW));
    }
    pieces
}

/// Rising bars, of which the first ones are blue.
fn rating(filled: u8) -> Vec<Piece> {
    let heights = [9., 13.5, 18., 22.];
    let bars = heights.iter().zip(0u8..).map(|(height, i)| {
        let left = 1. + 5. * f64::from(i);
        let ink = if i < filled { BLUE } else { EMPTY };
        framed(block(left, 23. - height, left + 6., 23.), ink)
    });
    bars.flatten().collect()
}

/// Four boxes, filled from below.
fn boxes(filled: u8) -> Vec<Piece> {
    let places = [[0., 11.5], [11.5, 11.5], [0., 0.], [11.5, 0.]];
    let boxes = places.iter().zip(0u8..).map(|([x, y], i)| {
        let ink = if i < filled { BLUE } else { EMPTY };
        framed(block(*x, *y, x + 12., y + 12.), ink)
    });
    boxes.flatten().collect()
}

fn triangle(index: u8) -> Vec<Piece> {
    match index {
        0 => framed(vec![[1., 6.5], [23., 6.5], [12., 18.5]], RED),
        1 => framed(block(1., 8., 23., 16.), YELLOW),
        _ => framed(vec![[1., 17.5], [23., 17.5], [12., 5.5]], GREEN),
    }
}

fn sign(index: u8) -> Vec<Piece> {
    match index {
        0 => framed(vec![[12., 1.], [23., 12.], [12., 23.], [1., 12.]], RED),
        1 => framed(vec![[12., 2.], [23., 21.5], [1., 21.5]], YELLOW),
        _ => disk(GREEN),
    }
}

/// The shapes of one icon from the lowest to the highest of its set, painted in this order.
pub fn icon(set: IconSet, index: u8) -> Vec<Piece> {
    let three = [RED, YELLOW, GREEN][usize::from(index.min(2))];
    // From downwards over the right to upwards.
    let turns = match set {
        Arrows3 | GrayArrows3 => [4, 2, 0, 0, 0],
        Arrows4 | GrayArrows4 => [4, 3, 1, 0, 0],
        _ => [4, 3, 2, 1, 0],
    };
    let turn = turns[usize::from(index.min(4))];
    let color = match turn {
        4 => RED,
        0 => GREEN,
        _ => YELLOW,
    };
    match set {
        Arrows3 | Arrows4 | Arrows5 => arrow(turn, color),
        GrayArrows3 | GrayArrows4 | GrayArrows5 => arrow(turn, GRAY),
        Flags3 => flag(three),
        Lights3 => disk(three),
        RimmedLights3 => rimmed(three),
        Signs3 => sign(index),
        Symbols3 => symbol(index),
        PlainSymbols3 => plain_symbol(index),
        Stars3 => star(index),
        Triangles3 => triangle(index),
        RedToBlack4 => disk([BLACK, SILVER, PINK, CORAL][usize::from(index.min(3))]),
        Lights4 => disk([BLACK, RED, YELLOW, GREEN][usize::from(index.min(3))]),
        Rating4 => rating(index + 1),
        Rating5 => rating(index),
        Quarters5 => quarters(index),
        Boxes5 => boxes(index),
    }
}
