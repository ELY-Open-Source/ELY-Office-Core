use super::{
    Result,
    paths::{Scale, color},
};
use crate::{DevicePoint, EMU_PER_PT, RenderError, Rotation};
use eoc_model::memory::{Category, Charge, reserve};
use eoc_model::{EditTarget, Emphasis, Ligatures, Model, ObjectId, Script, TextFormat};
use eoc_text::{
    Baseline, Caps, EmojiColors, Fonts, Ink, LayoutError, LineBox, Marks, Paragraph, Shift,
    StyledRange, TextStyle,
};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

mod color;
mod rules;
mod slide;
pub use color::{ColorGlyph, color_glyph};
pub use rules::{AsianText, LineRules, TextRule, text_rules};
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
    if let Some(rise) = format.baseline {
        // PowerPoint 16.0.20625 draws raised and lowered text at 2/3 of its size.
        style.baseline = match rise {
            0 => Baseline::Normal,
            rise => Baseline::Shifted(Shift { size: 66_667, rise }),
        };
    }
    let all = format.caps.unwrap_or(style.caps == Caps::All);
    let small = format.small_caps.unwrap_or(style.caps == Caps::Small);
    style.caps = match (all, small) {
        (true, _) => Caps::All,
        (false, true) => Caps::Small,
        (false, false) => Caps::Plain,
    };
    if let Some(ligatures) = format.ligatures {
        for (tag, on) in [
            (*b"liga", ligatures.standard),
            (*b"clig", ligatures.contextual),
            (*b"hlig", ligatures.historical),
            (*b"dlig", ligatures.discretional),
        ] {
            style.features.retain(|feature| feature.tag != tag);
            let value = u32::from(on);
            style.features.push(eoc_text::Feature { tag, value });
        }
        style.opentype = ligatures != Ligatures::default();
    }
    if let Some(emphasis) = format.emphasis {
        style.marks = Marks {
            under: emphasis == Emphasis::UnderDot,
            beside: !matches!(emphasis, Emphasis::None | Emphasis::UnderDot),
        };
    }
    if let Some(rtl) = format.rtl {
        style.rtl = Some(rtl);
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
        style.pair_kerning = enabled;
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
    let style = TextStyle {
        drawing: true,
        ..TextStyle::default()
    };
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
                window: None,
                rules: LineRules::SLIDE,
            },
        )?;
    }
    Ok(())
}

/// A clipped transparent RGBA surface for already shaped horizontal lines.
pub struct GlyphCanvas(
    pub(super) Pixmap,
    pub(super) Charge,
    /// The page pixel at the top left, when marks are placed on a page that this canvas shows in part.
    pub(super) Option<[i64; 2]>,
    pub(super) LineRules,
);

/// An empty surface for one whole mark, with its top left page pixel. `None` when the canvas does
/// not show the mark. What is drawn here depends on the page only, never on the part shown.
pub(super) fn surface(
    canvas: &Pixmap,
    window: [i64; 2],
    [low, high]: [[f64; 2]; 2],
) -> Result<Option<(GlyphCanvas, [f64; 2])>> {
    let start = low.map(|v| v.floor() - 1.);
    let size: [f64; 2] = std::array::from_fn(|i| high[i].ceil() + 1. - start[i]);
    let shown = [canvas.width(), canvas.height()].map(f64::from);
    if (0..2).any(|i| {
        let at = start[i] - window[i] as f64;
        at + size[i] <= 0. || at >= shown[i]
    }) {
        return Ok(None);
    }
    let [width, height] = size.map(|v| v as u32);
    let own = GlyphCanvas::new(width, height, GlyphCanvas::MAX_BYTES)?;
    Ok(Some((own, start)))
}

pub(super) fn paste(canvas: &mut Pixmap, window: [i64; 2], own: &GlyphCanvas, start: [f64; 2]) {
    let [x, y] = std::array::from_fn(|i| (start[i] - window[i] as f64) as i32);
    let paint = PixmapPaint::default();
    canvas.draw_pixmap(x, y, own.0.as_ref(), &paint, Transform::identity(), None);
}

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
        Ok(Self(pixels, room, None, LineRules::default()))
    }

    /// Draw underlines and strikes as the given application does.
    pub fn with_line_rules(mut self, rules: LineRules) -> Self {
        self.3 = rules;
        self
    }

    pub fn set_line_rules(&mut self, rules: LineRules) {
        self.3 = rules;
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
                window: self.2,
                rules: self.3,
            },
        )
    }

    /// Draws lines that `text_rules` placed for a line of text, with the values that `line` takes.
    pub fn rules(
        &mut self,
        rules: &[TextRule],
        origin: DevicePoint,
        scale: f64,
        angle: i32,
        base: [u8; 4],
    ) -> Result<()> {
        if !origin.x.is_finite() || !origin.y.is_finite() || !scale.is_finite() || scale <= 0. {
            return Err(RenderError::InvalidGeometry);
        }
        let brush = LinePaint {
            origin,
            scale: (scale, scale),
            rotation: Rotation::new(angle),
            formats: &[],
            base,
            window: self.2,
            rules: self.3,
        };
        draw_rules(&mut self.0, rules, &brush)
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
    window: Option<[i64; 2]>,
    rules: LineRules,
}

fn draw_line(
    canvas: &mut Pixmap,
    fonts: &Fonts,
    line: &LineBox,
    brush: &LinePaint<'_>,
) -> Result<()> {
    let (ux, uy) = brush.rotation.apply(1., 0., 0., 0.);
    let (vx, vy) = brush.rotation.apply(0., 1., 0., 0.);
    let (sx, sy) = brush.scale;
    let formats = brush.formats;
    for cluster in &line.clusters {
        if cluster.glyphs.is_empty() {
            continue;
        }
        let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
            .map_err(|_| LayoutError::InvalidFont)?;
        for axis in cluster.axes.iter() {
            face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
                .ok_or(LayoutError::InvalidStyle)?;
        }
        let horizontal = cluster.x_size_emu as f64 / f64::from(face.units_per_em());
        let factor = cluster.size_emu as f64 / f64::from(face.units_per_em());
        let idx = formats.partition_point(|range| range.bytes.end <= cluster.bytes.start);
        let rgba = formats
            .get(idx)
            .filter(|range| range.bytes.contains(&cluster.bytes.start))
            .and_then(|range| range.format.color_rgb)
            .map_or(brush.base, |[r, g, b]| [r, g, b, 255]);
        let paint = color(rgba);
        let colors = if cluster.synthesis.black {
            EmojiColors::None
        } else {
            fonts.emoji_colors()
        };
        let mut x = cluster.start as f64;
        let mut y = 0.;
        for glyph in &cluster.glyphs {
            let mut path = Outline::default();
            let id = GlyphId(glyph.id);
            let em = (cluster.size_emu as f64 * sy.abs()) as f32;
            let ink = [rgba[0], rgba[1], rgba[2]];
            if let Some(picture) = color_glyph(&face, id, em, ink, colors) {
                let dx = (x + glyph.x_offset as f64) * sx;
                let dy = -(y + glyph.y_offset as f64) * sy;
                let [left, top] = brush.window.map_or([0.; 2], |at| at.map(|v| v as f64));
                // The picture counts in parts of the height of the type, which may be stretched.
                let wide = cluster.x_size_emu as f64 * sx / f64::from(em);
                let turn = [ux * wide, uy * wide, vx, vy].map(|n| n as f32);
                let at = [
                    brush.origin.x + ux * dx + vx * dy - left,
                    brush.origin.y + uy * dx + vy * dy - top,
                ]
                .map(|n| n as f32);
                let [a, c, b, d] = turn;
                let place = Transform::from_row(a, c, b, d, at[0], at[1])
                    .pre_translate(picture.left as f32, -picture.top as f32);
                let smooth = PixmapPaint {
                    quality: tiny_skia::FilterQuality::Bilinear,
                    ..PixmapPaint::default()
                };
                canvas.draw_pixmap(0, 0, picture.pixmap.as_ref(), &smooth, place, None);
                x += glyph.x_advance as f64;
                y += glyph.y_advance as f64;
                continue;
            }
            let ink = cluster.synthesis.draw(&face, id, &mut path);
            if ink != Ink::Blank
                && let Some(outline) = path.0.finish()
            {
                let dx = (x + glyph.x_offset as f64) * sx;
                let dy = -(y + glyph.y_offset as f64) * sy;
                let turn = [
                    ux * horizontal * sx,
                    uy * horizontal * sx,
                    -vx * factor * sy,
                    -vy * factor * sy,
                ]
                .map(|n| n as f32);
                let at = [
                    brush.origin.x + ux * dx + vx * dy,
                    brush.origin.y + uy * dx + vy * dy,
                ];
                if let Some(window) = brush.window {
                    whole_glyph(canvas, outline, turn, at, window, &paint)?;
                } else {
                    let ([a, c, b, d], [x, y]) = (turn, at.map(|n| n as f32));
                    let transform = Transform::from_row(a, c, b, d, x, y);
                    canvas.fill_path(&outline, &paint, FillRule::Winding, transform, None);
                }
            }
            x += glyph.x_advance as f64;
            y += glyph.y_advance as f64;
        }
    }
    draw_rules(
        canvas,
        &text_rules(fonts, line, formats, brush.rules)?,
        brush,
    )
}

fn draw_rules(canvas: &mut Pixmap, rules: &[TextRule], brush: &LinePaint<'_>) -> Result<()> {
    let (ux, uy) = brush.rotation.apply(1., 0., 0., 0.);
    let (vx, vy) = brush.rotation.apply(0., 1., 0., 0.);
    let (sx, sy) = brush.scale;
    let [left, top] = brush.window.map_or([0.; 2], |at| at.map(|v| v as f64));
    let transform = Transform::from_row(
        ux as f32,
        uy as f32,
        vx as f32,
        vy as f32,
        (brush.origin.x - left) as f32,
        (brush.origin.y - top) as f32,
    );
    for rule in rules {
        let mut path = PathBuilder::new();
        for (index, [x, y]) in rule.corners.iter().enumerate() {
            let (x, y) = ((x * sx) as f32, (-y * sy) as f32);
            if index == 0 {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
        }
        path.close();
        let path = path.finish().ok_or(RenderError::InvalidGeometry)?;
        let paint = color(rule.rgb.map_or(brush.base, |[r, g, b]| [r, g, b, 255]));
        canvas.fill_path(&path, &paint, FillRule::Winding, transform, None);
    }
    Ok(())
}

/// Rasterises a glyph uncut at its place on the page and copies the part the canvas shows.
fn whole_glyph(
    canvas: &mut Pixmap,
    outline: tiny_skia::Path,
    [a, c, b, d]: [f32; 4],
    at: [f64; 2],
    window: [i64; 2],
    paint: &Paint<'_>,
) -> Result<()> {
    let cell = at.map(f64::floor);
    let [x, y]: [f32; 2] = std::array::from_fn(|i| (at[i] - cell[i]) as f32);
    let outline = outline
        .transform(Transform::from_row(a, c, b, d, x, y))
        .ok_or(RenderError::InvalidGeometry)?;
    let ink = outline.bounds();
    let low = [ink.left(), ink.top()];
    let high = [ink.right(), ink.bottom()];
    let place = |side: [f32; 2]| std::array::from_fn(|i| cell[i] + f64::from(side[i]));
    let Some((mut own, start)) = surface(canvas, window, [place(low), place(high)])? else {
        return Ok(());
    };
    let [x, y] = std::array::from_fn(|i| (cell[i] - start[i]) as f32);
    let move_by = Transform::from_translate(x, y);
    own.0
        .fill_path(&outline, paint, FillRule::Winding, move_by, None);
    paste(canvas, window, &own, start);
    Ok(())
}
