//! Underlines and strikes, in one place for screens, pictures and PDF.
use eoc_model::{Format, Strike, TextFormat, Underline};
use eoc_text::{Cluster, Fonts, LayoutError, LineBox};
use ttf_parser::{Face, Tag};

use super::Result;

/// How an application draws the lines of its text. The default is that of Word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineRules {
    /// `Underline::Words` runs under blanks too.
    pub blanks: bool,
    /// The underline of raised or lowered text keeps the size and place of plain text.
    pub plain_underline: bool,
    /// The strike position of the font is the middle of the line, not its upper edge.
    pub centred_strike: bool,
}

impl LineRules {
    /// PowerPoint 16.0.20625.
    pub const SLIDE: Self = Self {
        blanks: true,
        plain_underline: false,
        centred_strike: false,
    };
    /// Excel 16.0.20625.
    pub const SHEET: Self = Self {
        blanks: true,
        plain_underline: true,
        centred_strike: true,
    };
}

/// A filled piece of an underline or strike.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRule {
    /// Corners in EMU, from the start of the line to the right and from its baseline up.
    pub corners: Vec<[f64; 2]>,
    /// The color of the text, when its format states one.
    pub rgb: Option<[u8; 3]>,
}

struct Span<'a> {
    from: f64,
    to: f64,
    first: &'a Cluster,
    rgb: Option<[u8; 3]>,
}

fn bar(span: &Span<'_>, [from, to]: [f64; 2], middle: f64, thickness: f64) -> TextRule {
    let (top, bottom) = (middle + thickness / 2., middle - thickness / 2.);
    TextRule {
        corners: vec![[from, top], [to, top], [to, bottom], [from, bottom]],
        rgb: span.rgb,
    }
}

/// Alternating lengths of ink and gap.
fn dashes(
    span: &Span<'_>,
    middle: f64,
    thickness: f64,
    unit: f64,
    lengths: &[f64],
) -> Vec<TextRule> {
    let mut result = Vec::new();
    let mut at = span.from;
    for (index, length) in lengths.iter().cycle().enumerate() {
        let end = at + length * unit;
        if at >= span.to || end <= at {
            break;
        }
        if index % 2 == 0 {
            result.push(bar(span, [at, end.min(span.to)], middle, thickness));
        }
        at = end;
    }
    result
}

fn wave(span: &Span<'_>, middle: f64, [period, height, thickness]: [f64; 3]) -> TextRule {
    let mut crest = Vec::new();
    let (mut at, mut up) = (span.from, false);
    loop {
        crest.push([at, middle + if up { height } else { -height } / 2.]);
        let next = at + period / 2.;
        if at >= span.to || next <= at {
            break;
        }
        (at, up) = (next, !up);
    }
    let edge = |side: f64| move |&[x, y]: &[f64; 2]| [x, y + side * thickness / 2.];
    let mut corners: Vec<_> = crest.iter().map(edge(1.)).collect();
    corners.extend(crest.iter().rev().map(edge(-1.)));
    TextRule {
        corners,
        rgb: span.rgb,
    }
}

fn underline(span: &Span<'_>, kind: Underline, top: f64, thick: f64) -> Vec<TextRule> {
    use Underline::*;
    let whole = [span.from, span.to];
    let single = (top - thick / 2., thick);
    let heavy = (top + thick / 4., thick * 1.5);
    let broken =
        |(middle, thickness), lengths: &[f64]| dashes(span, middle, thickness, thick, lengths);
    match kind {
        None => Vec::new(),
        Single | Words => vec![bar(span, whole, single.0, single.1)],
        Double => [-0.75, 0.75]
            .map(|side| bar(span, whole, top + side * thick, thick / 2.))
            .into(),
        Heavy => vec![bar(span, whole, heavy.0, heavy.1)],
        Dotted => broken(single, &[1., 1.]),
        DottedHeavy => broken(heavy, &[1., 1.]),
        Dash => broken(single, &[3., 2.]),
        DashHeavy => broken(heavy, &[3., 2.]),
        DashLong => broken(single, &[7., 4.]),
        DashLongHeavy => broken(heavy, &[7., 4.]),
        DotDash => broken(single, &[3., 2., 1., 2.]),
        DotDashHeavy => broken(heavy, &[3., 2., 1., 2.]),
        DotDotDash => broken(single, &[3., 2., 1., 2., 1., 2.]),
        DotDotDashHeavy => broken(heavy, &[3., 2., 1., 2., 1., 2.]),
        Wavy => vec![wave(span, single.0, [3.7, 1.2, 0.3].map(|v| v * thick))],
        WavyHeavy => vec![wave(span, single.0, [3., 1.2, 0.6].map(|v| v * thick))],
        WavyDouble => [-0.4, 0.4]
            .map(|side| {
                wave(
                    span,
                    single.0 + side * thick,
                    [1.5, 0.4, 0.2].map(|v| v * thick),
                )
            })
            .into(),
    }
}

/// Distance and thickness in parts of the type size: underline top, then strike position.
fn measures(fonts: &Fonts, cluster: &Cluster) -> Result<[[f64; 2]; 2]> {
    let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
        .map_err(|_| LayoutError::InvalidFont)?;
    for axis in cluster.axes.iter() {
        face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
            .ok_or(LayoutError::InvalidStyle)?;
    }
    let units = f64::from(face.units_per_em());
    let scaled = |metrics: Option<ttf_parser::LineMetrics>, usual: [f64; 2]| {
        metrics.filter(|m| m.thickness > 0).map_or(usual, |m| {
            [
                f64::from(m.position) / units,
                f64::from(m.thickness) / units,
            ]
        })
    };
    Ok([
        scaled(face.underline_metrics(), [-0.1, 0.05]),
        scaled(face.strikeout_metrics(), [0.26, 0.05]),
    ])
}

/// The lines under and through one shaped line. Sorted runs index the shaped text.
pub fn text_rules(
    fonts: &Fonts,
    line: &LineBox,
    formats: &[TextFormat],
    rules: LineRules,
) -> Result<Vec<TextRule>> {
    let lined = |format: &Format| {
        format.underline.unwrap_or_default() != Underline::None
            || format.strike.unwrap_or_default() != Strike::None
    };
    if !formats.iter().any(|run| lined(&run.format)) {
        return Ok(Vec::new());
    }
    let format = |cluster: &Cluster| {
        let index = formats.partition_point(|run| run.bytes.end <= cluster.bytes.start);
        formats
            .get(index)
            .filter(|run| run.bytes.contains(&cluster.bytes.start))
            .map(|run| &run.format)
    };
    let mut clusters: Vec<&Cluster> = line
        .clusters
        .iter()
        .filter(|cluster| cluster.advance > 0 && !cluster.graphemes.is_empty())
        .collect();
    clusters.sort_by_key(|cluster| cluster.start);
    let mut blank = Vec::with_capacity(clusters.len());
    for cluster in &clusters {
        let face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
            .map_err(|_| LayoutError::InvalidFont)?;
        let inked = |id| face.glyph_bounding_box(ttf_parser::GlyphId(id)).is_some();
        blank.push(!cluster.glyphs.iter().any(|glyph| inked(glyph.id)));
    }
    // Blanks at the end of a wrapped line hang past the text and carry no line.
    if formats
        .last()
        .is_some_and(|run| run.bytes.end > line.bytes.end)
    {
        let shown = blank
            .iter()
            .rposition(|blank| !blank)
            .map_or(0, |at| at + 1);
        clusters.truncate(shown);
    }
    let mut result = Vec::new();
    for struck in [false, true] {
        let mut open: Option<(Span<'_>, (Underline, Strike))> = None;
        let mut spans = Vec::new();
        for (cluster, blank) in clusters.iter().zip(&blank) {
            let style = format(cluster);
            let under = style.and_then(|f| f.underline).unwrap_or_default();
            let strike = style.and_then(|f| f.strike).unwrap_or_default();
            let kind = if struck {
                (Underline::None, strike)
            } else if under == Underline::Words && *blank && !rules.blanks {
                Default::default()
            } else {
                (under, Strike::None)
            };
            let rgb = style.and_then(|f| f.color_rgb);
            let (from, to) = (
                cluster.start as f64,
                (cluster.start + cluster.advance) as f64,
            );
            if let Some((span, known)) = &mut open
                && *known == kind
                && span.rgb == rgb
                && (from - span.to).abs() <= 2.
                && span.first.plain_size_emu == cluster.plain_size_emu
                && span.first.rise_emu == cluster.rise_emu
                && (!struck || span.first.font == cluster.font)
            {
                span.to = to;
                continue;
            }
            spans.extend(open.take());
            if kind != Default::default() {
                let first = *cluster;
                open = Some((
                    Span {
                        from,
                        to,
                        first,
                        rgb,
                    },
                    kind,
                ));
            }
        }
        spans.extend(open);
        for (span, (under, strike)) in spans {
            let [line_top, strike_at] = measures(fonts, span.first)?;
            let first = span.first;
            let raised = if first.small {
                first.size_emu as f64 * 1.25
            } else {
                first.size_emu as f64
            };
            if under != Underline::None {
                let (size, rise) = if rules.plain_underline {
                    (first.plain_size_emu as f64, 0.)
                } else {
                    (raised, first.rise_emu as f64)
                };
                let [top, thick] = line_top.map(|v| v * size);
                result.extend(underline(&span, under, rise + top, thick));
            }
            let [at, thick] = strike_at.map(|v| v * raised);
            let middle =
                first.rise_emu as f64 + at - if rules.centred_strike { 0. } else { thick / 2. };
            let whole = [span.from, span.to];
            match strike {
                Strike::None => {}
                Strike::Single => result.push(bar(&span, whole, middle, thick)),
                Strike::Double => result
                    .extend([-thick, thick].map(|side| bar(&span, whole, middle + side, thick))),
            }
        }
    }
    Ok(result)
}
