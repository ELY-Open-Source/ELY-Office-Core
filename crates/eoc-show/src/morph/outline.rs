//! Closed and open cubic contours in fractions of the shape's own box.
use eoc_model::{Segment, VectorPath};

type Point = [f64; 2];
type Curve = [Point; 3];

const MAX_CURVES: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
struct Contour {
    start: Point,
    curves: Vec<Curve>,
    closed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Outline {
    contours: Vec<Contour>,
    even_odd: bool,
}

pub(super) fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn between(a: Point, b: Point, t: f64) -> Point {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t)]
}

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn line(from: Point, to: Point) -> Curve {
    [between(from, to, 1. / 3.), between(from, to, 2. / 3.), to]
}

impl Contour {
    fn point(&self, index: usize) -> Point {
        if index == 0 {
            self.start
        } else {
            self.curves[index - 1][2]
        }
    }

    fn area(&self) -> f64 {
        let mut last = self.start;
        let mut sum = 0.;
        for point in self.curves.iter().flatten() {
            sum += last[0] * point[1] - point[0] * last[1];
            last = *point;
        }
        sum + last[0] * self.start[1] - self.start[0] * last[1]
    }

    fn reversed(&self) -> Self {
        let curves = (0..self.curves.len())
            .rev()
            .map(|i| [self.curves[i][1], self.curves[i][0], self.point(i)])
            .collect();
        Self {
            start: self.point(self.curves.len()),
            curves,
            closed: self.closed,
        }
    }

    fn split_to(&mut self, count: usize) {
        while self.curves.len() < count {
            let length = |i: usize| {
                let [a, b, c] = self.curves[i];
                distance(self.point(i), a) + distance(a, b) + distance(b, c)
            };
            let at = (0..self.curves.len())
                .max_by(|&a, &b| length(a).total_cmp(&length(b)).then(b.cmp(&a)))
                .unwrap_or_default();
            let from = self.point(at);
            let [a, b, c] = self.curves[at];
            let (ab, bc, first) = (
                between(a, b, 0.5),
                between(b, c, 0.5),
                between(from, a, 0.5),
            );
            let (left, right) = (between(first, ab, 0.5), between(ab, bc, 0.5));
            let middle = between(left, right, 0.5);
            self.curves[at] = [first, left, middle];
            self.curves.insert(at + 1, [right, bc, c]);
        }
    }

    /// Starts a closed contour at the vertex that keeps total vertex travel smallest.
    fn align(&mut self, target: &Self) {
        let count = self.curves.len();
        let travel = |shift: usize| -> f64 {
            (0..count)
                .map(|i| distance(self.point((i + shift) % count), target.point(i)).powi(2))
                .sum()
        };
        let mut best = (0, travel(0));
        for shift in 1..count {
            let sum = travel(shift);
            if sum < best.1 - 1e-9 {
                best = (shift, sum);
            }
        }
        self.start = self.point(best.0);
        self.curves.rotate_left(best.0);
    }
}

impl Outline {
    pub fn rectangle() -> Self {
        let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        Self {
            contours: vec![Contour {
                start: corners[0],
                curves: (0..4)
                    .map(|i| line(corners[i], corners[(i + 1) % 4]))
                    .collect(),
                closed: true,
            }],
            even_odd: false,
        }
    }

    /// Quarter arcs between the diagonals, so that they correspond to the sides of a rectangle.
    pub fn ellipse() -> Self {
        let kappa = 4. / 3. * (std::f64::consts::PI / 8.).tan();
        let at = |i: usize| {
            let angle = (i as f64 * 90. - 135.).to_radians();
            [angle.cos() / 2., angle.sin() / 2.]
        };
        let curves = (0..4)
            .map(|i| {
                let (a, b) = (at(i), at(i + 1));
                [
                    [a[0] - kappa * a[1], a[1] + kappa * a[0]],
                    [b[0] + kappa * b[1], b[1] - kappa * b[0]],
                    b,
                ]
                .map(|p| p.map(|v| v + 0.5))
            })
            .collect();
        Self {
            contours: vec![Contour {
                start: at(0).map(|v| v + 0.5),
                curves,
                closed: true,
            }],
            even_odd: false,
        }
    }

    pub fn path(path: &VectorPath, [width, height]: [f64; 2]) -> Self {
        let unit = |[x, y]: [i64; 2]| [x as f64 / width, y as f64 / height];
        let mut contours: Vec<Contour> = Vec::new();
        for &segment in &path.segments {
            if let Segment::Move(at) = segment {
                contours.push(Contour {
                    start: unit(at),
                    curves: Vec::new(),
                    closed: false,
                });
                continue;
            }
            let Some(contour) = contours.last_mut() else {
                continue;
            };
            let from = contour.point(contour.curves.len());
            match segment {
                Segment::Move(_) => {}
                Segment::Line(to) => contour.curves.push(line(from, unit(to))),
                Segment::Quadratic(control, to) => {
                    let (control, to) = (unit(control), unit(to));
                    contour.curves.push([
                        between(from, control, 2. / 3.),
                        between(to, control, 2. / 3.),
                        to,
                    ]);
                }
                Segment::Cubic(a, b, to) => contour.curves.push([a, b, to].map(unit)),
                Segment::Close => {
                    if distance(from, contour.start) > 1e-9 {
                        let start = contour.start;
                        contour.curves.push(line(from, start));
                    }
                    contour.closed = true;
                }
            }
        }
        contours.retain(|c| !c.curves.is_empty());
        Self {
            contours,
            even_odd: path.even_odd,
        }
    }

    pub fn vector(&self, [width, height]: [f64; 2]) -> VectorPath {
        let emu = |[x, y]: Point| [(x * width).round() as i64, (y * height).round() as i64];
        let mut segments = Vec::new();
        for contour in &self.contours {
            segments.push(Segment::Move(emu(contour.start)));
            for curve in &contour.curves {
                let [a, b, c] = curve.map(emu);
                segments.push(Segment::Cubic(a, b, c));
            }
            if contour.closed {
                segments.push(Segment::Close);
            }
        }
        VectorPath {
            segments,
            even_odd: self.even_odd,
        }
    }

    /// Both outlines with corresponding curves, or None if their topology differs.
    pub fn correspond(&self, other: &Self) -> Option<(Self, Self)> {
        let (mut a, mut b) = (self.clone(), other.clone());
        let same =
            |x: &Contour, y: &Contour| x.closed == y.closed && x.curves.len() == y.curves.len();
        let count = a.contours.len();
        if count == 0 || count != b.contours.len() {
            return None;
        }
        if a.even_odd != b.even_odd {
            if count > 1 {
                return None;
            }
            b.even_odd = a.even_odd;
        }
        if a.contours
            .iter()
            .zip(&b.contours)
            .all(|(x, y)| same(x, y) && (!x.closed || x.area().signum() == y.area().signum()))
        {
            return Some((a, b));
        }
        // More than one hole has no defined correspondence between different shapes.
        if count > 2 {
            return None;
        }
        for outline in [&mut a, &mut b] {
            outline
                .contours
                .sort_by(|x, y| y.area().abs().total_cmp(&x.area().abs()));
        }
        let turn = |o: &Self| {
            o.contours
                .iter()
                .map(|c| c.area().signum())
                .product::<f64>()
        };
        if count == 2 && !a.even_odd && turn(&a) != turn(&b) {
            return None;
        }
        for (x, y) in a.contours.iter_mut().zip(&mut b.contours) {
            if x.closed != y.closed {
                return None;
            }
            let curves = x.curves.len().max(y.curves.len());
            if curves > MAX_CURVES {
                return None;
            }
            x.split_to(curves);
            y.split_to(curves);
            if x.closed {
                if x.area().signum() != y.area().signum() {
                    *y = y.reversed();
                }
                y.align(x);
            }
        }
        Some((a, b))
    }

    pub fn mix(&self, other: &Self, t: f64) -> Self {
        let contours = self
            .contours
            .iter()
            .zip(&other.contours)
            .map(|(a, b)| Contour {
                start: between(a.start, b.start, t),
                curves: a
                    .curves
                    .iter()
                    .zip(&b.curves)
                    .map(|(x, y)| std::array::from_fn(|i| between(x[i], y[i], t)))
                    .collect(),
                closed: a.closed,
            })
            .collect();
        Self {
            contours,
            even_odd: self.even_odd,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[[i64; 2]], hole: Option<&[[i64; 2]]>) -> Outline {
        let mut segments = Vec::new();
        for ring in [Some(points), hole].into_iter().flatten() {
            segments.push(Segment::Move(ring[0]));
            segments.extend(ring[1..].iter().map(|&p| Segment::Line(p)));
            segments.push(Segment::Close);
        }
        Outline::path(
            &VectorPath {
                segments,
                even_odd: false,
            },
            [100., 100.],
        )
    }

    #[test]
    fn a_reversed_and_rotated_square_keeps_its_area_during_the_whole_morph() {
        let clockwise = Outline::rectangle();
        let other = polygon(&[[100, 100], [100, 0], [0, 0], [0, 100]], None);
        let (a, b) = clockwise.correspond(&other).unwrap();
        for t in [0., 0.25, 0.5, 1.] {
            assert!((a.mix(&b, t).contours[0].area().abs() - 2.).abs() < 1e-9);
        }
    }

    #[test]
    fn splitting_keeps_both_end_shapes_and_an_ellipse_grows_into_a_rectangle() {
        let triangle = polygon(&[[0, 0], [100, 0], [50, 100]], None);
        let (a, b) = triangle.correspond(&Outline::rectangle()).unwrap();
        assert_eq!(a.contours[0].curves.len(), 4);
        assert!((a.contours[0].area().abs() - 1.).abs() < 1e-9);
        assert!((b.contours[0].area().abs() - 2.).abs() < 1e-9);
        let (round, square) = Outline::ellipse()
            .correspond(&Outline::rectangle())
            .unwrap();
        let half = round.mix(&square, 0.5).contours[0].area();
        assert!(round.contours[0].area() < half && half < square.contours[0].area());
    }

    #[test]
    fn different_hole_counts_have_no_correspondence() {
        let hole: &[[i64; 2]] = &[[25, 25], [25, 75], [75, 75], [75, 25]];
        let ring = polygon(&[[0, 0], [100, 0], [100, 100], [0, 100]], Some(hole));
        assert!(ring.correspond(&Outline::rectangle()).is_none());
        assert!(ring.correspond(&ring).is_some());
    }
}
