use super::{
    Result,
    paths::{Scale, color},
};
use crate::{EMU_PER_PT, RenderError};
use eoc_model::{EditTarget, Model, ObjectId, TextFormat};
use eoc_text::{Fonts, LayoutError, Paragraph, StyledRange, TextStyle};
use tiny_skia::{FillRule, PathBuilder, Pixmap, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

pub fn styled_ranges(base: &TextStyle, formats: Vec<TextFormat>) -> Vec<StyledRange> {
    let mut result: Vec<StyledRange> = Vec::new();
    for TextFormat { bytes, format } in formats {
        let mut style = base.clone();
        if let Some(family) = format.font_family {
            style.families.retain(|name| name != &family);
            style.families.insert(0, family);
        }
        if let Some(size) = format.font_size_hundredths_pt {
            style.size_emu = i64::from(size.get()) * (EMU_PER_PT / 100);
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
    for line in layout.lines {
        if line.offset as f64 >= scale.height {
            break;
        }
        let baseline = (line.offset as f64 + line.thickness as f64 * 0.8) * scale.y;
        for cluster in line.clusters {
            if cluster.glyphs.is_empty() {
                continue;
            }
            let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
                .map_err(|_| LayoutError::InvalidFont)?;
            for axis in cluster.axes.iter() {
                face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
                    .ok_or(LayoutError::InvalidStyle)?;
            }
            let factor = cluster.size_emu as f64 / f64::from(face.units_per_em());
            let idx = formats.partition_point(|range| range.bytes.end <= cluster.bytes.start);
            let rgba = formats
                .get(idx)
                .filter(|range| range.bytes.contains(&cluster.bytes.start))
                .and_then(|range| range.format.color_rgb)
                .map_or(base, |[r, g, b]| [r, g, b, 255]);
            let paint = color(rgba);
            let mut x = cluster.start as f64;
            let mut y = 0.;
            for glyph in cluster.glyphs {
                let mut path = Outline::default();
                if face.outline_glyph(GlyphId(glyph.id), &mut path).is_some() {
                    let transform = Transform::from_row(
                        (factor * scale.x) as f32,
                        0.,
                        0.,
                        -(factor * scale.y) as f32,
                        ((x + glyph.x_offset as f64) * scale.x) as f32,
                        (baseline - (y + glyph.y_offset as f64) * scale.y) as f32,
                    );
                    let outline = path
                        .0
                        .finish()
                        .ok_or(RenderError::UnsupportedGlyph(glyph.id))?;
                    canvas.fill_path(&outline, &paint, FillRule::Winding, transform, None);
                } else if face
                    .glyph_raster_image(GlyphId(glyph.id), u16::MAX)
                    .is_some()
                    || face.glyph_svg_image(GlyphId(glyph.id)).is_some()
                {
                    return Err(RenderError::UnsupportedGlyph(glyph.id));
                }
                x += glyph.x_advance as f64;
                y += glyph.y_advance as f64;
            }
        }
    }
    Ok(())
}
