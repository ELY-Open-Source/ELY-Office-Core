//! Outer shadows, ECMA-376 Part 1 §20.1.8.45. The rules are measured in PowerPoint 16.0.20625.

/// A scale of one in a [`Shadow`].
const WHOLE: i32 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shadow {
    pub offset_emu: [i64; 2],
    /// The stated radius. The edge fades as a Gaussian with a third of it as standard deviation.
    pub blur_emu: u64,
    pub rgba: [u8; 4],
    /// Width and height in thousandths of a percent. A negative number mirrors.
    pub scale: [i32; 2],
    /// Slant to the side and downwards, in 60000ths of a degree.
    pub skew: [i32; 2],
    /// What stays in place, as halves of the painted outline from its left and top.
    pub anchor: [u8; 2],
    /// Turns and mirrors with its object instead of keeping its directions on the page.
    pub turns: bool,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            offset_emu: [0; 2],
            blur_emu: 0,
            rgba: [0, 0, 0, 255],
            scale: [WHOLE; 2],
            skew: [0; 2],
            anchor: [1, 2],
            turns: true,
        }
    }
}

fn extent(values: impl Iterator<Item = f64>) -> [f64; 2] {
    values.fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], v| {
        [low.min(v), high.max(v)]
    })
}

impl Shadow {
    /// The shadow has the form of its object.
    pub fn is_plain(&self) -> bool {
        self.scale == [WHOLE; 2] && self.skew == [0; 2]
    }

    pub fn deviation_emu(&self) -> f64 {
        self.blur_emu as f64 / 3.
    }

    /// The affine map from the object before its turn to the shadow, as `[xx, xy, yx, yy, x, y]`.
    /// `outline` holds points around what is painted and `axes` what one unit along each edge of the
    /// object is on the page. A group that scales the object leaves the distances of the shadow as
    /// they are. None when the axes do not span the page.
    pub fn place(&self, outline: &[[f64; 2]], axes: [[f64; 2]; 2]) -> Option<[f64; 6]> {
        let [x, y] = if self.turns {
            let [across, down] = axes.map(|[x, y]| x.hypot(y));
            [[across, 0.], [0., down]]
        } else {
            axes
        };
        let area = x[0] * y[1] - x[1] * y[0];
        if !area.is_finite() || area.abs() < 1e-9 {
            return None;
        }
        let page = |[u, v]: [f64; 2]| [x[0] * u + y[0] * v, x[1] * u + y[1] * v];
        let back = |[u, v]: [f64; 2]| [(y[1] * u - y[0] * v) / area, (x[0] * v - x[1] * u) / area];
        let [sx, sy] = self.scale.map(|n| f64::from(n) / f64::from(WHOLE));
        let [kx, ky] = self
            .skew
            .map(|n| (f64::from(n) / 60_000.).to_radians().tan());
        let change = |[u, v]: [f64; 2]| [sx * u + kx * v, ky * u + sy * v];
        let fixed: [f64; 2] = std::array::from_fn(|axis| {
            let [low, high] = extent(outline.iter().map(|point| page(*point)[axis]));
            low + (high - low) * f64::from(self.anchor[axis]) / 2.
        });
        let moved = if self.is_plain() {
            fixed
        } else {
            change(fixed)
        };
        let shift = back(std::array::from_fn(|axis| {
            fixed[axis] - moved[axis] + self.offset_emu[axis] as f64
        }));
        let across = back(change(page([1., 0.])));
        let down = back(change(page([0., 1.])));
        let map = [across[0], down[0], across[1], down[1], shift[0], shift[1]];
        map.iter().all(|n| n.is_finite()).then_some(map)
    }
}
