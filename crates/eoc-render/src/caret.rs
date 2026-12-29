use crate::{Point, Rect, RenderError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Right,
    Left,
    Down,
    Up,
}

#[derive(Debug)]
pub struct CaretLine {
    bounds: Rect,
    flow: Flow,
    stops: Vec<f64>,
}

impl CaretLine {
    pub fn new(bounds: Rect, flow: Flow, stops_emu: &[f64]) -> Result<Self, RenderError> {
        bounds.validate()?;
        // Signed document coordinates increase in logical order, including for left and up.
        let (start, end) = match flow {
            Flow::Right => (bounds.left, bounds.right),
            Flow::Left => (-bounds.right, -bounds.left),
            Flow::Down => (bounds.top, bounds.bottom),
            Flow::Up => (-bounds.bottom, -bounds.top),
        };
        let span = end - start;
        if stops_emu == [0.0] && span.is_finite() {
            return Ok(Self {
                bounds,
                flow,
                stops: vec![start],
            });
        }
        if !span.is_finite()
            || stops_emu.len() < 2
            || stops_emu[0] != 0.0
            || stops_emu.last() != Some(&span)
        {
            return Err(RenderError::InvalidGeometry);
        }

        let mut stops = Vec::new();
        stops
            .try_reserve_exact(stops_emu.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        stops.push(start);
        let mut previous = start;
        for &distance in &stops_emu[1..stops_emu.len() - 1] {
            let position = start + distance;
            if !(distance < span && previous < position && position < end) {
                return Err(RenderError::InvalidGeometry);
            }
            previous = position;
            stops.push(position);
        }
        stops.push(end);
        Ok(Self {
            bounds,
            flow,
            stops,
        })
    }

    pub fn stop_count(&self) -> usize {
        self.stops.len()
    }

    pub fn hit(&self, point: Point) -> Option<usize> {
        if !self.bounds.contains(point) {
            return None;
        }
        if self.stops.len() == 1 {
            return Some(0);
        }
        let at = match self.flow {
            Flow::Right => point.x,
            Flow::Left => -point.x,
            Flow::Down => point.y,
            Flow::Up => -point.y,
        };
        let next = self.stops.partition_point(|&stop| stop < at);
        if next > 0 && at - self.stops[next - 1] < self.stops[next] - at {
            Some(next - 1)
        } else {
            Some(next)
        }
    }

    pub fn caret(&self, index: usize, thickness_emu: f64) -> Result<Rect, RenderError> {
        if !thickness_emu.is_finite() || thickness_emu <= 0.0 {
            return Err(RenderError::InvalidGeometry);
        }
        let &stop = self.stops.get(index).ok_or(RenderError::InvalidGeometry)?;
        let half = thickness_emu * 0.5;
        let center = match self.flow {
            Flow::Right | Flow::Down => stop,
            Flow::Left | Flow::Up => -stop,
        };
        let rect = match self.flow {
            Flow::Right | Flow::Left => Rect {
                left: center - half,
                right: center + half,
                ..self.bounds
            },
            Flow::Down | Flow::Up => Rect {
                top: center - half,
                bottom: center + half,
                ..self.bounds
            },
        };
        rect.validate()?;
        Ok(rect)
    }
}
