//! Worksheet fills and borders. Every pixel depends on its global position only, so tiles meet.
use std::num::NonZeroU16;
use std::ops::Range;

use eoc_model::{BorderLine, CellFill, ColorStop, FillPattern, LineStyle};

use crate::{
    DeviceRect, EMU_PER_LOGICAL_PX, GlyphCanvas, Rect, RenderError, Rotation, gradient_color,
};

type Result<T> = std::result::Result<T, RenderError>;

/// Coordinates are in surface units. `CellSurface` maps them to device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct CellArea {
    /// The visible part.
    pub rect: Rect,
    /// The whole cell or merged range, which gradients follow.
    pub frame: Rect,
    pub fill: CellFill,
}

/// A filled outline, such as a part of an icon.
#[derive(Clone, Debug, PartialEq)]
pub struct CellShape {
    pub corners: Vec<[f64; 2]>,
    pub rgb: [u8; 3],
    pub clip: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineRun {
    Horizontal,
    Vertical,
    /// From the top left to the bottom right of the frame.
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellLine {
    pub run: LineRun,
    /// Horizontal and vertical lines have no extent across their run.
    pub frame: Rect,
    pub clip: Rect,
    pub line: BorderLine,
    /// Widths in EMUs of the crossing lines at the start and the end.
    pub joins: [u32; 2],
    /// Drawn after the edge instead of over it, at the outer edge of the surface.
    pub inside: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellScene {
    /// Where the sheet begins. Patterns and dashes start here on every surface.
    pub origin: [f64; 2],
    /// Set on a page that Excel prints at this percentage: dashes start at the corner of the paper.
    pub paper: Option<NonZeroU16>,
    pub areas: Vec<CellArea>,
    /// Painted over the areas and below the lines.
    pub shapes: Vec<CellShape>,
    pub lines: Vec<CellLine>,
}

#[derive(Clone, Copy, Debug)]
pub struct CellSurface {
    /// Device pixels per surface unit.
    pub scale: f64,
    /// Device pixels per EMU of a line width or pattern.
    pub emu: f64,
    /// A right-to-left view assigns a pixel centered on an edge to the other side.
    pub mirror: bool,
}

/// A window of opaque or premultiplied pixels at a global device position.
pub struct CellTarget<'a> {
    pub pixels: &'a mut [[u8; 4]],
    pub area: DeviceRect,
    /// Global limits, such as one pane of a split view.
    pub clip: DeviceRect,
}

impl CellTarget<'_> {
    fn window(&self) -> [Range<i64>; 2] {
        let axis = |start: u32, size: u32, low: u32, extent: u32| {
            let from = i64::from(start.max(low));
            let to = (i64::from(start) + i64::from(size)).min(i64::from(low) + i64::from(extent));
            from..to.max(from)
        };
        let (a, c) = (self.area, self.clip);
        [
            axis(a.x, a.width, c.x, c.width),
            axis(a.y, a.height, c.y, c.height),
        ]
    }

    fn row(&mut self, x: &Range<i64>, y: i64) -> &mut [[u8; 4]] {
        let start = (y - i64::from(self.area.y)) as usize * self.area.width as usize
            + (x.start - i64::from(self.area.x)) as usize;
        &mut self.pixels[start..start + (x.end - x.start) as usize]
    }
}

fn meet(a: &Range<i64>, b: &Range<i64>) -> Range<i64> {
    let start = a.start.max(b.start);
    start..a.end.min(b.end).max(start)
}

fn opaque([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

fn blend(pixel: &mut [u8; 4], rgb: [u8; 3], coverage: f64) {
    for (channel, source) in pixel.iter_mut().zip(opaque(rgb)) {
        *channel =
            (f64::from(source) * coverage + f64::from(*channel) * (1. - coverage)).round() as u8;
    }
}

/// Rows of the hatches named by ECMA-376-1 §18.18.55. The first column is the highest bit.
pub fn pattern_bits(pattern: FillPattern) -> [u8; 4] {
    match pattern {
        FillPattern::DarkGray => [0xee, 0xbb, 0xee, 0xbb],
        FillPattern::MediumGray => [0xaa, 0x55, 0xaa, 0x55],
        FillPattern::LightGray => [0x88, 0x22, 0x88, 0x22],
        FillPattern::Gray125 => [0x88, 0x00, 0x22, 0x00],
        FillPattern::Gray0625 => [0x80, 0x00, 0x08, 0x00],
        FillPattern::DarkHorizontal => [0xff, 0xff, 0x00, 0x00],
        FillPattern::DarkVertical => [0xcc; 4],
        FillPattern::DarkDown => [0xcc, 0x66, 0x33, 0x99],
        FillPattern::DarkUp => [0x33, 0x66, 0xcc, 0x99],
        FillPattern::DarkGrid => [0xcc, 0xcc, 0x33, 0x33],
        FillPattern::DarkTrellis => [0xff, 0x66, 0xff, 0x99],
        FillPattern::LightHorizontal => [0xff, 0x00, 0x00, 0x00],
        FillPattern::LightVertical => [0x88; 4],
        FillPattern::LightDown => [0x88, 0x44, 0x22, 0x11],
        FillPattern::LightUp => [0x11, 0x22, 0x44, 0x88],
        FillPattern::LightGrid => [0xff, 0x88, 0x88, 0x88],
        FillPattern::LightTrellis => [0x88, 0x55, 0x22, 0x55],
    }
}

/// Eight rows of the tile that Excel 16.0.20625 prints. Its pixels have 1/600 inch at every scale of the page, and the
/// tiles begin at the corner of the paper. See bench/office/excel_patterns.ps1.
pub fn printed_bits(pattern: FillPattern) -> [u8; 8] {
    let rows: u64 = match pattern {
        FillPattern::DarkGray => 0xaa_55_aa_55_aa_55_aa_55,
        FillPattern::MediumGray => 0x88_22_88_22_88_22_88_22,
        FillPattern::LightGray => 0x88_00_22_00_88_00_22_00,
        FillPattern::Gray125 => 0x80_00_08_00_80_00_08_00,
        FillPattern::Gray0625 => 0x80_00_00_00_08_00_00_00,
        FillPattern::DarkHorizontal => 0xff_ff_ff_ff_00_00_00_00,
        FillPattern::DarkVertical => 0xf0_f0_f0_f0_f0_f0_f0_f0,
        FillPattern::DarkDown => 0xf0_78_3c_1e_0f_87_c3_e1,
        FillPattern::DarkUp => 0x3c_78_f0_e1_c3_87_0f_1e,
        FillPattern::DarkGrid => 0xf0_f0_f0_f0_0f_0f_0f_0f,
        FillPattern::DarkTrellis => 0xff_7e_3c_7e_ff_e7_c3_e7,
        FillPattern::LightHorizontal => 0xff_ff_00_00_00_00_00_00,
        FillPattern::LightVertical => 0xc0_c0_c0_c0_c0_c0_c0_c0,
        FillPattern::LightDown => 0xc0_60_30_18_0c_06_03_81,
        FillPattern::LightUp => 0x18_30_60_c0_81_03_06_0c,
        FillPattern::LightGrid => 0xff_ff_c0_c0_c0_c0_c0_c0,
        FillPattern::LightTrellis => 0xd8_70_70_d8_8d_07_07_8d,
    };
    rows.to_be_bytes()
}

/// Alternating drawn and open lengths in logical pixels. A solid line has none.
fn dash_lengths(style: LineStyle) -> &'static [u32] {
    match style {
        LineStyle::Hair => &[1, 1],
        LineStyle::Dotted => &[2, 2],
        LineStyle::Dashed => &[6, 2],
        LineStyle::DashDot => &[9, 3, 3, 3],
        LineStyle::DashDotDot => &[9, 3, 3, 3, 3, 3],
        LineStyle::SlantDashDot => &[11, 1, 5, 1],
        _ => &[],
    }
}

/// How a line is interrupted, in EMUs of a line width.
#[derive(Clone, Debug, PartialEq)]
pub struct Dashes {
    /// Drawn and open in turn. A solid line has none.
    pub lengths: Vec<f64>,
    /// From the start of all patterns to the first length, at the upper or left side of the line. A slanted
    /// line begins earlier by its width at the other side.
    pub start: f64,
}

/// On paper Excel 16.0.20625 makes every length of whole units, eight for a pixel at full size. There a dotted line has
/// half the length and a thin dashed one starts four units late. See bench/office/excel_line_styles.ps1.
pub fn dashes(line: &BorderLine, paper: Option<NonZeroU16>) -> Dashes {
    const UNIT: f64 = 914_400. / 600.;
    let pixel = EMU_PER_LOGICAL_PX as f64;
    let Some(percent) = paper.map(|percent| f64::from(percent.get())) else {
        let lengths = dash_lengths(line.style).iter();
        return Dashes {
            lengths: lengths.map(|&n| f64::from(n) * pixel).collect(),
            start: 0.,
        };
    };
    let width = f64::from(line.width_emu);
    let pixels: &[u32] = match line.style {
        LineStyle::Dotted => &[1, 1],
        LineStyle::Dashed if width < 1.5 * pixel => &[3, 1],
        LineStyle::Dashed => &[9, 3],
        LineStyle::SlantDashDot => dash_lengths(LineStyle::DashDot),
        style => dash_lengths(style),
    };
    let full = percent == 100.;
    let (units, start) = match line.style {
        LineStyle::Dotted if full => (4., 0.),
        LineStyle::Dashed if full && width < 1.5 * pixel => (8., 4. * UNIT),
        LineStyle::SlantDashDot => (8., width),
        _ => (8., 0.),
    };
    let whole = |n: u32| (f64::from(n) * units * percent / 100.).round();
    let mut lengths: Vec<_> = pixels.iter().map(|&n| whole(n)).collect();
    if line.style == LineStyle::Dashed {
        // Here the period is rounded, and the gap is what the dash leaves.
        lengths[1] = whole(pixels.iter().sum()) - lengths[0];
    }
    for length in &mut lengths {
        *length *= UNIT * 100. / percent;
    }
    Dashes { lengths, start }
}

struct Dash {
    lengths: Vec<i64>,
    period: i64,
    start: i64,
}

impl Dash {
    /// `emu` is the number of pixels for one EMU of a line width.
    fn new(line: &BorderLine, paper: Option<NonZeroU16>, emu: f64) -> Self {
        let dashes = dashes(line, paper);
        let lengths = dashes.lengths.iter();
        let lengths: Vec<_> = lengths.map(|n| ((n * emu).round() as i64).max(1)).collect();
        Self {
            period: lengths.iter().sum(),
            lengths,
            start: (dashes.start * emu).round() as i64,
        }
    }

    fn drawn(&self, position: i64) -> bool {
        if self.period == 0 {
            return true;
        }
        let mut rest = (position - self.start).rem_euclid(self.period);
        for (i, length) in self.lengths.iter().enumerate() {
            if rest < *length {
                return i % 2 == 0;
            }
            rest -= length;
        }
        true
    }
}

fn shade(rgb: [u8; 3], factor: f64) -> [u8; 3] {
    rgb.map(|v| (f64::from(v) * factor).round() as u8)
}

/// Colors of the left or upper half and of the other half of a carved line.
pub fn relief(line: &BorderLine) -> [[u8; 3]; 2] {
    let dark = shade(line.rgb, 0.5);
    if line.style == LineStyle::Groove {
        [dark, line.rgb]
    } else {
        [line.rgb, dark]
    }
}

// Strips across the line, from its left or upper side.
fn strips(line: &BorderLine, width: i64) -> [Option<(Range<i64>, [u8; 3])>; 2] {
    let half = (width + 1) / 2;
    match line.style {
        LineStyle::Double if width >= 3 => {
            let part = ((width as f64 / 3.).round() as i64).max(1);
            [
                Some((0..part, line.rgb)),
                Some((width - part..width, line.rgb)),
            ]
        }
        LineStyle::Groove | LineStyle::Ridge if width >= 2 => {
            let [a, b] = relief(line);
            [Some((0..half, a)), Some((half..width, b))]
        }
        _ => [Some((0..width, line.rgb)), None],
    }
}

struct Gradient<'a> {
    fill: &'a CellFill,
    stops: Vec<ColorStop>,
    direction: [f64; 2],
}

impl<'a> Gradient<'a> {
    fn new(fill: &'a CellFill) -> Option<Self> {
        let (angle, stops) = match fill {
            CellFill::Linear { angle, stops } => (*angle, stops),
            CellFill::Path { stops, .. } => (0, stops),
            _ => return None,
        };
        let (x, y) = Rotation::new(angle).apply(1., 0., 0., 0.);
        Some(Self {
            fill,
            stops: stops
                .iter()
                .map(|stop| ColorStop {
                    offset: stop.offset,
                    rgba: opaque(stop.rgb),
                })
                .collect(),
            direction: [x, y],
        })
    }

    fn color(&self, frame: &Rect, x: f64, y: f64) -> Result<[u8; 4]> {
        let size = [frame.right - frame.left, frame.bottom - frame.top];
        let at = [(x - frame.left) / size[0], (y - frame.top) / size[1]];
        let amount = if let CellFill::Path { inner, .. } = self.fill {
            let inner = inner.map(|v| f64::from(v) / 100_000.);
            let reach = |v: f64, low: f64, high: f64| {
                if v < low {
                    (low - v) / low
                } else if v > high {
                    (v - high) / (1. - high)
                } else {
                    0.
                }
            };
            reach(at[0], inner[0], inner[2]).max(reach(at[1], inner[1], inner[3]))
        } else {
            let [dx, dy] = self.direction;
            let span = dx.abs() * size[0] + dy.abs() * size[1];
            ((at[0] - 0.5) * size[0] * dx + (at[1] - 0.5) * size[1] * dy) / span + 0.5
        };
        gradient_color(&self.stops, amount.clamp(0., 1.))
    }
}

impl CellSurface {
    fn snap(&self, value: f64) -> i64 {
        let pixel = value * self.scale;
        if self.mirror {
            (pixel + 0.5).floor() as i64
        } else {
            (pixel - 0.5).ceil() as i64
        }
    }

    fn upright(&self, value: f64) -> i64 {
        (value * self.scale - 0.5).ceil() as i64
    }

    fn covered(&self, rect: &Rect) -> [Range<i64>; 2] {
        [
            self.snap(rect.left)..self.snap(rect.right),
            self.upright(rect.top)..self.upright(rect.bottom),
        ]
    }

    fn unit(&self) -> f64 {
        self.emu * EMU_PER_LOGICAL_PX as f64
    }

    fn width(&self, emu: u32) -> i64 {
        if emu == 0 {
            0
        } else {
            ((f64::from(emu) * self.emu).round() as i64).max(1)
        }
    }

    pub fn paint(
        &self,
        scene: &CellScene,
        target: &mut CellTarget<'_>,
        mut step: impl FnMut() -> bool,
    ) -> Result<bool> {
        let origin = [self.snap(scene.origin[0]), self.upright(scene.origin[1])];
        for (index, area) in scene.areas.iter().enumerate() {
            if index % 256 == 255 && step() {
                return Ok(false);
            }
            self.area(area, (origin, scene.paper.is_some()), target)?;
        }
        for (index, shape) in scene.shapes.iter().enumerate() {
            if index % 256 == 255 && step() {
                return Ok(false);
            }
            self.shape(shape, target);
        }
        for (index, line) in scene.lines.iter().enumerate() {
            if index % 256 == 255 && step() {
                return Ok(false);
            }
            match line.run {
                LineRun::Horizontal | LineRun::Vertical => {
                    self.edge(line, (origin, scene.paper), target)
                }
                LineRun::Down | LineRun::Up => self.diagonal(line, scene.paper, target),
            }
        }
        Ok(true)
    }

    /// Covers each pixel by the share of it that lies inside, from four lines across it.
    fn shape(&self, shape: &CellShape, target: &mut CellTarget<'_>) {
        const LINES: i64 = 4;
        let window = target.window();
        let [columns, rows] = self.covered(&shape.clip);
        let points: Vec<_> = shape
            .corners
            .iter()
            .map(|corner| corner.map(|v| v * self.scale))
            .collect();
        let reach = |axis: usize| {
            let values = points.iter().map(|point| point[axis]);
            let (low, high) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
                (low.min(v), high.max(v))
            });
            low.floor() as i64..high.ceil() as i64
        };
        if points.is_empty() {
            return;
        }
        let columns = meet(&meet(&columns, &window[0]), &reach(0));
        let rows = meet(&meet(&rows, &window[1]), &reach(1));
        if columns.is_empty() {
            return;
        }
        let mut covered = vec![0.; (columns.end - columns.start) as usize];
        for y in rows {
            covered.fill(0.);
            for line in 0..LINES {
                let at = y as f64 + (line as f64 + 0.5) / LINES as f64;
                let mut edges: Vec<(f64, i32)> = (0..points.len())
                    .filter_map(|i| {
                        let ([x1, y1], [x2, y2]) = (points[i], points[(i + 1) % points.len()]);
                        let down = y1 <= at && at < y2;
                        let up = y2 <= at && at < y1;
                        let turn = i32::from(down) - i32::from(up);
                        (turn != 0).then(|| (x1 + (at - y1) / (y2 - y1) * (x2 - x1), turn))
                    })
                    .collect();
                edges.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut winding = 0;
                for pair in edges.windows(2) {
                    winding += pair[0].1;
                    if winding == 0 {
                        continue;
                    }
                    let (from, to) = (pair[0].0, pair[1].0);
                    for (share, x) in covered.iter_mut().zip(columns.clone()) {
                        let inside = to.min(x as f64 + 1.) - from.max(x as f64);
                        *share += inside.max(0.) / LINES as f64;
                    }
                }
            }
            let pixels = target.row(&columns, y);
            for (pixel, share) in pixels.iter_mut().zip(&covered) {
                if *share > 0. {
                    blend(pixel, shape.rgb, share.min(1.));
                }
            }
        }
    }

    fn area(
        &self,
        area: &CellArea,
        (start, printed): ([i64; 2], bool),
        target: &mut CellTarget<'_>,
    ) -> Result<()> {
        let window = target.window();
        let [columns, rows] = self.covered(&area.rect);
        let columns = meet(&columns, &window[0]);
        let rows = meet(&rows, &window[1]);
        if columns.is_empty() || rows.is_empty() {
            return Ok(());
        }
        let gradient = Gradient::new(&area.fill);
        let cell = self.unit().round().max(1.) as i64;
        let unit = self.scale * (914_400. / 600.);
        for y in rows {
            let row = target.row(&columns, y);
            match &area.fill {
                CellFill::Solid(rgb) => row.fill(opaque(*rgb)),
                CellFill::Pattern {
                    pattern,
                    ink,
                    paper,
                } if printed => {
                    let tile = printed_bits(*pattern);
                    row.fill(opaque(*paper));
                    if unit < 1. {
                        // Several pixels of the tile share one of the picture.
                        let drawn: u32 = tile.iter().map(|row| row.count_ones()).sum();
                        for pixel in row {
                            blend(pixel, *ink, f64::from(drawn) / 64.);
                        }
                        continue;
                    }
                    let place = |v: i64| ((v as f64 + 0.5) / unit).floor().rem_euclid(8.) as usize;
                    let line = tile[place(y)];
                    for (x, pixel) in columns.clone().zip(row) {
                        if line & (128 >> place(x)) != 0 {
                            *pixel = opaque(*ink);
                        }
                    }
                }
                CellFill::Pattern {
                    pattern,
                    ink,
                    paper,
                } => {
                    let line = pattern_bits(*pattern)
                        [(y - start[1]).div_euclid(cell).rem_euclid(4) as usize];
                    for (x, pixel) in columns.clone().zip(row) {
                        let column = (x - start[0]).div_euclid(cell).rem_euclid(8);
                        *pixel = opaque(if line & (128 >> column) != 0 {
                            *ink
                        } else {
                            *paper
                        });
                    }
                }
                CellFill::Linear { .. } | CellFill::Path { .. } => {
                    let gradient = gradient.as_ref().ok_or(RenderError::InvalidGeometry)?;
                    for (x, pixel) in columns.clone().zip(row) {
                        let at = |v: i64| (v as f64 + 0.5) / self.scale;
                        *pixel = gradient.color(&area.frame, at(x), at(y))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn edge(
        &self,
        item: &CellLine,
        (origin, paper): ([i64; 2], Option<NonZeroU16>),
        target: &mut CellTarget<'_>,
    ) {
        let level = item.run == LineRun::Horizontal;
        let width = self.width(item.line.width_emu);
        let at = if level {
            self.upright(item.frame.top)
        } else {
            self.snap(item.frame.left)
        };
        let first = match (item.inside, !level && self.mirror) {
            (true, false) => at,
            (true, true) => at - width,
            _ => at - (width + 1) / 2,
        };
        let [columns, rows] = self.covered(&item.frame);
        let run = if level { columns } else { rows };
        let before = self.width(item.joins[0]);
        let after = self.width(item.joins[1]);
        let run = run.start - (before + 1) / 2..run.end + after / 2;
        let dash = Dash::new(&item.line, paper, self.emu);
        let origin = if paper.is_some() {
            0
        } else {
            origin[usize::from(!level)]
        };
        let window = target.window();
        for (strip, rgb) in strips(&item.line, width).into_iter().flatten() {
            for offset in strip {
                let position = first + offset;
                let slant = if item.line.style == LineStyle::SlantDashDot {
                    offset
                } else {
                    0
                };
                let drawn = |v: i64| dash.drawn(v - origin + slant);
                if level {
                    if !window[1].contains(&position) {
                        continue;
                    }
                    let columns = meet(&run, &window[0]);
                    if columns.is_empty() {
                        return;
                    }
                    let row = target.row(&columns, position);
                    for (x, pixel) in columns.zip(row) {
                        if drawn(x) {
                            *pixel = opaque(rgb);
                        }
                    }
                } else if window[0].contains(&position) {
                    for y in meet(&run, &window[1]) {
                        if drawn(y) {
                            target.row(&(position..position + 1), y)[0] = opaque(rgb);
                        }
                    }
                }
            }
        }
    }

    fn diagonal(&self, item: &CellLine, paper: Option<NonZeroU16>, target: &mut CellTarget<'_>) {
        let frame = &item.frame;
        let [left, top, right, bottom] =
            [frame.left, frame.top, frame.right, frame.bottom].map(|v| v * self.scale);
        // A mirrored sheet mirrors the diagonal with its columns.
        let down = (item.run == LineRun::Down) != self.mirror;
        let (y0, y1) = if down { (top, bottom) } else { (bottom, top) };
        let (dx, dy) = (right - left, y1 - y0);
        let length = dx.hypot(dy);
        if length == 0. {
            return;
        }
        let window = target.window();
        let [columns, rows] = self.covered(&item.clip);
        let columns = meet(&columns, &window[0]);
        if columns.is_empty() {
            return;
        }
        let width = self.width(item.line.width_emu) as f64;
        let dash = Dash::new(&item.line, paper, self.emu);
        for y in meet(&rows, &window[1]) {
            let row = target.row(&columns, y);
            for (x, pixel) in columns.clone().zip(row) {
                let (px, py) = (x as f64 + 0.5 - left, y as f64 + 0.5 - y0);
                let distance = ((px * dy - py * dx) / length).abs();
                let mut coverage = (width / 2. + 0.5 - distance).clamp(0., 1.);
                if item.line.style == LineStyle::Double && width >= 3. {
                    coverage = coverage.min((distance - width / 6. + 0.5).clamp(0., 1.));
                }
                let along = (px * dx + py * dy) / length;
                if coverage > 0. && dash.drawn(along.floor() as i64) {
                    blend(pixel, item.line.rgb, coverage);
                }
            }
        }
    }
}

impl GlyphCanvas {
    /// Paint cell fills and borders over the whole surface. Returns false when `step` cancels.
    pub fn cells(
        &mut self,
        scene: &CellScene,
        surface: &CellSurface,
        step: impl FnMut() -> bool,
    ) -> Result<bool> {
        let (width, height) = self.size();
        let area = DeviceRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        surface.paint(
            scene,
            &mut CellTarget {
                pixels: self.pixels_mut(),
                area,
                clip: area,
            },
            step,
        )
    }
}
