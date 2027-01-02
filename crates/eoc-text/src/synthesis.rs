use ttf_parser::{Face, GlyphId, OutlineBuilder, RasterImageFormat};

#[cfg(test)]
mod tests;

/// Office 16.0.20625 strokes the letters of a missing bold with 1/35 of the type size.
const STROKE: f32 = 1.0 / 35.0;
/// It leans the letters of a missing italic by one third of their height.
const LEAN: f32 = 1.0 / 3.0;
/// Longest corner of a stroke, in half widths. The default of PDF, which Office keeps.
const MITER: f32 = 10.0;

/// What the face of a cluster lacks of the requested style, so that it is drawn instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Synthesis {
    pub bold: bool,
    pub italic: bool,
    /// Drawn in the color of the text, whatever colors the font has for it.
    pub black: bool,
}

impl Synthesis {
    /// The angle of a drawn italic in degrees, clockwise from upright as a negative number.
    pub const ANGLE: f32 = -18.434_95;

    /// Draws a glyph with the stroke and the slant that its face lacks.
    pub fn draw(self, face: &Face<'_>, glyph: GlyphId, to: &mut dyn OutlineBuilder) -> Ink {
        if self.outline(face, glyph, to) {
            return Ink::Outline;
        }
        if !is_picture(face, glyph) {
            return Ink::Blank;
        }
        if !self.outline(face, GlyphId(0), to) {
            hollow(face, to);
        }
        Ink::Box
    }

    fn outline(self, face: &Face<'_>, glyph: GlyphId, to: &mut dyn OutlineBuilder) -> bool {
        if !self.bold && !self.italic {
            return face.outline_glyph(glyph, to).is_some();
        }
        let mut path = Path::default();
        if face.outline_glyph(glyph, &mut path).is_none() {
            return false;
        }
        if self.bold {
            path.widen(f32::from(face.units_per_em()) * STROKE / 2.0);
        }
        if self.italic {
            for [x, y] in path.contours.iter_mut().flat_map(|c| &mut c.points) {
                *x += *y * LEAN;
            }
        }
        path.replay(to);
        true
    }

    /// A box around the glyph as `outline` draws it: left, bottom, right and top in font units.
    pub fn bounds(self, face: &Face<'_>, glyph: GlyphId) -> Option<[f32; 4]> {
        let ink = face.glyph_bounding_box(glyph)?;
        let by = if self.bold {
            f32::from(face.units_per_em()) * STROKE / 2.0
        } else {
            0.0
        };
        let [left, bottom] = [ink.x_min, ink.y_min].map(|v| f32::from(v) - by);
        let [right, top] = [ink.x_max, ink.y_max].map(|v| f32::from(v) + by);
        let lean = if self.italic { LEAN } else { 0.0 };
        Some([left + bottom * lean, bottom, right + top * lean, top])
    }
}

/// What `Synthesis::draw` put on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Outline,
    /// The glyph is a picture without an outline. The box of its font stands in its place.
    Box,
    /// A space, or the empty box that some fonts have for characters they lack.
    Blank,
}

/// A glyph whose ink is a picture only. A font with outlines may also hold black and white bitmaps
/// of them for small sizes. There a glyph without an outline, such as the space, has no ink.
pub fn is_picture(face: &Face<'_>, glyph: GlyphId) -> bool {
    use RasterImageFormat::{BitmapPremulBgra32, PNG};
    face.glyph_bounding_box(glyph).is_none()
        && (face.glyph_svg_image(glyph).is_some()
            || face
                .glyph_raster_image(glyph, u16::MAX)
                .is_some_and(|image| {
                    matches!(image.format, PNG | BitmapPremulBgra32) || face.tables().glyf.is_none()
                }))
}

/// A box of half an em for a font that has none.
fn hollow(face: &Face<'_>, to: &mut dyn OutlineBuilder) {
    let em = f32::from(face.units_per_em());
    let mut frame = |inset: f32, reverse: bool| {
        let [low, high] = [inset, 0.7 * em - inset];
        let [left, right] = [0.05 * em + inset, 0.55 * em - inset];
        let mut corners = [[left, low], [left, high], [right, high], [right, low]];
        if reverse {
            corners.reverse();
        }
        to.move_to(corners[0][0], corners[0][1]);
        for [x, y] in &corners[1..] {
            to.line_to(*x, *y);
        }
        to.close();
    };
    frame(0.0, false);
    frame(0.05 * em, true);
}

type Point = [f32; 2];

#[derive(Default)]
struct Contour {
    points: Vec<Point>,
    /// How many points each segment adds: one for a line, two or three for a curve.
    segments: Vec<u8>,
}

#[derive(Default)]
struct Path {
    contours: Vec<Contour>,
}

impl Path {
    fn add<const N: usize>(&mut self, points: [Point; N]) {
        if let Some(contour) = self.contours.last_mut() {
            contour.points.extend(points);
            contour.segments.push(N as u8);
        }
    }

    /// Moves every edge outwards by the same distance, as a stroke of twice that width does.
    fn widen(&mut self, by: f32) {
        let area: f32 = self.contours.iter().map(Contour::area).sum();
        // Outer contours turn one way in TrueType and the other way in PostScript outlines.
        let by = by.copysign(area);
        for contour in &mut self.contours {
            contour.widen(by);
        }
    }

    fn replay(&self, to: &mut dyn OutlineBuilder) {
        for contour in &self.contours {
            let Some((&[x, y], mut rest)) = contour.points.split_first() else {
                continue;
            };
            to.move_to(x, y);
            for &count in &contour.segments {
                let (own, more) = rest.split_at(usize::from(count));
                match *own {
                    [[x, y]] => to.line_to(x, y),
                    [[a, b], [x, y]] => to.quad_to(a, b, x, y),
                    [[a, b], [c, d], [x, y]] => to.curve_to(a, b, c, d, x, y),
                    _ => {}
                }
                rest = more;
            }
            to.close();
        }
    }
}

impl OutlineBuilder for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.contours.push(Contour {
            points: vec![[x, y]],
            segments: Vec::new(),
        });
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.add([[x, y]]);
    }

    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.add([[a, b], [x, y]]);
    }

    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.add([[a, b], [c, d], [x, y]]);
    }

    fn close(&mut self) {}
}

impl Contour {
    /// Twice the signed area, positive when the contour turns to the left.
    fn area(&self) -> f32 {
        let next = self.points.iter().cycle().skip(1);
        (self.points.iter().zip(next))
            .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
            .sum()
    }

    fn widen(&mut self, by: f32) {
        // Equal neighbours have no edge between them and move together.
        let mut groups: Vec<(Point, usize)> = Vec::with_capacity(self.points.len());
        for &point in &self.points {
            match groups.last_mut() {
                Some((last, count)) if *last == point => *count += 1,
                _ => groups.push((point, 1)),
            }
        }
        let closed = groups.len() > 1 && groups[0].0 == groups[groups.len() - 1].0;
        let corners = groups.len() - usize::from(closed);
        if corners < 2 {
            return;
        }
        let corner = |at: usize| {
            let around = [at + corners - 1, at, at + 1].map(|i| groups[i % corners].0);
            moved(around, by)
        };
        let mut points = Vec::with_capacity(self.points.len());
        for (at, &(_, count)) in groups.iter().enumerate() {
            points.extend(std::iter::repeat_n(corner(at % corners), count));
        }
        self.points = points;
    }
}

/// Where the two edges at the middle point meet after both moved to their right by `by`.
fn moved([before, at, after]: [Point; 3], by: f32) -> Point {
    let edge = |from: Point, to: Point| {
        let [x, y] = [to[0] - from[0], to[1] - from[1]];
        let length = x.hypot(y);
        ([x / length, y / length], length)
    };
    let ((a, before), (b, after)) = (edge(before, at), edge(at, after));
    let across = [a[1] + b[1], -a[0] - b[0]];
    // The cosine of the turn plus one, which is twice the square of the cosine of its half.
    let open = 1.0 + a[0] * b[0] + a[1] * b[1];
    let turn = a[0] * b[1] - a[1] * b[0];
    let mut scale = by / open.max(2.0 / (MITER * MITER));
    // A corner never moves along its edges by more than the shorter one.
    let along = (scale * turn).abs();
    let shorter = before.min(after);
    if along > shorter {
        scale *= shorter / along;
    }
    [at[0] + across[0] * scale, at[1] + across[1] * scale]
}
