//! Gradients that run outwards from the inside of a shape, measured on pictures of PowerPoint
//! 16.0.20625 with a mean error below 1 %.
use eoc_model::{CenterForm, Fill};

/// A gradient from the inside at the size of its shape. Places count from the top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CenterAxis {
    /// Every ray from the focus reaches the last color on the circle.
    Circle {
        focus: [f64; 2],
        center: [f64; 2],
        radius: f64,
    },
    Ellipse {
        center: [f64; 2],
        radii: [f64; 2],
    },
    /// Left, top, right and bottom of the area with the first color and of the last color's edge.
    Rectangle {
        inner: [f64; 4],
        outer: [f64; 4],
    },
}

impl CenterAxis {
    /// None for any other fill.
    pub fn new(fill: &Fill, [width, height]: [f64; 2]) -> Option<Self> {
        let Fill::Center {
            form, focus, area, ..
        } = fill
        else {
            return None;
        };
        let inset = |[l, t, r, b]: [f64; 4], [left, top, right, bottom]: [f64; 4]| {
            let (w, h) = ((r - l) / 100_000., (b - t) / 100_000.);
            [l + left * w, t + top * h, r - right * w, b - bottom * h]
        };
        let outer = inset([0., 0., width, height], area.map(f64::from));
        let inner = inset(outer, focus.map(f64::from));
        let middle = |[l, t, r, b]: [f64; 4]| [(l + r) / 2., (t + b) / 2.];
        let [w, h] = [outer[2] - outer[0], outer[3] - outer[1]];
        Some(match form {
            CenterForm::Circle => Self::Circle {
                focus: middle(inner),
                center: middle(outer),
                radius: w.hypot(h) / 2.,
            },
            CenterForm::Ellipse => Self::Ellipse {
                center: middle(outer),
                radii: [w / 2., h / 2.],
            },
            CenterForm::Rectangle => Self::Rectangle { inner, outer },
        })
    }

    /// The part of the way from the first to the last color.
    pub fn share(&self, [x, y]: [f64; 2]) -> f64 {
        let share = match *self {
            Self::Circle {
                focus,
                center,
                radius,
            } => {
                // The circle of this share has its center as far along the way to the last one.
                let [px, py] = [x - focus[0], y - focus[1]];
                let [cx, cy] = [center[0] - focus[0], center[1] - focus[1]];
                let a = cx * cx + cy * cy - radius * radius;
                let b = px * cx + py * cy;
                let c = px * px + py * py;
                if c == 0. {
                    0.
                } else if a.abs() < 1e-9 * radius * radius {
                    // The focus lies on the circle. What is behind it has the last color.
                    if b > 0. { c / (2. * b) } else { 1. }
                } else {
                    (b - (b * b - a * c).max(0.).sqrt()) / a
                }
            }
            Self::Ellipse { center, radii } => {
                ((x - center[0]) / radii[0]).hypot((y - center[1]) / radii[1])
            }
            Self::Rectangle { inner, outer } => [
                (inner[0] - x, inner[0] - outer[0]),
                (inner[1] - y, inner[1] - outer[1]),
                (x - inner[2], outer[2] - inner[2]),
                (y - inner[3], outer[3] - inner[3]),
            ]
            .into_iter()
            .filter(|(_, whole)| *whole > 0.)
            .map(|(part, whole)| part / whole)
            .fold(0., f64::max),
        };
        share.clamp(0., 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_are_those_of_powerpoint() {
        // A shape of 200 by 120, read from PowerPoint's picture in steps of 1/255.
        let middle = [50_000; 4];
        let corner = [0, 0, 100_000, 100_000];
        let double = [0, 0, -100_000, -100_000];
        use CenterForm::*;
        for (form, focus, area, at, expected) in [
            (Circle, middle, [0; 4], [20., 60.], 0.686),
            (Circle, middle, [0; 4], [100., 0.], 0.514),
            (Circle, corner, [0; 4], [20., 60.], 0.357),
            (Circle, corner, [0; 4], [100., 0.], 0.5),
            (Circle, corner, double, [200., 0.], 0.5),
            (Rectangle, middle, [0; 4], [20., 60.], 0.8),
            (Rectangle, corner, [0; 4], [20., 60.], 0.5),
            (
                Rectangle,
                [20_000, 30_000, 50_000, 40_000],
                [0; 4],
                [20., 60.],
                0.5,
            ),
            (
                Rectangle,
                [20_000, 30_000, 50_000, 40_000],
                [0; 4],
                [60., 60.],
                0.,
            ),
            (Ellipse, middle, [0; 4], [20., 60.], 0.8),
        ] {
            let fill = Fill::Center {
                form,
                focus,
                area,
                stops: Vec::new(),
            };
            let share = CenterAxis::new(&fill, [200., 120.]).unwrap().share(at);
            assert!((share - expected).abs() < 0.01, "{fill:?} {at:?} {share}");
        }
    }
}
