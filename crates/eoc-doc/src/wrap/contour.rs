use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::ModelError;

use super::WrapRect;

const SCALE: i128 = 21_600;
type Point = (i32, i32);
pub(super) type Edge = (Point, Point);

pub(super) fn edges(vertices: &[Point]) -> Result<Arc<[Edge]>, ModelError> {
    let Some(&last) = vertices.last() else {
        return Ok(Arc::from([]));
    };
    let mut unique = BTreeSet::new();
    let mut a = last;
    for &b in vertices {
        if a != b {
            let edge = if (a.1, a.0) < (b.1, b.0) {
                (a, b)
            } else {
                (b, a)
            };
            // An out-and-back bridge to an inner contour has even crossing parity.
            if !unique.insert(edge) {
                unique.remove(&edge);
            }
        }
        a = b;
    }
    if unique.len() < 3 {
        return Err(ModelError::InvalidLocation);
    }
    Ok(unique.into_iter().collect())
}

// Sorting by outward-rounded endpoints preserves the union at integer EMU precision.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Cut {
    floor: i128,
    ceil: i128,
}

impl Cut {
    fn new(scaled: i128, fractional: bool) -> Self {
        let floor = scaled.div_euclid(SCALE);
        let ceil = floor + i128::from(fractional || scaled.rem_euclid(SCALE) != 0);
        Self { floor, ceil }
    }

    fn interpolate(x: i128, delta: i128, offset: i128, height: i128) -> Result<Self, ModelError> {
        let numerator = delta.checked_mul(offset).ok_or(ModelError::ResourceLimit)?;
        Ok(Self::new(
            x + numerator.div_euclid(height),
            numerator.rem_euclid(height) != 0,
        ))
    }

    fn span(self, other: Self) -> Range<i128> {
        self.floor.min(other.floor)..self.ceil.max(other.ceil)
    }
}

pub(super) fn project(
    edges: &[Edge],
    bounds: WrapRect,
    band: Range<i128>,
    output: &mut Vec<Range<i128>>,
) -> Result<(), ModelError> {
    let width = i128::from(bounds.right) - i128::from(bounds.left);
    let height = i128::from(bounds.bottom) - i128::from(bounds.top);
    let left = i128::from(bounds.left) * SCALE;
    let low = (band.start - i128::from(bounds.top)) * SCALE;
    let high = (band.end - i128::from(bounds.top)) * SCALE;
    let mut crossings = Vec::new();
    for &((x0, y0), (x1, y1)) in edges {
        let y0 = height * i128::from(y0);
        let y1 = height * i128::from(y1);
        if y1 <= low || y0 >= high {
            continue;
        }
        let x0 = left + width * i128::from(x0);
        let x1 = left + width * i128::from(x1);
        let from = if y0 < low {
            Cut::interpolate(x0, x1 - x0, low - y0, y1 - y0)?
        } else {
            Cut::new(x0, false)
        };
        let to = if y1 > high {
            Cut::interpolate(x0, x1 - x0, high - y0, y1 - y0)?
        } else {
            Cut::new(x1, false)
        };
        if y0 <= low {
            crossings.push(from);
        }
        output.push(from.span(to));
    }
    // At any x in the filled band, a vertical ray enters through the top cut or crosses a clipped edge.
    crossings.sort_unstable();
    let (pairs, remainder) = crossings.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    output.extend(pairs.iter().map(|[a, b]| a.span(*b)));
    Ok(())
}
