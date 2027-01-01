use super::{
    Result,
    paths::{Scale, color},
};
use crate::plate::inverse;
use crate::{Affine, Contour, DevicePoint, EMU_PER_PT, Ink, Mark, RenderError, Rotation};
use eoc_model::memory::{Category, Charge, reserve};
use eoc_model::{EditTarget, Model, ObjectId, Script, TextFormat};
use eoc_text::{
    Baseline, Cluster, FontId, Fonts, LayoutError, LineBox, Paragraph, StyledRange, TextStyle,
};
use std::collections::HashMap;
use std::sync::Arc;
use tiny_skia::{FillRule, PathBuilder, Pixmap, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

mod slide;
pub(super) use slide::paint as paint_slide;
pub use slide::{PositionedSlideLine, SlideTextInk, SlideTextLine, layout_slide_text};

pub fn text_style(base: &TextStyle, format: &eoc_model::Format) -> TextStyle {
    let mut style = base.clone();
    if let Some(language) = &format.language {
        style.language.clone_from(language);
    }
    if let Some(family) = &format.font_family {
        style.families.retain(|name| name != family);
        style.families.insert(0, family.clone());
    }
    if let Some(size) = format.font_size_hundredths_pt {
        style.size_emu = i64::from(size.get()) * (EMU_PER_PT / 100);
    }
    if let Some(script) = format.script {
        style.baseline = match script {
            Script::Baseline => Baseline::Normal,
            Script::Superscript => Baseline::Super,
            Script::Subscript => Baseline::Sub,
        };
    }
    if let Some(bold) = format.bold {
        style.style.weight = if bold { 700 } else { 400 };
        style.axes.retain(|axis| axis.tag != *b"wght");
    }
    if let Some(italic) = format.italic {
        style.style.italic = italic;
        style
            .axes
            .retain(|axis| !matches!(&axis.tag, b"ital" | b"slnt"));
    }
    if let Some(spacing) = format.spacing {
        style.spacing_emu = i64::from(spacing) * eoc_model::EMU_PER_TWIP;
    }
    if let Some(rise) = format.position {
        style.rise_emu = i64::from(rise) * (EMU_PER_PT / 2);
    }
    if let Some(width) = format.width_percent {
        style.width_percent = width;
    }
    if let Some(threshold) = format.kern {
        let enabled = threshold != 0 && style.size_emu >= i64::from(threshold) * (EMU_PER_PT / 2);
        style.features.retain(|f| f.tag != *b"kern");
        style.features.push(eoc_text::Feature {
            tag: *b"kern",
            value: u32::from(enabled),
        });
    }
    style
}

pub fn styled_ranges(base: &TextStyle, formats: Vec<TextFormat>) -> Vec<StyledRange> {
    let mut result: Vec<StyledRange> = Vec::new();
    for TextFormat { bytes, format } in formats {
        let style = text_style(base, &format);
        // Changes to ink color alone must not interrupt joining or ligatures.
        if &style == base {
            continue;
        }
        if let Some(last) = result.last_mut()
            && last.bytes.end == bytes.start
            && last.style == style
        {
            last.bytes.end = bytes.end;
        } else {
            result.push(StyledRange { bytes, style });
        }
    }
    result
}

#[derive(Default)]
pub(crate) struct Outline(pub(crate) PathBuilder);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn highlights(
    canvas: &mut Pixmap,
    scale: Scale,
    line: &eoc_text::LineBox,
    value: &str,
    formats: &[TextFormat],
    transform: Transform,
) -> Result<()> {
    let y = (line.offset as f64 * scale.y) as f32;
    let h = (line.thickness as f64 * scale.y) as f32;
    for cluster in &line.clusters {
        if cluster.advance <= 0 || cluster.graphemes.is_empty() {
            continue;
        }
        let start = formats.partition_point(|span| span.bytes.end <= cluster.bytes.start);
        let relevant = &formats[start..];
        if !relevant
            .iter()
            .take_while(|s| s.bytes.start < cluster.bytes.end)
            .any(|s| s.format.highlight_rgb.is_some())
        {
            continue;
        }
        for edge in
            eoc_text::boundaries(&value[cluster.bytes.clone()]).take(cluster.graphemes.len())
        {
            let at = cluster.bytes.start + edge.utf8;
            let index = relevant.partition_point(|span| span.bytes.end <= at);
            let Some([r, g, b]) = relevant
                .get(index)
                .filter(|s| s.bytes.contains(&at))
                .and_then(|s| s.format.highlight_rgb)
            else {
                continue;
            };
            let count = cluster.graphemes.len();
            let position = if cluster.rtl {
                count - 1 - edge.grapheme
            } else {
                edge.grapheme
            };
            let width = cluster.advance as f64 * scale.x / count as f64;
            let x = cluster.start as f64 * scale.x + position as f64 * width;
            let rect = tiny_skia::Rect::from_xywh(x as f32, y, width as f32, h)
                .ok_or(RenderError::InvalidGeometry)?;
            let mut fill = color([r, g, b, 255]);
            fill.anti_alias = false;
            canvas.fill_rect(rect, &fill, transform, None);
        }
    }
    Ok(())
}

pub(super) fn draw(
    canvas: &mut Pixmap,
    scale: Scale,
    fonts: &mut Fonts,
    model: &Model,
    id: ObjectId,
    value: &str,
    base: [u8; 4],
) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    let style = TextStyle::default();
    let formats = model.layout_formats(EditTarget::Object(id))?;
    let ranges = styled_ranges(&style, formats.clone());
    let max_size = ranges
        .iter()
        .map(|range| range.style.size_emu)
        .max()
        .unwrap_or(style.size_emu);
    let paragraph = Paragraph::new(scale.width as i64, max_size * 6 / 5);
    let layout = fonts.layout(value, &style, &ranges, &paragraph)?;
    let highlighted = formats.iter().any(|s| s.format.highlight_rgb.is_some());
    for line in layout.lines {
        if line.offset as f64 >= scale.height {
            break;
        }
        if highlighted {
            highlights(canvas, scale, &line, value, &formats, Transform::identity())?;
        }
        let baseline = (line.offset as f64 + line.thickness as f64 * 0.8) * scale.y;
        draw_line(
            canvas,
            fonts,
            &line,
            &LinePaint {
                origin: DevicePoint { x: 0., y: baseline },
                scale: (scale.x, scale.y),
                rotation: Rotation::new(0),
                formats: &formats,
                base,
            },
        )?;
    }
    Ok(())
}

/// A clipped transparent RGBA surface for already shaped horizontal lines.
pub struct GlyphCanvas(pub(super) Pixmap, pub(super) Charge);

impl GlyphCanvas {
    pub const MAX_BYTES: usize = super::MAX_PIXEL_BYTES;

    pub fn new(width: u32, height: u32, byte_limit: usize) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(RenderError::InvalidGeometry);
        }
        if u64::from(width) * u64::from(height) > (byte_limit.min(Self::MAX_BYTES) / 4) as u64 {
            return Err(RenderError::ResourceLimit);
        }
        let room = reserve(Category::Tiles, u64::from(width) * u64::from(height) * 4)?;
        let pixels = Pixmap::new(width, height).ok_or(RenderError::ResourceLimit)?;
        Ok(Self(pixels, room))
    }

    /// The baseline is in device pixels, the scale in pixels per EMU and the angle in 1/60000 degrees.
    pub fn line(
        &mut self,
        fonts: &Fonts,
        line: &LineBox,
        origin: DevicePoint,
        scale: f64,
        angle: i32,
        base: [u8; 4],
    ) -> Result<()> {
        self.stretched_line(fonts, line, origin, [scale; 2], angle, base)
    }

    /// Like `line`, with separate scales along the horizontal and vertical canvas axes.
    pub fn stretched_line(
        &mut self,
        fonts: &Fonts,
        line: &LineBox,
        origin: DevicePoint,
        scale: [f64; 2],
        angle: i32,
        base: [u8; 4],
    ) -> Result<()> {
        self.styled_line(fonts, line, origin, scale, angle, base, &[])
    }

    /// Sorted runs index the shaped text. A run without a color uses the base.
    #[expect(clippy::too_many_arguments)]
    pub fn styled_line(
        &mut self,
        fonts: &Fonts,
        line: &LineBox,
        origin: DevicePoint,
        scale: [f64; 2],
        angle: i32,
        base: [u8; 4],
        formats: &[TextFormat],
    ) -> Result<()> {
        if !origin.x.is_finite()
            || !origin.y.is_finite()
            || scale.iter().any(|s| !s.is_finite() || *s <= 0.)
        {
            return Err(RenderError::InvalidGeometry);
        }
        draw_line(
            &mut self.0,
            fonts,
            line,
            &LinePaint {
                origin,
                scale: (scale[0], scale[1]),
                rotation: Rotation::new(angle),
                formats,
                base,
            },
        )
    }

    pub fn premultiplied_rgba(&self) -> &[u8] {
        self.0.data()
    }
}

struct LinePaint<'a> {
    origin: DevicePoint,
    scale: (f64, f64),
    rotation: Rotation,
    formats: &'a [TextFormat],
    base: [u8; 4],
}

fn draw_line(
    canvas: &mut Pixmap,
    fonts: &Fonts,
    line: &LineBox,
    brush: &LinePaint<'_>,
) -> Result<()> {
    let formats = brush.formats;
    for cluster in &line.clusters {
        if cluster.glyphs.is_empty() {
            continue;
        }
        let face = face(fonts, cluster)?;
        let idx = formats.partition_point(|range| range.bytes.end <= cluster.bytes.start);
        let rgba = formats
            .get(idx)
            .filter(|range| range.bytes.contains(&cluster.bytes.start))
            .and_then(|range| range.format.color_rgb)
            .map_or(brush.base, |[r, g, b]| [r, g, b, 255]);
        let paint = color(rgba);
        for (id, [[a, b, x], [c, d, y]]) in positions(cluster, face.units_per_em(), brush) {
            if let Some(outline) = outline(&face, id)? {
                let [a, b, c, d, x, y] = [a, b, c, d, x, y].map(|n| n as f32);
                let transform = Transform::from_row(a, c, b, d, x, y);
                canvas.fill_path(&outline, &paint, FillRule::Winding, transform, None);
            }
        }
    }
    Ok(())
}

fn face<'a>(fonts: &'a Fonts, cluster: &Cluster) -> Result<Face<'a>> {
    let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
        .map_err(|_| LayoutError::InvalidFont)?;
    for axis in cluster.axes.iter() {
        face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
            .ok_or(LayoutError::InvalidStyle)?;
    }
    Ok(face)
}

/// `None` for a glyph without ink.
fn outline(face: &Face<'_>, id: u16) -> Result<Option<tiny_skia::Path>> {
    let mut path = Outline::default();
    if face.outline_glyph(GlyphId(id), &mut path).is_some() {
        return path
            .0
            .finish()
            .ok_or(RenderError::UnsupportedGlyph(id))
            .map(Some);
    }
    if face.glyph_raster_image(GlyphId(id), u16::MAX).is_some()
        || face.glyph_svg_image(GlyphId(id)).is_some()
    {
        return Err(RenderError::UnsupportedGlyph(id));
    }
    Ok(None)
}

/// Every glyph with the matrix from its font units to the canvas.
fn positions(
    cluster: &Cluster,
    units: u16,
    brush: &LinePaint<'_>,
) -> impl Iterator<Item = (u16, Affine)> {
    let (ux, uy) = brush.rotation.apply(1., 0., 0., 0.);
    let (vx, vy) = brush.rotation.apply(0., 1., 0., 0.);
    let (sx, sy) = brush.scale;
    let across = cluster.x_size_emu as f64 / f64::from(units) * sx;
    let up = cluster.size_emu as f64 / f64::from(units) * sy;
    let DevicePoint { x: left, y: top } = brush.origin;
    let mut pen = [cluster.start as f64, 0.];
    cluster.glyphs.iter().map(move |glyph| {
        let dx = (pen[0] + glyph.x_offset as f64) * sx;
        let dy = -(pen[1] + glyph.y_offset as f64) * sy;
        pen[0] += glyph.x_advance as f64;
        pen[1] += glyph.y_advance as f64;
        let place = [
            [ux * across, -vx * up, left + ux * dx + vx * dy],
            [uy * across, -vy * up, top + uy * dx + vy * dy],
        ];
        (glyph.id, place)
    })
}

type Style = (FontId, Vec<([u8; 4], u32)>);

#[derive(Debug, Default)]
struct Lettering {
    units: u16,
    /// By glyph and by the size in pixels for which the outline is fine enough.
    outlines: HashMap<(u16, u32), Option<Arc<Contour>>>,
}

/// Glyph outlines that keep their identity at every position, size, angle and colour.
#[derive(Debug, Default)]
pub struct Letters(HashMap<Style, Lettering>);

impl Letters {
    /// The same glyphs as [`GlyphCanvas::stretched_line`], as marks for a plate.
    pub fn line(
        &mut self,
        fonts: &Fonts,
        line: &LineBox,
        origin: DevicePoint,
        scale: [f64; 2],
        angle: i32,
        rgba: [u8; 4],
    ) -> Result<Vec<Mark>> {
        let brush = LinePaint {
            origin,
            scale: (scale[0], scale[1]),
            rotation: Rotation::new(angle),
            formats: &[],
            base: rgba,
        };
        let mut marks = Vec::new();
        for cluster in line.clusters.iter().filter(|c| !c.glyphs.is_empty()) {
            let axes = cluster.axes.iter().map(|a| (a.tag, a.value.to_bits()));
            let style = (cluster.font, axes.collect());
            let mut parsed = None;
            let lettering = match self.0.entry(style) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let face = parsed.insert(face(fonts, cluster)?);
                    entry.insert(Lettering {
                        units: face.units_per_em(),
                        outlines: HashMap::new(),
                    })
                }
            };
            let pixels = [
                cluster.x_size_emu as f64 * scale[0],
                cluster.size_emu as f64 * scale[1],
            ];
            let level = (pixels[0].max(pixels[1]).ceil().max(1.) as u32).next_power_of_two();
            for (id, place) in positions(cluster, lettering.units, &brush) {
                let contour = match lettering.outlines.get(&(id, level)) {
                    Some(contour) => contour.clone(),
                    None => {
                        if parsed.is_none() {
                            parsed = Some(face(fonts, cluster)?);
                        }
                        let face = parsed.as_ref().ok_or(LayoutError::InvalidFont)?;
                        let step = f64::from(level) / f64::from(lettering.units);
                        let contour = outline(face, id)?
                            .map(|path| Contour::new(&path, [step; 2], false, false))
                            .transpose()?
                            .filter(|contour| !contour.is_empty())
                            .map(Arc::new);
                        lettering.outlines.insert((id, level), contour.clone());
                        contour
                    }
                };
                if let Some(contour) = contour {
                    marks.push(Mark::Figure {
                        contour,
                        place: inverse(&place),
                        ink: Ink::Solid(rgba),
                    });
                }
            }
        }
        Ok(marks)
    }
}
