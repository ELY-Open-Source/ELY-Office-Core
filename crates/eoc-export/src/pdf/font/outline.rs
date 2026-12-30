use super::super::{PdfError, Result, Writer, real};
use eoc_model::EMU_PER_PT;
use eoc_render::math::MathPath;
use eoc_text::{Cluster, FontId};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

#[derive(Clone, Copy, Default)]
pub(super) struct Bounds([i32; 4]);

impl Bounds {
    pub(super) fn include(&mut self, other: Self) {
        let [x, y, right, top] = &mut self.0;
        *x = (*x).min(other.0[0]);
        *y = (*y).min(other.0[1]);
        *right = (*right).max(other.0[2]);
        *top = (*top).max(other.0[3]);
    }

    pub(super) fn array(self) -> String {
        let [x, y, right, top] = self.0;
        format!("{x} {y} {right} {top}")
    }
}

type Point = [f64; 2];

#[derive(Default)]
struct Path {
    scale: Point,
    origin: Point,
    last: Point,
    bounds: Bounds,
    data: String,
    invalid: bool,
}

impl Path {
    fn point(&self, x: f32, y: f32) -> Point {
        [
            self.origin[0] + f64::from(x) * self.scale[0],
            self.origin[1] + f64::from(y) * self.scale[1],
        ]
    }

    fn emit(&mut self, [x, y]: Point, op: &str) {
        if !x.is_finite() || !y.is_finite() || x.abs().max(y.abs()) > f64::from(i32::MAX) {
            self.invalid = true;
            return;
        }
        self.bounds.include(Bounds([
            x.floor() as i32,
            y.floor() as i32,
            x.ceil() as i32,
            y.ceil() as i32,
        ]));
        self.data.push_str(&real(x));
        self.data.push(' ');
        self.data.push_str(&real(y));
        self.data.push_str(op);
        self.last = [x, y];
    }
}

impl OutlineBuilder for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.emit(self.point(x, y), " m\n");
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.emit(self.point(x, y), " l\n");
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let control = self.point(cx, cy);
        let to = self.point(x, y);
        let cubic = |point: Point| {
            [
                (point[0] + 2.0 * control[0]) / 3.0,
                (point[1] + 2.0 * control[1]) / 3.0,
            ]
        };
        self.emit(cubic(self.last), " ");
        self.emit(cubic(to), " ");
        self.emit(to, " c\n");
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.emit(self.point(x1, y1), " ");
        self.emit(self.point(x2, y2), " ");
        self.emit(self.point(x, y), " c\n");
    }

    fn close(&mut self) {
        self.data.push_str("h\n");
    }
}

pub(super) fn formula_path(
    ink: &MathPath<'_>,
    [x, top]: [i64; 2],
    content: &mut String,
) -> Result<()> {
    let unit = EMU_PER_PT as f64;
    let mut path = Path {
        scale: [ink.scale_emu[0] / unit, -ink.scale_emu[1] / unit],
        origin: [
            (x as f64 + ink.origin_emu[0]) / unit,
            (top as f64 - ink.origin_emu[1]) / unit,
        ],
        ..Path::default()
    };
    ink.outline(&mut path);
    if path.invalid || path.data.is_empty() {
        return Err(PdfError::InvalidStructure);
    }
    content
        .try_reserve(path.data.len() + 2)
        .map_err(|_| PdfError::ResourceLimit)?;
    content.push_str(&path.data);
    content.push_str("f\n");
    Ok(())
}

pub(super) fn check_glyph(
    face: &Face<'_>,
    font: FontId,
    glyph: u16,
    visible_notdef: bool,
) -> Result<GlyphId> {
    let id = GlyphId(glyph);
    if (glyph == 0 && !visible_notdef)
        || glyph >= face.number_of_glyphs()
        || face.is_color_glyph(id)
        || face.glyph_svg_image(id).is_some()
    {
        return Err(PdfError::UnsupportedGlyph { font, glyph });
    }
    Ok(id)
}

fn invisible(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
        )
}

pub(super) fn character(
    out: &mut Writer<'_>,
    face: &Face<'_>,
    cluster: &Cluster,
    text: &str,
    visible_notdef: bool,
) -> Result<(Bounds, String, String)> {
    let mut path = Path {
        scale: [1000.0 / f64::from(face.units_per_em()); 2],
        ..Path::default()
    };
    let x_scale = 1000.0 / cluster.x_size_emu as f64;
    let y_scale = 1000.0 / cluster.size_emu as f64;
    let mut x = 0i64;
    let mut y = 0i64;
    for glyph in &cluster.glyphs {
        out.check()?;
        let id = check_glyph(face, cluster.font, glyph.id, visible_notdef)?;
        let error = PdfError::UnsupportedGlyph {
            font: cluster.font,
            glyph: glyph.id,
        };
        path.origin = [
            x.checked_add(glyph.x_offset)
                .ok_or(PdfError::ResourceLimit)? as f64
                * x_scale,
            y.checked_add(glyph.y_offset)
                .ok_or(PdfError::ResourceLimit)? as f64
                * y_scale,
        ];
        let prior = path.data.len();
        let found = face.outline_glyph(id, &mut path).is_some();
        if path.invalid || found != (path.data.len() > prior) {
            return Err(error);
        }
        if found {
            path.data.push_str("f\n");
        } else if face.glyph_raster_image(id, u16::MAX).is_some()
            || (!text.chars().all(invisible) && face.glyph_index(' ') != Some(id))
        {
            return Err(error);
        }
        x = x
            .checked_add(glyph.x_advance)
            .ok_or(PdfError::ResourceLimit)?;
        y = y
            .checked_add(glyph.y_advance)
            .ok_or(PdfError::ResourceLimit)?;
    }
    if path.data.is_empty() && !text.chars().all(invisible) {
        return Err(PdfError::UnsupportedGlyph {
            font: cluster.font,
            glyph: 0,
        });
    }
    let width = real(cluster.advance as f64 * x_scale);
    let mut stream = format!("{width} 0 {} d1\n", path.bounds.array());
    stream.push_str(&path.data);
    Ok((path.bounds, width, stream))
}
