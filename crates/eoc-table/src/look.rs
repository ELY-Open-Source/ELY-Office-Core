//! Shapes and texts of controls and slicers, laid out in EMUs from their top left corner.
use eoc_model::{
    ChartColor, ColorChange, Drawing, DrawingStyle, Fill, Segment, Shape, Stroke, Theme,
    ThemeColor, VectorPath,
};
use eoc_render::{MAX_EMU, RenderError};
use eoc_text::{Fonts, Paragraph, TextLayout, TextStyle};

pub(crate) type Result<T> = std::result::Result<T, RenderError>;

pub(crate) const PT: f64 = 12_700.;
pub(crate) const BLACK: [u8; 4] = [0, 0, 0, 255];
/// Steps of a color gradient.
const STEPS: usize = 24;

/// Left, top, right and bottom from the top left of the control in EMUs.
pub(crate) type Area = [f64; 4];

/// The accent color with this number, from the current Office theme if the workbook names none.
pub(crate) fn accent(theme: Option<&Theme>, number: &str) -> Option<[u8; 3]> {
    let (slot, office) = match number {
        "1" => (ThemeColor::Accent1, [0x15, 0x60, 0x82]),
        "2" => (ThemeColor::Accent2, [0xe9, 0x71, 0x32]),
        "3" => (ThemeColor::Accent3, [0x19, 0x6b, 0x24]),
        "4" => (ThemeColor::Accent4, [0x0f, 0x9e, 0xd5]),
        "5" => (ThemeColor::Accent5, [0xa0, 0x2b, 0x93]),
        "6" => (ThemeColor::Accent6, [0x4e, 0xa7, 0x2e]),
        _ => return None,
    };
    let own = theme.and_then(|theme| theme.colors.get(&slot));
    Some(own.copied().unwrap_or(office))
}

/// A color that is lighter by some percent, or darker by a negative number.
pub(crate) fn tinted(color: [u8; 3], percent: i32) -> [u8; 3] {
    let keep = ColorChange::LuminanceModulate((100 - percent.abs()) * 1_000);
    let lift = ColorChange::LuminanceOffset(percent.max(0) * 1_000);
    let tint = ChartColor::rgb(color).with(&[keep, lift]);
    tint.resolve(None)
        .map_or(color, |[red, green, blue, _]| [red, green, blue])
}

/// A color of this lightness that keeps the hue and saturation of another one.
pub(crate) fn lit(color: [u8; 3], percent: i32) -> [u8; 3] {
    let (low, high) = (color.iter().min(), color.iter().max());
    let own = [low, high].into_iter().flatten().map(|v| i32::from(*v));
    // A part of the own lightness has to stay, because black has no hue.
    let rest = own.sum::<i32>() * 10_000 / 510;
    let flat = ColorChange::LuminanceModulate(10_000);
    let light = ColorChange::LuminanceOffset(percent * 1_000 - rest);
    let tint = ChartColor::rgb(color).with(&[flat, light]);
    tint.resolve(None)
        .map_or(color, |[red, green, blue, _]| [red, green, blue])
}

pub(crate) fn opaque([red, green, blue]: [u8; 3]) -> [u8; 4] {
    [red, green, blue, 255]
}

/// A text with the left end of its first baseline.
pub(crate) struct Label {
    pub text: String,
    pub layout: TextLayout,
    pub at: [f64; 2],
    pub rgba: [u8; 4],
    /// Longer texts are cut off at this area.
    pub clip: Area,
}

impl Label {
    /// The same text with its baseline at this height.
    pub(crate) fn on(mut self, baseline: f64) -> Self {
        self.at[1] = baseline;
        self
    }
}

/// Shapes and texts from back to front, all shapes below all texts.
#[derive(Default)]
pub(crate) struct Look {
    pub shapes: Vec<(Drawing, DrawingStyle)>,
    pub labels: Vec<Label>,
}

pub(crate) fn inside([x0, y0, x1, y1]: Area, [x, y]: [f64; 2]) -> bool {
    (x0..x1).contains(&x) && (y0..y1).contains(&y)
}

impl Look {
    pub(crate) fn add(
        &mut self,
        shape: Shape,
        [x0, y0, x1, y1]: Area,
        fill: Option<[u8; 4]>,
        line: f64,
        rgba: [u8; 4],
    ) {
        let whole = |v: f64| v.round() as i64;
        let extent = |v: f64| v.round().max(1.) as u64;
        self.shapes.push((
            Drawing {
                left_emu: whole(x0),
                top_emu: whole(y0),
                width_emu: extent(x1 - x0),
                height_emu: extent(y1 - y0),
                shape,
            },
            DrawingStyle {
                fill: fill.map(Fill::Solid),
                stroke: (line > 0.).then(|| Stroke {
                    width_emu: extent(line * PT),
                    rgba,
                }),
                ..DrawingStyle::default()
            },
        ));
    }

    pub(crate) fn face(&mut self, area: Area, rgba: [u8; 4]) {
        self.add(Shape::Rectangle, area, Some(rgba), 0., BLACK);
    }

    /// Fills an area from top to bottom. `color` gets the part of the way down.
    pub(crate) fn gradient(&mut self, area: Area, color: impl Fn(f64) -> [u8; 3]) {
        let [x0, top, x1, bottom] = area;
        let step = (bottom - top) / STEPS as f64;
        for index in 0..STEPS {
            let color = color((index as f64 + 0.5) / STEPS as f64);
            // Each step reaches to the end, so that no edge of the next one shines through.
            self.face([x0, top + index as f64 * step, x1, bottom], opaque(color));
        }
    }

    pub(crate) fn outline(&mut self, area: Area, line: f64, rgba: [u8; 4]) {
        self.add(Shape::Rectangle, area, None, line, rgba);
    }

    pub(crate) fn frame(&mut self, area: Area, fill: [u8; 4], line: f64, rgba: [u8; 4]) {
        self.add(Shape::Rectangle, area, Some(fill), line, rgba);
    }

    /// A box whose corners are cut, as Excel draws the items of slicers on its screen.
    pub(crate) fn chip(
        &mut self,
        [x0, y0, x1, y1]: Area,
        fill: Option<[u8; 4]>,
        line: Option<(f64, [u8; 4])>,
    ) {
        let cut = PT.min((x1 - x0) / 2.).min((y1 - y0) / 2.);
        let points = [
            [x0 + cut, y0],
            [x1 - cut, y0],
            [x1, y0 + cut],
            [x1, y1 - cut],
            [x1 - cut, y1],
            [x0 + cut, y1],
            [x0, y1 - cut],
            [x0, y0 + cut],
        ];
        self.trace(&points, fill, line.unwrap_or((0., BLACK)));
        if fill.is_none() {
            self.stroke(
                &[points[7], points[0]],
                line.map_or(0., |(width, _)| width),
                line.map_or(BLACK, |(_, rgba)| rgba),
            );
        }
    }

    /// Corners in EMUs from the top left of the control.
    pub(crate) fn lines(&mut self, points: &[[f64; 2]], fill: bool, line: f64) {
        self.trace(points, fill.then_some(BLACK), (line, BLACK));
    }

    pub(crate) fn polygon(&mut self, points: &[[f64; 2]], rgba: [u8; 4]) {
        self.trace(points, Some(rgba), (0., BLACK));
    }

    /// An open line in a color of its own.
    pub(crate) fn stroke(&mut self, points: &[[f64; 2]], line: f64, rgba: [u8; 4]) {
        self.trace(points, None, (line, rgba));
    }

    fn trace(&mut self, points: &[[f64; 2]], fill: Option<[u8; 4]>, (line, rgba): (f64, [u8; 4])) {
        let low = |axis: usize| points.iter().map(|p| p[axis]).fold(f64::MAX, f64::min);
        let high = |axis: usize| points.iter().map(|p| p[axis]).fold(f64::MIN, f64::max);
        let (left, top) = (low(0), low(1));
        let at = |p: &[f64; 2]| [(p[0] - left).round() as i64, (p[1] - top).round() as i64];
        let mut segments: Vec<_> = points[1..].iter().map(|p| Segment::Line(at(p))).collect();
        segments.insert(0, Segment::Move(at(&points[0])));
        if fill.is_some() {
            segments.push(Segment::Close);
        }
        let path = VectorPath {
            segments,
            even_odd: false,
        };
        let area = [left, top, high(0), high(1)];
        self.add(Shape::Path(path), area, fill, line, rgba);
    }
}

pub(crate) struct Writer<'a> {
    pub fonts: &'a mut Fonts,
    pub style: TextStyle,
}

impl Writer<'_> {
    /// A single line whose text area is centered on `middle`.
    pub(crate) fn label(
        &mut self,
        text: &str,
        left: f64,
        middle: f64,
        rgba: [u8; 4],
        clip: Area,
    ) -> Result<Label> {
        let paragraph = Paragraph::new(MAX_EMU as i64, self.style.size_emu * 6 / 5);
        let layout = self.fonts.layout(text, &self.style, &[], &paragraph)?;
        let line = layout.lines.first().ok_or(RenderError::InvalidGeometry)?;
        let baseline = middle - line.thickness as f64 / 2. + line.ascent as f64;
        Ok(Label {
            text: text.to_owned(),
            at: [left, baseline],
            layout,
            rgba,
            clip,
        })
    }
}

impl Writer<'_> {
    /// Like `label`, but a text that does not fit its area ends with dots, as on the screen of Excel.
    pub(crate) fn short_label(
        &mut self,
        text: &str,
        left: f64,
        middle: f64,
        rgba: [u8; 4],
        clip: Area,
    ) -> Result<Label> {
        let full = self.label(text, left, middle, rgba, clip)?;
        let fits = |label: &Label| left + advance(label) <= clip[2];
        if fits(&full) {
            return Ok(full);
        }
        let ends: Vec<_> = eoc_text::boundaries(text).map(|end| end.utf8).collect();
        // The width grows with the text, so half of the places left can be ruled out each time.
        let (mut low, mut high) = (0, ends.len());
        while low < high {
            let middle_end = (low + high).div_ceil(2);
            let cut = ends.get(middle_end).copied().unwrap_or(text.len());
            let shorter = format!("{}\u{2026}", text[..cut].trim_end());
            if fits(&self.label(&shorter, left, middle, rgba, clip)?) {
                low = middle_end;
            } else {
                high = middle_end - 1;
            }
        }
        let cut = ends.get(low).copied().unwrap_or(text.len());
        let shorter = format!("{}\u{2026}", text[..cut].trim_end());
        self.label(&shorter, left, middle, rgba, clip)
    }
}

pub(crate) fn advance(label: &Label) -> f64 {
    label
        .layout
        .lines
        .first()
        .map_or(0., |line| line.advance as f64)
}
