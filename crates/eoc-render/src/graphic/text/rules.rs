//! Underlines, strikes and signs of emphasis, in one place for screens, pictures and PDF.
mod signs;
mod word;

use eoc_model::{Emphasis, Format, Strike, TextFormat, Underline};
use eoc_text::{Cluster, Fonts, LayoutError, LineBox};
use ttf_parser::{Face, Tag};

use super::Result;

/// The East Asian text of a document, which decides about the sign and the side of emphasis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AsianText {
    #[default]
    Chinese,
    Traditional,
    Japanese,
    Korean,
}

impl AsianText {
    pub fn of(language: Option<&str>) -> Self {
        let tag = language.unwrap_or_default().to_ascii_lowercase();
        let mut parts = tag.split('-');
        match parts.next() {
            Some("ja") => Self::Japanese,
            Some("ko") => Self::Korean,
            Some("zh") if parts.any(|part| matches!(part, "tw" | "hk" | "mo" | "hant")) => {
                Self::Traditional
            }
            _ => Self::Chinese,
        }
    }

    /// Whether a line leaves the room for its signs above the letters.
    pub fn marks_above(self) -> bool {
        self != Self::Chinese
    }
}

/// How an application draws the lines of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineRules {
    /// Word 16.0.20625.
    Word {
        /// Spaces that end a line carry its underline.
        trailing_spaces: bool,
        asian: AsianText,
    },
    /// PowerPoint 16.0.20625.
    Slide,
    /// Excel 16.0.20625. The underline of raised or lowered text keeps the size and place of plain
    /// text, the strike position of the font is the middle of the line, and two lines share the
    /// space below the baseline, from the metrics of Windows.
    Sheet {
        /// Where an accounting underline runs, in EMU from the start of the line. An empty space
        /// has none. Without a space the line runs under the text.
        cell: Option<[i64; 2]>,
    },
}

impl Default for LineRules {
    fn default() -> Self {
        Self::Word {
            trailing_spaces: false,
            asian: AsianText::Chinese,
        }
    }
}

impl LineRules {
    pub const SLIDE: Self = Self::Slide;
    pub const SHEET: Self = Self::Sheet { cell: None };
}

/// A filled piece of an underline, a strike or a sign of emphasis.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRule {
    /// Corners in EMU, from the start of the line to the right and from its baseline up.
    pub corners: Vec<[f64; 2]>,
    /// The color of the text, when its format states one.
    pub rgb: Option<[u8; 3]>,
}

#[derive(Clone, Copy)]
struct Span {
    from: f64,
    to: f64,
    rgb: Option<[u8; 3]>,
}

fn bar(span: &Span, [from, to]: [f64; 2], middle: f64, thickness: f64) -> TextRule {
    let (top, bottom) = (middle + thickness / 2., middle - thickness / 2.);
    TextRule {
        corners: vec![[from, top], [to, top], [to, bottom], [from, bottom]],
        rgb: span.rgb,
    }
}

/// Alternating lengths of ink and gap.
fn dashes(span: &Span, middle: f64, thickness: f64, unit: f64, lengths: &[f64]) -> Vec<TextRule> {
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

fn wave(span: &Span, middle: f64, [period, height, thickness]: [f64; 3]) -> TextRule {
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

/// The upper edges of two lines below the baseline and their thickness, as Excel 16.0.20625 places
/// them. The second line stands above the first one of the font where there is room, otherwise below
/// it, or both share the descent. See tests/excel/look/underlines.tsv.
fn pair(top: f64, thick: f64, descent: f64) -> [f64; 3] {
    if top >= 3. * thick {
        [(top - thick) / 2., top, thick]
    } else if top + 3. * thick <= descent {
        [top, top + 2. * thick, thick]
    } else {
        [descent / 8., descent * 5. / 8., descent / 4.]
    }
}

fn underline(
    span: &Span,
    kind: Underline,
    [top, thick]: [f64; 2],
    descent: f64,
    fitted: bool,
) -> Vec<TextRule> {
    use Underline::*;
    let whole = [span.from, span.to];
    let below = |upper: f64, thick: f64| bar(span, whole, -upper - thick / 2., thick);
    let [first, second, half] = pair(-top, thick, descent);
    // Excel draws a single line where the upper one of two would be when the font has it that low.
    let top = if fitted && -top >= 3. * thick {
        -first
    } else {
        top
    };
    let single = (top - thick / 2., thick);
    let heavy = (top + thick / 4., thick * 1.5);
    let broken =
        |(middle, thickness), lengths: &[f64]| dashes(span, middle, thickness, thick, lengths);
    match kind {
        None => Vec::new(),
        Single | Words => vec![bar(span, whole, single.0, single.1)],
        Double if fitted => vec![below(first, half), below(second, half)],
        Accounting => vec![below(descent, thick)],
        DoubleAccounting => [descent, descent + second - first]
            .map(|upper| below(upper, half))
            .into(),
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

/// Distance and thickness in parts of the type size: underline top, then strike position. The last
/// part is the descent of Windows.
fn measures(fonts: &Fonts, cluster: &Cluster) -> Result<([[f64; 2]; 2], f64)> {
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
    let descent = face
        .tables()
        .os2
        .map_or(face.descender(), |os2| os2.windows_descender());
    Ok((
        [
            scaled(face.underline_metrics(), [-0.1, 0.05]),
            scaled(face.strikeout_metrics(), [0.26, 0.05]),
        ],
        f64::from(descent).abs() / units,
    ))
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
            || format.emphasis.unwrap_or_default() != Emphasis::None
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
    let (sheet, cell) = match rules {
        LineRules::Word {
            trailing_spaces,
            asian,
        } => {
            let mut all = signs::rules(&clusters, &blank, format, asian);
            all.extend(word::rules(
                fonts,
                &clusters,
                &blank,
                format,
                trailing_spaces,
            )?);
            return Ok(all);
        }
        LineRules::Slide => (false, None),
        LineRules::Sheet { cell } => (true, cell),
    };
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
        let mut open: Option<(Span, &Cluster, (Underline, Strike))> = None;
        let mut spans = Vec::new();
        for cluster in &clusters {
            let style = format(cluster);
            let under = style.and_then(|f| f.underline).unwrap_or_default();
            let strike = style.and_then(|f| f.strike).unwrap_or_default();
            let kind = if struck {
                (Underline::None, strike)
            } else {
                (under, Strike::None)
            };
            let rgb = style.and_then(|f| f.color_rgb);
            let (from, to) = (
                cluster.start as f64,
                (cluster.start + cluster.advance) as f64,
            );
            if let Some((span, first, known)) = &mut open
                && *known == kind
                && span.rgb == rgb
                && (from - span.to).abs() <= 2.
                && first.plain_size_emu == cluster.plain_size_emu
                && first.rise_emu == cluster.rise_emu
                && (!struck || first.font == cluster.font)
            {
                span.to = to;
                continue;
            }
            spans.extend(open.take());
            if kind != Default::default() {
                open = Some((Span { from, to, rgb }, *cluster, kind));
            }
        }
        spans.extend(open);
        let mut spanned = false;
        for (span, first, (under, strike)) in spans {
            let ([line_top, strike_at], descent) = measures(fonts, first)?;
            let raised = if first.small {
                first.size_emu as f64 * 1.25
            } else {
                first.size_emu as f64
            };
            if under != Underline::None {
                let (size, rise) = if sheet {
                    (first.plain_size_emu as f64, 0.)
                } else {
                    (raised, first.rise_emu as f64)
                };
                let accounting =
                    matches!(under, Underline::Accounting | Underline::DoubleAccounting);
                let space = cell.filter(|_| accounting);
                let whole = Span {
                    from: space.map_or(span.from, |[from, _]| from as f64),
                    to: space.map_or(span.to, |[_, to]| to as f64),
                    ..span
                };
                // The first text with the line stands for the whole cell.
                if whole.from < whole.to && !(space.is_some() && spanned) {
                    let [top, thick] = line_top.map(|v| v * size);
                    let line = [rise + top, thick];
                    let descent = descent * size - rise;
                    result.extend(underline(&whole, under, line, descent, sheet));
                }
                spanned |= space.is_some();
            }
            let [at, thick] = strike_at.map(|v| v * raised);
            let middle = first.rise_emu as f64 + at - if sheet { 0. } else { thick / 2. };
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines that Excel 16.0.20625 printed with nine fonts in eight sizes, in 1/600 inch.
    const PRINTED: &str = include_str!("../../../../../tests/excel/look/underlines.tsv");

    #[test]
    fn worksheet_underlines_lie_where_excel_prints_them() {
        let (mut edges, mut near) = (0, 0);
        for row in PRINTED.lines().skip(1) {
            let fields: Vec<_> = row.split('\t').collect();
            let number = |i: usize| fields[i].parse::<f64>().unwrap();
            let em = number(1) * 600. / 72.;
            let [top, thick, descent] = [2, 3, 4].map(|i| number(i) / 1000. * em);
            let kind = match fields[5] {
                "single" => Underline::Single,
                "double" => Underline::Double,
                "singleAccounting" => Underline::Accounting,
                _ => Underline::DoubleAccounting,
            };
            let span = Span {
                from: 0.,
                to: 1.,
                rgb: None,
            };
            let drawn = underline(&span, kind, [-top, thick], descent, true);
            assert_eq!(drawn.len(), fields.len() - 6, "{row}");
            for (rule, printed) in drawn.iter().zip(&fields[6..]) {
                let (from, to) = printed.split_once('-').unwrap();
                let ends = [from, to].map(|end| end.parse::<f64>().unwrap());
                for (corner, end) in [(0, ends[0]), (2, ends[1])] {
                    edges += 1;
                    near += usize::from((-rule.corners[corner][1] - end).abs() <= 3.5);
                }
            }
        }
        // Excel rounds the metrics to pixels first, which decides close cases in another way.
        assert_eq!(edges, 2 * 432);
        assert!(near * 100 >= edges * 93, "{near} of {edges}");
    }
}
