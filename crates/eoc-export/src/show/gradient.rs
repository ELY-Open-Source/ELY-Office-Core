use std::borrow::Cow;

use eoc_model::{ColorStop, Fill};
use eoc_render::{CenterAxis, Rotation};

pub(crate) enum Axis {
    Linear { start: [f64; 2], end: [f64; 2] },
    Radial { center: [f64; 2], radius: f64 },
    Center(CenterAxis),
}

pub(crate) struct Gradient<'a> {
    pub axis: Axis,
    pub stops: Cow<'a, [ColorStop]>,
}

impl<'a> Gradient<'a> {
    pub fn new(fill: &'a Fill, [width, height]: [u64; 2]) -> Option<Self> {
        let (axis, stops) = match fill {
            Fill::Linear { angle, stops } => {
                let (dx, dy) = Rotation::new(*angle).apply(1., 0., 0., 0.);
                let w = width as f64;
                let h = height as f64;
                let span = dx.abs() * w + dy.abs() * h;
                let start = [(w - dx * span) / 2., (h - dy * span) / 2.];
                let end = [(w + dx * span) / 2., (h + dy * span) / 2.];
                (Axis::Linear { start, end }, eoc_render::blended(stops))
            }
            Fill::Radial {
                center,
                radius_emu,
                stops,
            } => (
                Axis::Radial {
                    center: center.map(|v| v as f64),
                    radius: *radius_emu as f64,
                },
                Cow::Borrowed(stops.as_slice()),
            ),
            Fill::Center { stops, .. } => (
                Axis::Center(CenterAxis::new(fill, [width as f64, height as f64])?),
                eoc_render::blended(stops),
            ),
            _ => return None,
        };
        Some(Self { axis, stops })
    }

    pub fn sample(&self, x: f64, y: f64) -> std::result::Result<[u8; 4], eoc_render::RenderError> {
        let amount = match self.axis {
            Axis::Linear {
                start: [u, v],
                end: [a, b],
            } => {
                let (dx, dy) = (a - u, b - v);
                ((x - u) * dx + (y - v) * dy) / (dx * dx + dy * dy)
            }
            Axis::Radial {
                center: [u, v],
                radius,
            } => (x - u).hypot(y - v) / radius,
            Axis::Center(axis) => axis.share([x, y]),
        };
        eoc_render::gradient_color(&self.stops, amount.clamp(0., 1.))
    }
}
