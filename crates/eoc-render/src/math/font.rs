use super::letters::{self, Class};
use super::lines::Token;
use super::{Builder, Ink, Node, Result};
use crate::{MAX_EMU, RenderError, graphic::Outline, image};
use eoc_model::{EMU_PER_PT, MathStyle};
use eoc_text::{Cluster, Fonts, LayoutError, LineBox, Paragraph, TextStyle};
use std::mem::{size_of, size_of_val};
use tiny_skia::{Paint, Path, Pixmap, Transform};
use ttf_parser::{Face, GlyphId, Tag};

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub em: i64,
    pub x_height: i64,
    pub axis: i64,
    pub space: i64,
    pub rule: i64,
    pub numerator_gap: i64,
    pub denominator_gap: i64,
    pub numerator_up: i64,
    pub denominator_down: i64,
    pub sup_up: i64,
    /// The same under a root and in a denominator.
    pub sup_up_cramped: i64,
    pub sup_bottom: i64,
    pub sub_down: i64,
    pub sub_top: i64,
    pub script_gap: i64,
    pub script_space: i64,
    pub operator_height: i64,
    pub upper_gap: i64,
    pub lower_gap: i64,
    pub root_gap: i64,
    pub root_rule: i64,
    pub degree_raise: i64,
    pub upper_rise: i64,
    pub lower_drop: i64,
    pub sup_drop: i64,
    pub sub_drop: i64,
    pub degree_before: i64,
    /// Usually negative.
    pub degree_after: i64,
}

impl Metrics {
    fn new(face: &Face<'_>, em: i64, display: bool) -> Self {
        let math = face.tables().math.and_then(|t| t.constants);
        let measure = |value: Option<i16>, fallback: i64| {
            value
                .filter(|&v| v > 0)
                .map_or(fallback, |v| {
                    (i64::from(v) * em + i64::from(face.units_per_em()) / 2)
                        / i64::from(face.units_per_em())
                })
                .max(1)
        };
        let signed = |value: Option<i16>| {
            value.map_or(0, |v| i64::from(v) * em / i64::from(face.units_per_em()))
        };
        let either = |large: Option<i16>, usual: Option<i16>, fallback: i64| {
            measure(if display { large } else { usual }, fallback)
        };
        let x_height = measure(face.x_height(), em / 2);
        let axis = measure(math.map(|m| m.axis_height().value), x_height / 2);
        let thickness = measure(face.underline_metrics().map(|m| m.thickness), em / 20);
        let rule = measure(math.map(|m| m.fraction_rule_thickness().value), thickness);
        let sub = measure(face.subscript_metrics().map(|m| m.y_offset), em / 5);
        let sup = measure(face.superscript_metrics().map(|m| m.y_offset), em * 2 / 5);
        let space = (em / 9).max(1);
        Self {
            em,
            x_height,
            axis,
            space,
            rule,
            numerator_gap: either(
                math.map(|m| m.fraction_num_display_style_gap_min().value),
                math.map(|m| m.fraction_numerator_gap_min().value),
                rule * 2,
            ),
            denominator_gap: either(
                math.map(|m| m.fraction_denom_display_style_gap_min().value),
                math.map(|m| m.fraction_denominator_gap_min().value),
                rule * 2,
            ),
            numerator_up: either(
                math.map(|m| m.fraction_numerator_display_style_shift_up().value),
                math.map(|m| m.fraction_numerator_shift_up().value),
                em * 2 / 5,
            ),
            denominator_down: either(
                math.map(|m| m.fraction_denominator_display_style_shift_down().value),
                math.map(|m| m.fraction_denominator_shift_down().value),
                em / 3,
            ),
            sup_up: measure(math.map(|m| m.superscript_shift_up().value), sup),
            sup_up_cramped: measure(math.map(|m| m.superscript_shift_up_cramped().value), sup),
            sup_bottom: measure(math.map(|m| m.superscript_bottom_min().value), x_height / 4),
            sub_down: measure(math.map(|m| m.subscript_shift_down().value), sub),
            sub_top: measure(math.map(|m| m.subscript_top_max().value), x_height * 4 / 5),
            script_gap: measure(math.map(|m| m.sub_superscript_gap_min().value), rule * 4),
            script_space: measure(math.map(|m| m.space_after_script().value), em / 18),
            operator_height: measure(
                math.and_then(|m| i16::try_from(m.display_operator_min_height()).ok()),
                em * 6 / 5,
            ),
            upper_gap: measure(math.map(|m| m.upper_limit_gap_min().value), space),
            lower_gap: measure(math.map(|m| m.lower_limit_gap_min().value), space),
            root_gap: either(
                math.map(|m| m.radical_display_style_vertical_gap().value),
                math.map(|m| m.radical_vertical_gap().value),
                space,
            ),
            root_rule: measure(math.map(|m| m.radical_rule_thickness().value), rule),
            degree_raise: math.map_or(60, |m| {
                i64::from(m.radical_degree_bottom_raise_percent()).clamp(0, 100)
            }),
            upper_rise: signed(math.map(|m| m.upper_limit_baseline_rise_min().value)),
            lower_drop: signed(math.map(|m| m.lower_limit_baseline_drop_min().value)),
            sup_drop: math.map_or(x_height / 2, |m| {
                signed(Some(m.superscript_baseline_drop_max().value))
            }),
            sub_drop: math.map_or(rule, |m| {
                signed(Some(m.subscript_baseline_drop_min().value))
            }),
            degree_before: signed(math.map(|m| m.radical_kern_before_degree().value)),
            degree_after: signed(math.map(|m| m.radical_kern_after_degree().value)),
        }
    }
}

pub(super) fn face<'a>(fonts: &'a Fonts, cluster: &Cluster) -> Result<Face<'a>> {
    let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
        .map_err(|_| LayoutError::InvalidFont)?;
    for axis in cluster.axes.iter() {
        face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
            .ok_or(LayoutError::InvalidStyle)?;
    }
    Ok(face)
}

/// One font size in text, scripts and scripts of scripts.
pub(super) struct Sheet {
    pub styles: [TextStyle; 3],
    pub metrics: [Metrics; 3],
    /// Outside of fractions and scripts of an equation that stands alone.
    pub large: Metrics,
}

pub(super) fn sizes(fonts: &mut Fonts, style: &TextStyle) -> Result<Sheet> {
    // Let the text shaper resolve the primary face, variable axes, and style validation.
    let probe = fonts.layout(
        " ",
        style,
        &[],
        &Paragraph::new(MAX_EMU as i64, style.size_emu),
    )?;
    let cluster = probe
        .lines
        .first()
        .and_then(|l| l.clusters.first())
        .ok_or(LayoutError::MissingFont)?;
    let face = face(fonts, cluster)?;
    let math = face.tables().math.and_then(|t| t.constants);
    let script = math
        .map(|m| m.script_percent_scale_down())
        .filter(|n| (1..=100).contains(n))
        .unwrap_or(70);
    let small = math
        .map(|m| m.script_script_percent_scale_down())
        .filter(|n| (1..=script).contains(n))
        .unwrap_or(50.min(script));
    // Word rounds the sizes of scripts down to half points.
    let half = EMU_PER_PT / 2;
    let sizes = [100, script, small].map(|percent| {
        let size = ((style.size_emu * i64::from(percent) + 50) / 100).max(1);
        if percent == 100 || size < half {
            size
        } else {
            size / half * half
        }
    });
    let styles = sizes.map(|size_emu| TextStyle {
        size_emu,
        ..style.clone()
    });
    let metrics = sizes.map(|em| Metrics::new(&face, em, false));
    Ok(Sheet {
        styles,
        metrics,
        large: Metrics::new(&face, sizes[0], true),
    })
}

fn shape(face: &Face<'_>, glyph: u16) -> Option<Path> {
    let mut outline = Outline::default();
    face.outline_glyph(GlyphId(glyph), &mut outline)?;
    outline.0.finish()
}

pub(super) fn outline(face: &Face<'_>, glyph: u16) -> Result<Path> {
    Some(glyph)
        .filter(|&glyph| glyph != 0)
        .and_then(|glyph| shape(face, glyph))
        .ok_or(RenderError::UnsupportedGlyph(glyph))
}

pub(super) fn path_bytes(path: &Path) -> usize {
    size_of::<Ink>() + size_of_val(path.points()) + size_of_val(path.verbs())
}

impl Builder<'_> {
    pub(super) fn atom(
        &mut self,
        node: &mut Node,
        value: &str,
        style: Option<MathStyle>,
        level: usize,
        before: Class,
    ) -> Result<()> {
        // Bound transient shaping work before itemization can allocate per-character storage.
        if value.len() > image::MAX_PIXEL_BYTES / 1024 {
            return Err(RenderError::ResourceLimit);
        }
        if value.contains([
            '\r', '\n', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ]) {
            return Err(RenderError::InvalidGeometry);
        }
        let em = self.spaces[level];
        let mut last = before;
        let mut x = 0;
        for (index, token) in letters::tokens(value, before).into_iter().enumerate() {
            let plain = &value[token.bytes.clone()];
            if index > 0 {
                x += letters::space(last, token.class, em, level);
            }
            last = token.class;
            let shown = letters::shown(plain, style);
            // A font without the letters of mathematics shows the usual ones.
            let found = match self.token(&shown, level, shown != plain)? {
                Some(found) => found,
                None => self.token(plain, level, false)?.unwrap_or_default(),
            };
            let (line, lean) = found;
            let (start, ascent, descent) = (x, line.ascent, line.descent);
            node.ink.extend(line.ink.into_iter().map(|mut ink| {
                ink.x += x as f64;
                ink
            }));
            node.ascent = node.ascent.max(line.ascent);
            node.descent = node.descent.max(line.descent);
            node.lean = if token.letters && style != Some(MathStyle::Upright) {
                lean
            } else {
                0
            };
            x += line.width + node.lean;
            if x.unsigned_abs() > MAX_EMU {
                return Err(RenderError::ResourceLimit);
            }
            self.reserve(size_of::<Token>())?;
            node.tokens.push(Token {
                class: token.class,
                start,
                end: x,
                ascent,
                descent,
                ink: node.ink.len(),
            });
        }
        node.width = x;
        Ok(())
    }

    /// The glyphs of a text and the italic correction of the last one. Nothing when `exact` is set and
    /// a glyph is missing.
    fn token(
        &mut self,
        value: &str,
        level: usize,
        exact: bool,
    ) -> Result<Option<(GlyphLine, i64)>> {
        let style = &self.sheet.styles[level];
        let size = style.size_emu;
        let mut paragraph = Paragraph::new(MAX_EMU as i64, size);
        paragraph.compress = false;
        let text = self.fonts.layout(value, style, &[], &paragraph)?;
        if text.lines.len() > 1 {
            return Err(RenderError::ResourceLimit);
        }
        let missing = |line: &LineBox| {
            let mut glyphs = line.clusters.iter().flat_map(|cluster| &cluster.glyphs);
            glyphs.any(|glyph| glyph.id == 0)
        };
        if exact && text.lines.iter().any(missing) {
            return Ok(None);
        }
        for issue in text.issues {
            self.reserve(
                size_of_val(self.path.as_slice())
                    + size_of_val(&issue)
                    + issue.requested.as_ref().map_or(0, String::len),
            )?;
            self.issues.push((self.path.clone(), issue));
        }
        let Some(line) = text.lines.into_iter().next() else {
            return Ok(Some(Default::default()));
        };
        let mut lean = 0;
        if let Some(cluster) = line.clusters.last()
            && let Some(glyph) = cluster.glyphs.last()
        {
            let face = face(self.fonts, cluster)?;
            let value = face
                .tables()
                .math
                .and_then(|math| math.glyph_info)
                .and_then(|info| info.italic_corrections)
                .and_then(|table| table.get(GlyphId(glyph.id)));
            lean = value.map_or(0, |value| {
                i64::from(value.value) * size / i64::from(face.units_per_em())
            });
        }
        let line = glyph_line(self.fonts, value, line, false, &mut self.remaining)?;
        Ok(Some((line, lean.max(0))))
    }
}

#[derive(Default, Debug)]
pub(crate) struct GlyphLine {
    pub(crate) width: i64,
    pub(crate) ascent: i64,
    pub(crate) descent: i64,
    ink: Vec<Ink>,
}

impl GlyphLine {
    pub(crate) fn draw(&self, canvas: &mut Pixmap, paint: &Paint<'_>, origin: Transform) {
        for ink in &self.ink {
            ink.draw(canvas, paint, origin);
        }
    }
}

/// With `boxes`, a missing character takes the box of its font. The caller reports it.
pub(crate) fn glyph_line(
    fonts: &Fonts,
    value: &str,
    line: LineBox,
    boxes: bool,
    remaining: &mut usize,
) -> Result<GlyphLine> {
    let mut node = GlyphLine {
        width: line.advance,
        ..GlyphLine::default()
    };
    let mut left = 0;
    for cluster in &line.clusters {
        if cluster.glyphs.is_empty() {
            continue;
        }
        let face = face(fonts, cluster)?;
        let horizontal = cluster.x_size_emu as f64 / f64::from(face.units_per_em());
        let factor = cluster.size_emu as f64 / f64::from(face.units_per_em());
        let mut pen_x = cluster.start as f64;
        let mut pen_y = 0.;
        let space = value[cluster.bytes.clone()]
            .chars()
            .all(char::is_whitespace);
        for glyph in &cluster.glyphs {
            let x = pen_x + glyph.x_offset as f64;
            let y = -(pen_y + glyph.y_offset as f64);
            pen_x += glyph.x_advance as f64;
            pen_y += glyph.y_advance as f64;
            let path = match outline(&face, glyph.id) {
                Err(_) if boxes && glyph.id == 0 => match shape(&face, 0) {
                    Some(path) => path,
                    None => continue,
                },
                Err(_) if space && glyph.id != 0 => continue,
                result => result?,
            };
            *remaining = remaining
                .checked_sub(path_bytes(&path))
                .ok_or(RenderError::ResourceLimit)?;
            let b = path.bounds();
            left = left.min((x + f64::from(b.left()) * horizontal).floor() as i64);
            node.width = node
                .width
                .max((x + f64::from(b.right()) * horizontal).ceil() as i64);
            node.ascent = node
                .ascent
                .max((f64::from(b.bottom()) * factor - y).ceil() as i64);
            node.descent = node
                .descent
                .max((y - f64::from(b.top()) * factor).ceil() as i64);
            node.ink.push(Ink {
                path,
                glyph: Some((cluster.font, glyph.id)),
                x,
                y,
                sx: horizontal,
                sy: -factor,
            });
        }
    }
    if left < 0 {
        node.width -= left;
        for mark in &mut node.ink {
            mark.x -= left as f64;
        }
    }
    Ok(node)
}
