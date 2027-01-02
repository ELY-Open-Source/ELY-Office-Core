//! Glyphs that a font describes in colour, in its COLR table.
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, Pixmap,
    PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, SweepGradient, Transform,
};
use ttf_parser::colr::{self, CompositeMode, GradientExtend};
use ttf_parser::{Face, GlyphId, RgbaColor, Tag};

use super::Outline;
use eoc_text::EmojiColors;

/// Longest side of a picture in pixels.
const LIMIT: f32 = 2048.;

/// A picture of a glyph. Left and top count from its origin, in pixels and upwards.
pub struct ColorGlyph {
    pub pixmap: Pixmap,
    pub left: i32,
    pub top: i32,
}

/// Draws a glyph in its own colours, `em` pixels large. None for a glyph without any.
pub fn color_glyph(
    face: &Face<'_>,
    glyph: GlyphId,
    em: f32,
    ink: [u8; 3],
    colors: EmojiColors,
) -> Option<ColorGlyph> {
    if colors == EmojiColors::None
        || !face.is_color_glyph(glyph)
        || !(1. ..=LIMIT / 2.).contains(&em)
    {
        return None;
    }
    let scale = em / f32::from(face.units_per_em());
    let advance = f32::from(face.glyph_hor_advance(glyph)?) * scale;
    // Some glyphs reach past their cell. What stays empty is cut off again.
    let margin = (em / 2.).ceil();
    let width = (advance + 2. * margin).ceil().min(LIMIT);
    let height = (2. * em).ceil().min(LIMIT);
    let (left, top) = (-margin, (1.4 * em).ceil());
    let base = Transform::from_row(scale, 0., 0., -scale, -left, top);
    let mut painter = Painter {
        face,
        layers: vec![(
            Pixmap::new(width as u32, height as u32)?,
            BlendMode::SourceOver,
        )],
        transforms: vec![base],
        clips: Vec::new(),
        outline: None,
        clipped: false,
        failed: false,
    };
    let [red, green, blue] = ink;
    let ink = RgbaColor::new(red, green, blue, 255);
    let flat = (colors == EmojiColors::Flat)
        .then(|| layers(face, glyph, ink))
        .flatten();
    if let Some(layers) = flat {
        for (glyph, color) in layers {
            colr::Painter::outline_glyph(&mut painter, glyph);
            colr::Painter::paint(&mut painter, colr::Paint::Solid(color));
        }
    } else {
        face.paint_color_glyph(glyph, 0, ink, &mut painter)?;
    }
    let (pixmap, _) = painter.layers.pop()?;
    if painter.failed || !painter.layers.is_empty() {
        return None;
    }
    let (x, y, pixmap) = trimmed(&pixmap)?;
    Some(ColorGlyph {
        pixmap,
        left: left as i32 + x,
        top: top as i32 - y,
    })
}

/// The plain layers of a glyph from the first version of COLR, which newer fonts keep beside their
/// gradients, with the colours of the first palette of CPAL.
fn layers(face: &Face<'_>, glyph: GlyphId, ink: RgbaColor) -> Option<Vec<(GlyphId, RgbaColor)>> {
    let table = |tag| face.raw_face().table(Tag::from_bytes(tag));
    let (colr, cpal) = (table(b"COLR")?, table(b"CPAL")?);
    let short = |data: &[u8], at: usize| {
        let bytes = data.get(at..)?.first_chunk()?;
        Some(u16::from_be_bytes(*bytes))
    };
    let long = |data: &[u8], at: usize| {
        let bytes = data.get(at..)?.first_chunk()?;
        usize::try_from(u32::from_be_bytes(*bytes)).ok()
    };
    let (bases, count) = (long(colr, 4)?, usize::from(short(colr, 2)?));
    let base = (0..count)
        .map(|index| bases + 6 * index)
        .find(|&at| short(colr, at) == Some(glyph.0))?;
    let first = long(colr, 8)? + 4 * usize::from(short(colr, base + 2)?);
    let (colors, start) = (long(cpal, 8)?, usize::from(short(cpal, 12)?));
    (0..usize::from(short(colr, base + 4)?))
        .map(|index| {
            let layer = first + 4 * index;
            let color = match short(colr, layer + 2)? {
                u16::MAX => ink,
                entry => {
                    let at = colors + 4 * (start + usize::from(entry));
                    let &[blue, green, red, alpha] = cpal.get(at..)?.first_chunk()?;
                    RgbaColor::new(red, green, blue, alpha)
                }
            };
            Some((GlyphId(short(colr, layer)?), color))
        })
        .collect()
}

/// The part with ink, and where it starts.
fn trimmed(pixmap: &Pixmap) -> Option<(i32, i32, Pixmap)> {
    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let inked = |x: usize, y: usize| pixmap.pixels()[y * width + x].alpha() != 0;
    let rows = |y: &usize| (0..width).any(|x| inked(x, *y));
    let (top, bottom) = ((0..height).find(rows)?, (0..height).rev().find(rows)?);
    let columns = |x: &usize| (top..=bottom).any(|y| inked(*x, y));
    let (left, right) = ((0..width).find(columns)?, (0..width).rev().find(columns)?);
    let size = tiny_skia::IntRect::from_xywh(
        left as i32,
        top as i32,
        (right - left + 1) as u32,
        (bottom - top + 1) as u32,
    )?;
    Some((left as i32, top as i32, pixmap.clone_rect(size)?))
}

struct Painter<'f, 'a> {
    face: &'f Face<'a>,
    layers: Vec<(Pixmap, BlendMode)>,
    transforms: Vec<Transform>,
    clips: Vec<Mask>,
    outline: Option<Path>,
    /// The outline is the newest clip, so that a paint fills that and not the outline once more.
    clipped: bool,
    failed: bool,
}

impl Painter<'_, '_> {
    fn transform(&self) -> Transform {
        self.transforms.last().copied().unwrap_or_default()
    }

    fn clip(&mut self, path: Option<Path>) {
        let size = self
            .layers
            .last()
            .map(|(map, _)| (map.width(), map.height()));
        let mask = match (self.clips.last(), size) {
            (Some(mask), _) => Some(mask.clone()),
            (None, Some((width, height))) => Mask::new(width, height),
            (None, None) => None,
        };
        let Some(mut mask) = mask else {
            self.failed = true;
            return;
        };
        match path {
            Some(path) if self.clips.is_empty() => {
                mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            }
            Some(path) => {
                mask.intersect_path(&path, FillRule::Winding, true, Transform::identity());
            }
            // A glyph without an outline lets nothing through.
            None => mask.clear(),
        }
        self.clips.push(mask);
    }

    fn shader(&self, paint: &colr::Paint<'_>) -> Option<Shader<'static>> {
        let spread = |extend| match extend {
            GradientExtend::Pad => SpreadMode::Pad,
            GradientExtend::Repeat => SpreadMode::Repeat,
            GradientExtend::Reflect => SpreadMode::Reflect,
        };
        let stops = |stops: colr::GradientStopsIter<'_, '_>| -> Vec<GradientStop> {
            stops
                .map(|stop| GradientStop::new(stop.stop_offset, color(stop.color)))
                .collect()
        };
        let transform = self.transform();
        match paint {
            colr::Paint::Solid(solid) => Some(Shader::SolidColor(color(*solid))),
            colr::Paint::LinearGradient(g) => {
                // The third point turns the lines of equal colour. Its share along them is taken off.
                let (along, turn) = ([g.x1 - g.x0, g.y1 - g.y0], [g.x2 - g.x0, g.y2 - g.y0]);
                let length = turn[0] * turn[0] + turn[1] * turn[1];
                let share = if length == 0. {
                    0.
                } else {
                    (along[0] * turn[0] + along[1] * turn[1]) / length
                };
                let end = Point::from_xy(g.x1 - share * turn[0], g.y1 - share * turn[1]);
                let start = Point::from_xy(g.x0, g.y0);
                let stops = stops(g.stops(0, self.face.variation_coordinates()));
                LinearGradient::new(start, end, stops, spread(g.extend), transform)
            }
            colr::Paint::RadialGradient(g) => {
                let (from, to) = (Point::from_xy(g.x0, g.y0), Point::from_xy(g.x1, g.y1));
                let stops = stops(g.stops(0, self.face.variation_coordinates()));
                RadialGradient::new(from, g.r0, to, g.r1, stops, spread(g.extend), transform)
            }
            colr::Paint::SweepGradient(g) => {
                let center = Point::from_xy(g.center_x, g.center_y);
                let stops = stops(g.stops(0, self.face.variation_coordinates()));
                let [from, to] = [g.start_angle, g.end_angle].map(|half| half * 180.);
                SweepGradient::new(center, from, to, stops, spread(g.extend), transform)
            }
        }
    }
}

fn color(value: RgbaColor) -> Color {
    Color::from_rgba8(value.red, value.green, value.blue, value.alpha)
}

fn blend(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Source => BlendMode::Source,
        CompositeMode::Destination => BlendMode::Destination,
        CompositeMode::SourceOver => BlendMode::SourceOver,
        CompositeMode::DestinationOver => BlendMode::DestinationOver,
        CompositeMode::SourceIn => BlendMode::SourceIn,
        CompositeMode::DestinationIn => BlendMode::DestinationIn,
        CompositeMode::SourceOut => BlendMode::SourceOut,
        CompositeMode::DestinationOut => BlendMode::DestinationOut,
        CompositeMode::SourceAtop => BlendMode::SourceAtop,
        CompositeMode::DestinationAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::Hue => BlendMode::Hue,
        CompositeMode::Saturation => BlendMode::Saturation,
        CompositeMode::Color => BlendMode::Color,
        CompositeMode::Luminosity => BlendMode::Luminosity,
    }
}

impl<'a> colr::Painter<'a> for Painter<'_, 'a> {
    fn outline_glyph(&mut self, glyph: GlyphId) {
        let mut outline = Outline::default();
        let found = self.face.outline_glyph(glyph, &mut outline);
        let path = found.and_then(|_| outline.0.finish());
        self.outline = path.and_then(|path| path.transform(self.transform()));
        self.clipped = false;
    }

    fn paint(&mut self, paint: colr::Paint<'a>) {
        let Some(shader) = self.shader(&paint) else {
            // A gradient without an extent has no ink.
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let Some((canvas, _)) = self.layers.last_mut() else {
            self.failed = true;
            return;
        };
        let clip = self.clips.last();
        if self.clipped || self.outline.is_none() {
            let size = (canvas.width() as f32, canvas.height() as f32);
            if let Some(all) = Rect::from_xywh(0., 0., size.0, size.1) {
                canvas.fill_rect(all, &paint, Transform::identity(), clip);
            }
        } else if let Some(path) = &self.outline {
            canvas.fill_path(path, &paint, FillRule::Winding, Transform::identity(), clip);
        }
    }

    fn push_clip(&mut self) {
        let path = self.outline.clone();
        self.clip(path);
        self.clipped = true;
    }

    fn push_clip_box(&mut self, clip: colr::ClipBox) {
        let area = Rect::from_ltrb(clip.x_min, clip.y_min, clip.x_max, clip.y_max);
        let path = area.map(tiny_skia::PathBuilder::from_rect);
        let path = path.and_then(|path| path.transform(self.transform()));
        self.clip(path);
        self.clipped = true;
    }

    fn pop_clip(&mut self) {
        self.failed |= self.clips.pop().is_none();
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        let size = self
            .layers
            .last()
            .map(|(map, _)| (map.width(), map.height()));
        match size.and_then(|(width, height)| Pixmap::new(width, height)) {
            Some(layer) => self.layers.push((layer, blend(mode))),
            None => self.failed = true,
        }
    }

    fn pop_layer(&mut self) {
        let layer = self.layers.pop();
        let (Some((layer, mode)), Some((below, _))) = (layer, self.layers.last_mut()) else {
            self.failed = true;
            return;
        };
        let paint = PixmapPaint {
            blend_mode: mode,
            ..PixmapPaint::default()
        };
        let clip = self.clips.last();
        below.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), clip);
    }

    fn push_transform(&mut self, t: ttf_parser::Transform) {
        let own = Transform::from_row(t.a, t.b, t.c, t.d, t.e, t.f);
        self.transforms.push(self.transform().pre_concat(own));
    }

    fn pop_transform(&mut self) {
        self.failed |= self.transforms.len() < 2;
        self.transforms.pop();
    }
}
