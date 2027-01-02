//! How the box behind the plot area reaches the picture: as a slanted shift or seen by an eye.

use super::{Point, Rect};
use eoc_model::View3d;

/// Light on a face by the parts of its normal to the right, up and to the front, and the least of it.
/// Measured in Excel 16.0.20625, like the highlight.
const AMBIENT: f64 = 0.3745;
const LIGHT: Space = [0.2655, 0.3855, 0.6255];
const DARKEST: f64 = 0.4;
const HIGHLIGHT: f64 = 42.;
const SHARPNESS: i32 = 33;
/// The light on a disc comes from the left above the eye, whatever the eye sees.
const DISC_AMBIENT: f64 = 0.3954;
const DISC_LIGHT: Space = [-0.433, 0.433, 0.433];
const DISC_HIGHLIGHT: f64 = 38.;
/// The size of a box in perspective over the one that touches the edges of its room. The eye stays
/// where it is. Excel 16.0.20625.
const FILLED: f64 = 0.975;
/// Angles nearer to a quarter turn than this stand on it.
const EVEN: f64 = 1e-9;

/// Right, up and to the front, in pixels of the front of the box.
pub(super) type Space = [f64; 3];

pub(super) fn dot(a: Space, b: Space) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn minus(a: Space, b: Space) -> Space {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn cross(a: Space, b: Space) -> Space {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(super) fn unit(a: Space) -> Space {
    let length = dot(a, a).sqrt();
    a.map(|v| v / length)
}

pub(super) fn middle(points: &[Space]) -> Space {
    let sum = points.iter().fold([0.; 3], |sum, p| {
        [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]]
    });
    sum.map(|v| v / points.len() as f64)
}

/// The side of an edge on which its labels stand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Out {
    Left,
    Right,
    Below,
}

/// How far a box without right angles is turned. Excel 16.0.20625 chooses the edges by it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Facing {
    sin: f64,
    cos: f64,
}

impl Facing {
    /// None for a box with right angles.
    pub fn of(view: &View3d) -> Option<Self> {
        let (sin, cos) = f64::from(view.rotation).to_radians().sin_cos();
        (!view.right_angled).then_some(Self { sin, cos })
    }

    fn even(self) -> bool {
        self.sin * self.cos >= -EVEN
    }

    /// Labels of the axis along the front, or of the upright one on the left or the right.
    pub fn labels(self, x: bool, far: bool) -> Out {
        if x {
            if self.sin.abs() <= self.cos.abs() + EVEN {
                Out::Below
            } else if self.even() {
                Out::Left
            } else {
                Out::Right
            }
        } else if (self.cos >= -EVEN) != far {
            Out::Left
        } else {
            Out::Right
        }
    }

    /// The names of series that stand behind each other.
    pub fn names(self) -> Out {
        if self.sin.abs() >= self.cos.abs() - EVEN {
            Out::Below
        } else if self.even() {
            Out::Right
        } else {
            Out::Left
        }
    }
}

/// The eye that sees a box without right angles.
#[derive(Clone, Copy, Debug)]
struct Camera {
    facing: Facing,
    /// Sine and cosine of the elevation.
    tilt: [f64; 2],
    /// The middles of the picture and of the box.
    picture: Point,
    middle: Space,
    /// Where the eye looks, from the middle of the box.
    aim: [f64; 2],
    /// One part of the distance of the eye. 0 is endless.
    nearness: f64,
    floor: f64,
}

fn turned(facing: Facing, [sin, cos]: [f64; 2], [x, y, z]: Space) -> Space {
    let (x, z) = (
        x * facing.cos - z * facing.sin,
        x * facing.sin + z * facing.cos,
    );
    [x, y * cos - z * sin, y * sin + z * cos]
}

impl Camera {
    /// The sides of the cone of sight touch the outline of a body, each direction gives a distance,
    /// and the larger one holds. The outline comes in parts of the size that is the result.
    fn before(
        view: &View3d,
        facing: Facing,
        outline: impl Iterator<Item = Space>,
        room: Rect,
    ) -> (f64, Self) {
        let (sin, cos) = f64::from(view.elevation).to_radians().sin_cos();
        let tilt = [sin, cos];
        let size = [room.right - room.left, room.bottom - room.top];
        // The perspective is twice the angle from the lower to the upper edge of the room.
        let slope = (f64::from(view.perspective) / 4.).to_radians().tan() / size[1];
        let mut reach = [[f64::NEG_INFINITY; 2]; 2];
        for p in outline {
            let p = turned(facing, tilt, p);
            for (i, [high, low]) in reach.iter_mut().enumerate() {
                let sight = slope * size[i] * p[2];
                *high = high.max(p[i] + sight);
                *low = low.max(sight - p[i]);
            }
        }
        let scales = [0, 1].map(|i| size[i] / (reach[i][0] + reach[i][1]));
        let scale = FILLED * scales[0].min(scales[1]);
        let picture = room.center();
        let camera = Self {
            facing,
            tilt,
            picture,
            middle: [picture.x, -picture.y, 0.],
            aim: reach.map(|[high, low]| 0.5 * (high - low) * scale),
            nearness: 2. * slope,
            floor: -picture.y,
        };
        (scale, camera)
    }

    fn back(self, [x, y, z]: Space) -> Space {
        let [sin, cos] = self.tilt;
        let (y, z) = (y * cos + z * sin, z * cos - y * sin);
        let Facing { sin, cos } = self.facing;
        [x * cos + z * sin, y, z * cos - x * sin]
    }

    fn project(self, p: Space) -> Point {
        let [x, y, z] = turned(self.facing, self.tilt, minus(p, self.middle));
        let near = 1. / (1. - z * self.nearness);
        Point {
            x: self.picture.x + (x - self.aim[0]) * near,
            y: self.picture.y - (y - self.aim[1]) * near,
        }
    }

    /// The direction from a point to the eye.
    fn toward(self, at: Space) -> Space {
        let near = self.nearness;
        let eye = self.back([self.aim[0] * near, self.aim[1] * near, 1.]);
        [0, 1, 2].map(|i| eye[i] + (self.middle[i] - at[i]) * near)
    }
}

#[derive(Clone, Copy, Debug)]
enum Sight {
    /// How far one pixel of depth moves to the right and up.
    Slanted {
        right: f64,
        up: f64,
    },
    Eye(Camera),
}

/// An edge of the box along which labels stand, from the smallest to the largest place.
#[derive(Clone, Copy, Debug)]
pub(super) struct Edge {
    pub ends: [Point; 2],
    pub parts: [f64; 2],
    pub out: Out,
}

/// The depth of the box behind the plot area.
#[derive(Clone, Copy, Debug)]
pub(super) struct Depth {
    pub length: f64,
    sight: Sight,
    pub rows: usize,
    pub gap: f64,
    disc: bool,
}

impl Depth {
    pub fn slanted(length: f64, [right, up]: [f64; 2], rows: usize, gap: f64) -> Self {
        let sight = Sight::Slanted { right, up };
        Self {
            length,
            sight,
            rows,
            gap,
            disc: false,
        }
    }

    /// The front and the depth of a box that an eye sees in the whole room.
    pub fn seen(
        view: &View3d,
        facing: Facing,
        [tall, deep]: [f64; 2],
        room: Rect,
        rows: usize,
        gap: f64,
    ) -> (Rect, Self) {
        let corners = (0..8).map(|corner| {
            let signs = [0, 1, 2].map(|bit| if corner >> bit & 1 == 0 { -0.5 } else { 0.5 });
            [signs[0], signs[1] * tall, signs[2] * deep]
        });
        let (scale, mut camera) = Camera::before(view, facing, corners, room);
        let picture = camera.picture;
        let half = [0.5 * scale, 0.5 * scale * tall];
        let front = Rect {
            left: picture.x - half[0],
            top: picture.y - half[1],
            right: picture.x + half[0],
            bottom: picture.y + half[1],
        };
        let length = scale * deep;
        camera.middle[2] = -0.5 * length;
        camera.floor = -front.bottom;
        let depth = Self {
            length,
            sight: Sight::Eye(camera),
            rows,
            gap,
            disc: false,
        };
        (front, depth)
    }

    /// The diameter and the sight of a lying disc whose middle is that of the room. The thickness is
    /// a part of the diameter.
    pub fn disc(view: &View3d, thick: f64, room: Rect) -> (f64, Self) {
        let facing = Facing { sin: 0., cos: 1. };
        let rims = (0..360).flat_map(|degree| {
            let (sin, cos) = f64::from(degree).to_radians().sin_cos();
            [-0.5, 0.5].map(|side| [0.5 * sin, side * thick, 0.5 * cos])
        });
        let (scale, camera) = Camera::before(view, facing, rims, room);
        let depth = Self {
            length: 0.,
            sight: Sight::Eye(camera),
            rows: 1,
            gap: 0.,
            disc: true,
        };
        (scale, depth)
    }

    /// A box without right angles has labels along its slanted edges.
    pub fn facing(self) -> Option<Facing> {
        match self.sight {
            Sight::Slanted { .. } => None,
            Sight::Eye(camera) => Some(camera.facing),
        }
    }

    pub fn project(self, p: Space) -> Point {
        match self.sight {
            Sight::Slanted { right, up } => Point {
                x: p[0] - right * p[2],
                y: up * p[2] - p[1],
            },
            Sight::Eye(camera) => camera.project(p),
        }
    }

    /// A point of the front moved to a part of the depth, which is 0 in front and 1 at the back.
    pub fn at(self, p: Point, part: f64) -> Point {
        self.project([p.x, -p.y, -part * self.length])
    }

    fn toward(self, at: Space) -> Space {
        match self.sight {
            Sight::Slanted { right, up } => [right, up, 1.],
            Sight::Eye(camera) => camera.toward(at),
        }
    }

    /// The middle and the half size of a body along the depth.
    pub fn row(self, row: usize) -> [f64; 2] {
        let slot = self.length / self.rows as f64;
        [(row as f64 + 0.5) * slot, 0.5 * slot / (1. + self.gap)]
    }

    /// The part of the depth where the nearest face of the bodies of a row stands.
    pub fn front(self, row: usize) -> f64 {
        let [middle, half] = self.row(row);
        let near = if self.behind() { half } else { -half };
        (middle + near) / self.length
    }

    /// Seen from the other side, the value axis of a box with right angles stands at the back.
    pub fn turned(self) -> bool {
        match self.sight {
            Sight::Slanted { right, .. } => right < 0.,
            Sight::Eye(camera) => camera.facing.sin < -EVEN,
        }
    }

    /// The eye sees the back of the rows.
    fn behind(self) -> bool {
        self.facing().is_some_and(|facing| facing.cos < -EVEN)
    }

    /// The parts of the depth at the near end and at the wall behind the bodies.
    pub fn ends(self) -> [f64; 2] {
        if self.behind() { [1., 0.] } else { [0., 1.] }
    }

    /// Seen from below, the floor and everything along it are hidden.
    pub fn below(self) -> bool {
        match self.sight {
            Sight::Slanted { up, .. } => up < 0.,
            Sight::Eye(camera) => {
                let [x, _, z] = camera.middle;
                camera.toward([x, camera.floor, z])[1] < 0.
            }
        }
    }

    pub fn faces(self, normal: Space, at: Space) -> bool {
        dot(normal, self.toward(at)) > 1e-9
    }

    /// Grows towards the eye along one direction, for the nearest place between two ends.
    pub fn near(self, direction: usize, ends: [f64; 2]) -> f64 {
        let [low, high] = [ends[0].min(ends[1]), ends[0].max(ends[1])];
        let sight = self.toward([0.; 3])[direction];
        let eye = match self.sight {
            Sight::Eye(camera) if camera.nearness > 0. => sight / camera.nearness,
            _ => return if sight < 0. { -high } else { low },
        };
        -(low - eye).max(eye - high).max(0.)
    }

    pub fn lit(self, rgba: [u8; 4], normal: Space, at: Space) -> [u8; 4] {
        let (ambient, sun, highlight) = match self.sight {
            Sight::Eye(camera) if self.disc => {
                (DISC_AMBIENT, camera.back(DISC_LIGHT), DISC_HIGHLIGHT)
            }
            _ => {
                // The light comes from the side that the eye sees.
                let mut sun = LIGHT;
                if self.facing().is_some() {
                    sun[0] *= if self.turned() { -1. } else { 1. };
                    sun[2] *= if self.behind() { -1. } else { 1. };
                }
                (AMBIENT, sun, HIGHLIGHT)
            }
        };
        let (view, toward) = (unit(self.toward(at)), unit(sun));
        let half = unit([0, 1, 2].map(|i| view[i] + toward[i]));
        let light = (ambient + dot(normal, sun).max(0.)).max(DARKEST);
        let shine = highlight * dot(normal, half).max(0.).powi(SHARPNESS);
        let [r, g, b, a] = rgba;
        let [r, g, b] = [r, g, b].map(|c| (f64::from(c) * light + shine).round().min(255.) as u8);
        [r, g, b, a]
    }

    /// The edge with the labels of an axis of a box without right angles.
    pub fn edge(self, facing: Facing, plot: Rect, x: bool, far: bool) -> Edge {
        let [near, _] = self.ends();
        let (from, to, part) = if x {
            (plot.left, plot.right, near)
        } else {
            let side = if far { plot.right } else { plot.left };
            (side, side, if facing.even() == far { 1. } else { 0. })
        };
        let high = if x { plot.bottom } else { plot.top };
        Edge {
            ends: [(from, plot.bottom), (to, high)].map(|(x, y)| Point { x, y }),
            parts: [part; 2],
            out: facing.labels(x, far),
        }
    }

    /// The edge of the floor with the names of the rows.
    pub fn names_edge(self, facing: Facing, plot: Rect) -> Edge {
        let x = if self.turned() { plot.left } else { plot.right };
        let corner = Point { x, y: plot.bottom };
        Edge {
            ends: [corner; 2],
            parts: [0., 1.],
            out: facing.names(),
        }
    }

    /// A place on an edge, in parts of its length.
    pub fn along(self, edge: Edge, place: f64) -> Point {
        let mix = |[a, b]: [f64; 2]| a + (b - a) * place;
        let p = Point {
            x: mix(edge.ends.map(|p| p.x)),
            y: mix(edge.ends.map(|p| p.y)),
        };
        self.at(p, mix(edge.parts))
    }

    /// How long an edge is for the labels that stand along it.
    pub fn span(self, edge: Edge) -> f64 {
        let [a, b] = [0., 1.].map(|place| self.along(edge, place));
        if edge.out == Out::Below {
            (b.x - a.x).abs()
        } else {
            (b.y - a.y).abs()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Corners of the walls behind four categories and three rows of series in Excel 16.0.20625, in
    /// points, for elevation, rotation, depth and perspective and for a height in percent.
    type Seen<'a> = ([i32; 4], Option<u16>, &'a [[f64; 2]]);
    const WALLS: [Seen<'_>; 13] = [
        (
            [15, 20, 100, 30],
            None,
            &[
                [133.3, 130.2],
                [130.5, 15.1],
                [412.4, 29.6],
                [404.9, 157.0],
                [16.6, 49.2],
                [25.0, 193.1],
                [362.4, 237.0],
            ],
        ),
        (
            [15, 20, 100, 0],
            None,
            &[
                [101.9, 150.3],
                [101.5, 13.7],
                [411.6, 42.8],
                [411.6, 179.5],
                [16.7, 73.7],
                [16.7, 210.8],
                [327.1, 240.1],
            ],
        ),
        (
            [15, 20, 100, 60],
            None,
            &[
                [151.1, 116.2],
                [147.3, 20.4],
                [395.1, 22.4],
                [383.0, 137.2],
                [17.1, 25.8],
                [33.8, 171.0],
                [386.8, 224.7],
            ],
        ),
        (
            [15, 20, 100, 90],
            None,
            &[
                [157.0, 119.9],
                [152.8, 42.9],
                [357.0, 40.6],
                [344.8, 137.1],
                [17.5, 35.9],
                [40.5, 168.7],
                [372.1, 230.8],
            ],
        ),
        (
            [15, 45, 100, 30],
            None,
            &[
                [187.0, 120.7],
                [186.3, 13.2],
                [408.2, 44.0],
                [400.6, 176.3],
                [19.4, 35.0],
                [26.7, 160.1],
                [240.1, 239.5],
            ],
        ),
        (
            [15, 110, 100, 30],
            None,
            &[
                [52.1, 59.0],
                [186.5, 13.1],
                [187.3, 122.8],
                [59.2, 205.6],
                [385.0, 23.1],
                [379.1, 140.6],
                [313.0, 239.5],
            ],
        ),
        (
            [15, 200, 100, 30],
            None,
            &[
                [133.3, 130.2],
                [130.5, 15.1],
                [412.4, 29.6],
                [404.9, 157.0],
                [16.6, 49.2],
                [25.0, 193.1],
                [362.4, 237.0],
            ],
        ),
        (
            [15, 340, 100, 30],
            None,
            &[
                [15.8, 29.6],
                [297.8, 15.1],
                [295.1, 130.2],
                [23.3, 157.0],
                [411.6, 49.2],
                [403.2, 193.1],
                [65.7, 237.0],
            ],
        ),
        (
            [60, 20, 100, 30],
            None,
            &[
                [155.5, 61.9],
                [150.4, 13.6],
                [342.0, 70.2],
                [331.7, 115.7],
                [89.7, 135.5],
                [100.1, 177.7],
                [288.7, 240.2],
            ],
        ),
        (
            [-20, 20, 100, 30],
            None,
            &[
                [138.7, 134.7],
                [389.2, 103.4],
                [397.7, 218.7],
                [135.3, 240.5],
                [33.1, 190.0],
                [42.4, 62.3],
            ],
        ),
        (
            [15, 20, 300, 30],
            None,
            &[
                [232.7, 84.0],
                [233.1, 13.1],
                [403.8, 21.3],
                [399.5, 96.8],
                [32.0, 91.6],
                [38.1, 204.1],
                [298.3, 239.0],
            ],
        ),
        (
            [15, 20, 100, 30],
            Some(200),
            &[
                [178.4, 192.1],
                [176.3, 13.6],
                [298.5, 19.7],
                [294.0, 206.2],
                [136.4, 26.9],
                [140.8, 223.0],
                [266.9, 240.0],
            ],
        ),
        (
            [40, 50, 100, 60],
            Some(70),
            &[
                [201.6, 85.6],
                [200.0, 13.3],
                [333.3, 85.6],
                [316.3, 165.6],
                [86.8, 54.5],
                [103.4, 131.7],
                [210.4, 239.8],
            ],
        ),
    ];

    #[test]
    fn an_eye_sees_the_corners_of_the_box_where_excel_draws_them() {
        let room = Rect {
            left: 10.9,
            top: 10.9,
            right: 417.3,
            bottom: 242.9,
        };
        for ([elevation, rotation, deep, perspective], height, corners) in WALLS {
            let view = View3d {
                elevation: elevation as i8,
                rotation: rotation as u16,
                height,
                depth: deep as u16,
                perspective: perspective as u8,
                ..View3d::default()
            };
            let tall = height.map_or(232. / 406.4, |height| f64::from(height) / 100.);
            let facing = Facing::of(&view).unwrap();
            let size = [0.75 * tall, 0.75 * f64::from(deep) / 100.];
            let (front, depth) = Depth::seen(&view, facing, size, room, 3, 1.5);
            let mut ours = Vec::new();
            for x in [front.left, front.right] {
                for y in [front.top, front.bottom] {
                    ours.extend([0., 1.].map(|part| depth.at(Point { x, y }, part)));
                }
            }
            for &[x, y] in corners {
                let near = |p: &Point| (p.x - x).hypot(p.y - y);
                let off = ours.iter().map(near).fold(f64::MAX, f64::min);
                assert!(off < 0.85, "{rotation} {elevation}: {x} {y} is {off} away");
            }
        }
    }

    #[test]
    fn the_far_wall_and_the_sides_of_the_labels_follow_the_turn() {
        use Out::{Below, Left, Right};
        for (rotation, categories, values, names, wall) in [
            (0, Below, Left, Right, 1.),
            (45, Below, Left, Below, 1.),
            (70, Left, Left, Below, 1.),
            (110, Right, Right, Below, 0.),
            (160, Below, Right, Left, 0.),
            (200, Below, Right, Right, 0.),
            (250, Left, Right, Below, 0.),
            (290, Right, Left, Below, 1.),
            (340, Below, Left, Left, 1.),
        ] {
            let view = View3d {
                elevation: 15,
                rotation,
                ..View3d::default()
            };
            let facing = Facing::of(&view).unwrap();
            let sides = [facing.labels(true, false), facing.labels(false, false)];
            assert_eq!(sides, [categories, values], "{rotation}");
            assert_eq!(facing.names(), names, "{rotation}");
            let room = Rect {
                left: 0.,
                top: 0.,
                right: 400.,
                bottom: 230.,
            };
            let (_, depth) = Depth::seen(&view, facing, [0.5, 0.5], room, 2, 1.);
            assert_eq!(depth.ends(), [1. - wall, wall], "{rotation}");
            assert_eq!(depth.turned(), rotation > 180);
            assert!(!depth.below());
        }
    }

    /// The width and height of a chart, elevation, height and perspective, the outline of the disc
    /// that Excel 16.0.20625 draws, and the point where its slices meet, in points.
    type Disc = ([f64; 2], [i16; 3], [f64; 4], [f64; 2]);
    const DISCS: [Disc; 6] = [
        (
            [428.4, 254.],
            [30, 100, 30],
            [21.5, 13.5, 407., 239.5],
            [214.1, 87.3],
        ),
        (
            [428.4, 254.],
            [15, 100, 30],
            [16.8, 47.8, 411.8, 187.8],
            [213.9, 80.8],
        ),
        (
            [428.4, 254.],
            [45, 100, 30],
            [68.8, 13.8, 359.8, 239.8],
            [214.1, 102.9],
        ),
        (
            [428.4, 254.],
            [30, 200, 30],
            [49.3, 13.8, 379.5, 239.5],
            [214., 77.1],
        ),
        (
            [428.4, 254.],
            [30, 100, 60],
            [17.3, 17., 411.3, 231.],
            [214., 68.5],
        ),
        (
            [428.4, 410.4],
            [30, 100, 30],
            [16.3, 80., 412., 313.8],
            [214., 163.9],
        ),
    ];

    fn disc([wide, high]: [f64; 2], [elevation, height, perspective]: [i16; 3]) -> (f64, Depth) {
        let view = View3d {
            elevation: elevation as i8,
            perspective: perspective as u8,
            ..View3d::default()
        };
        let room = Rect {
            left: 11.,
            top: 11.,
            right: wide - 11.,
            bottom: high - 11.,
        };
        Depth::disc(&view, 0.0012 * f64::from(height), room)
    }

    #[test]
    fn a_disc_is_as_large_as_excel_draws_it() {
        for (size, view, outline, [x, y]) in DISCS {
            let (diameter, depth) = disc(size, view);
            let high = 0.5 * diameter * 0.0012 * f64::from(view[1]);
            let middle = size.map(|length| 0.5 * length);
            let mut ours = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
            for degree in 0..360 {
                let (sin, cos) = f64::from(degree).to_radians().sin_cos();
                for level in [high, -high] {
                    let (right, near) = (0.5 * diameter * sin, 0.5 * diameter * cos);
                    let p = depth.project([middle[0] + right, level - middle[1], near]);
                    ours = [
                        ours[0].min(p.x),
                        ours[1].min(p.y),
                        ours[2].max(p.x),
                        ours[3].max(p.y),
                    ];
                }
            }
            for (ours, theirs) in ours.into_iter().zip(outline) {
                assert!((ours - theirs).abs() < 0.7, "{view:?}: {ours} {theirs}");
            }
            let tip = depth.project([middle[0], high - middle[1], 0.]);
            assert!((tip.x - x).hypot(tip.y - y) < 0.7, "{view:?}: {tip:?}");
        }
    }

    #[test]
    fn a_disc_is_lit_from_the_left_above_the_eye() {
        for (elevation, top, wall) in [
            (15, 237, [(120, 102), (180, 179), (210, 224), (230, 236)]),
            (30, 251, [(120, 102), (180, 141), (210, 191), (250, 219)]),
            (60, 255, [(120, 102), (180, 102), (220, 141), (240, 177)]),
        ] {
            let (_, depth) = disc([428.4, 254.], [elevation, 100, 30]);
            let at = [214.2, -127., 0.];
            let red = |normal| depth.lit([255, 0, 0, 255], normal, at)[0];
            assert!(red([0., 1., 0.]).abs_diff(top) <= 3, "{elevation}");
            for (degree, shade) in wall {
                let (sin, cos) = f64::from(degree).to_radians().sin_cos();
                let ours = red([sin, 0., -cos]);
                assert!(ours.abs_diff(shade) <= 3, "{elevation} {degree}: {ours}");
            }
        }
    }
}
