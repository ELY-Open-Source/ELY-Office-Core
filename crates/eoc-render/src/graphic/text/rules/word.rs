//! Lines of Word 16.0.20625, measured in its PDF output. Neighbours with the same line share it: it lies
//! under the lowest text, and its place and thickness are the mean of theirs by width.
use eoc_model::{EMU_PER_PT, Format, Strike, Underline};
use eoc_text::{Cluster, Fonts, LayoutError};
use ttf_parser::{Face, Tag};

use super::{Result, Span, TextRule, bar, dashes, wave};

const PT: f64 = EMU_PER_PT as f64;
/// Lengths of ink and gap in points, for every type size.
const DOTS: &[f64] = &[1.44, 1.44];
const DASHES: &[f64] = &[3.96, 1.92];
const LONG: &[f64] = &[7.92, 3.96];
const DOT_DASH: &[f64] = &[3., 0.96, 0.96, 0.96];
const DOT_DOT_DASH: &[f64] = &[2.16, 0.72, 0.72, 0.72, 0.72, 0.72];
/// The two halves of a double line in a Latin font never come closer, in points.
const GAP: f64 = 0.96;
/// Width of a whole wave, and of its light and its heavy pen.
const WAVE: [f64; 3] = [2.4, 0.24, 0.96];

/// What a font says about its lines, in parts of the type size.
#[derive(Clone, Copy)]
struct Lines {
    east_asian: bool,
    /// Distance below the baseline and thickness.
    under: [f64; 2],
    /// Top above the baseline and thickness.
    strike: [f64; 2],
}

fn measure(fonts: &Fonts, cluster: &Cluster) -> Result<Lines> {
    let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
        .map_err(|_| LayoutError::InvalidFont)?;
    for axis in cluster.axes.iter() {
        face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
            .ok_or(LayoutError::InvalidStyle)?;
    }
    let units = f64::from(face.units_per_em());
    let scaled = |metrics: Option<ttf_parser::LineMetrics>, usual: [f64; 2]| {
        metrics.filter(|m| m.thickness > 0).map_or(usual, |m| {
            [m.position, m.thickness].map(|v| f64::from(v) / units)
        })
    };
    let east_asian = fonts.info(cluster.font)?.is_east_asian();
    let under = if east_asian {
        let descent = face
            .tables()
            .os2
            .map_or(face.descender(), |os2| os2.windows_descender());
        [0.7 * -f64::from(descent) / units, 0.05]
    } else {
        let [top, thick] = scaled(face.underline_metrics(), [-0.1, 0.05]);
        [-top, thick]
    };
    Ok(Lines {
        east_asian,
        under,
        strike: scaled(face.strikeout_metrics(), [0.26, 0.05]),
    })
}

/// The type size that lines follow. Small capitals have the lines of full ones.
fn size(cluster: &Cluster) -> f64 {
    if cluster.small {
        cluster.plain_size_emu as f64
    } else {
        cluster.size_emu as f64
    }
}

struct Under {
    span: Span,
    kind: Underline,
    /// Height of the lowest baseline.
    base: i64,
    /// Width, then distance and thickness weighted by it, of the text on that baseline.
    sums: [f64; 3],
    east_asian: bool,
}

impl Under {
    fn include(&mut self, cluster: &Cluster, face: &Lines) {
        self.span.to = (cluster.start + cluster.advance) as f64;
        if cluster.rise_emu > self.base {
            return;
        }
        if cluster.rise_emu < self.base {
            (self.base, self.sums, self.east_asian) = (cluster.rise_emu, [0.; 3], true);
        }
        let (width, size) = (cluster.advance as f64, size(cluster));
        let gap = if face.east_asian { PT / 2. } else { 0. };
        let add = [1., face.under[0] * size + gap, face.under[1] * size];
        for (sum, value) in self.sums.iter_mut().zip(add) {
            *sum += width * value;
        }
        self.east_asian &= face.east_asian;
    }

    fn draw(self, out: &mut Vec<TextRule>) {
        use Underline::*;
        let span = &self.span;
        let base = self.base as f64;
        let [far, thick] = [1, 2].map(|i| self.sums[i] / self.sums[0]);
        // Upper edge and height of each line, downwards from the baseline.
        let (double, heavy) = if self.east_asian {
            let double = [[far, thick], [far + 2. * thick, thick]];
            (double, [far, 2. * thick])
        } else {
            let half = thick / 2.;
            let gap = (far / 2.).max(GAP * PT);
            let low = far / 2. + half + gap;
            ([[far / 2., half], [low, half]], [far / 2., half + gap])
        };
        let whole = [span.from, span.to];
        let middle = |[top, height]: [f64; 2]| base - top - height / 2.;
        let solid = |line: [f64; 2]| bar(span, whole, middle(line), line[1]);
        let broken = |line: [f64; 2], lengths| dashes(span, middle(line), line[1], PT, lengths);
        let single = [far, thick];
        let waves = [
            heavy[0],
            heavy[1] * if self.east_asian { 11. / 15. } else { 2. / 3. },
        ];
        let curve = |line: [f64; 2], pen: f64| {
            // The pen is measured across the wave, which is steep in large type.
            let steep = (1. + (2. * line[1] / (WAVE[0] * PT)).powi(2)).sqrt();
            wave(
                span,
                middle(line),
                [WAVE[0] * PT, line[1], pen * PT * steep],
            )
        };
        match self.kind {
            None => {}
            // Word has no lines of its own for the two kinds of accounting.
            Single | Words | Accounting => out.push(solid(single)),
            Double | DoubleAccounting => out.extend(double.map(solid)),
            Heavy => out.push(solid(heavy)),
            Dotted => out.extend(broken(single, DOTS)),
            DottedHeavy => out.extend(broken(heavy, DOTS)),
            Dash => out.extend(broken(single, DASHES)),
            DashHeavy => out.extend(broken(heavy, DASHES)),
            DashLong => out.extend(broken(single, LONG)),
            DashLongHeavy => out.extend(broken(heavy, LONG)),
            DotDash => out.extend(broken(single, DOT_DASH)),
            DotDashHeavy => out.extend(broken(heavy, DOT_DASH)),
            DotDotDash => out.extend(broken(single, DOT_DOT_DASH)),
            DotDotDashHeavy => out.extend(broken(heavy, DOT_DOT_DASH)),
            Wavy => out.push(curve(waves, WAVE[1])),
            WavyHeavy => out.push(curve(waves, WAVE[2])),
            WavyDouble => {
                let [top, height] = waves;
                let part = height * 0.36;
                let low = [top + height - part, part];
                out.extend([[top, part], low].map(|line| curve(line, WAVE[1])));
            }
        }
    }
}

pub(super) fn rules<'f>(
    fonts: &Fonts,
    clusters: &[&Cluster],
    blank: &[bool],
    format: impl Fn(&Cluster) -> Option<&'f Format>,
    trailing_spaces: bool,
) -> Result<Vec<TextRule>> {
    // A tab has no glyph and keeps its line, a space at the end of the line does not.
    let hangs = |cluster: &Cluster, blank: bool| blank && !cluster.glyphs.is_empty();
    let end = clusters
        .iter()
        .zip(blank)
        .filter(|(cluster, blank)| trailing_spaces || !hangs(cluster, **blank))
        .map(|(cluster, _)| cluster.bytes.end)
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    let mut known: Option<(&Cluster, Lines)> = None;
    let mut under: Option<Under> = None;
    let mut struck: Option<(Span, Strike, [f64; 2])> = None;
    let flush = |struck: Option<(Span, Strike, [f64; 2])>, out: &mut Vec<TextRule>| {
        let Some((span, kind, [middle, thick])) = struck else {
            return;
        };
        let whole = [span.from, span.to];
        match kind {
            Strike::None => {}
            Strike::Single => out.push(bar(&span, whole, middle, thick)),
            Strike::Double => {
                out.extend([-thick, thick].map(|side| bar(&span, whole, middle + side, thick)));
            }
        }
    };
    for (&cluster, &blank) in clusters.iter().zip(blank) {
        let style = format(cluster).filter(|_| cluster.bytes.start < end);
        let kind = style.and_then(|f| f.underline).unwrap_or_default();
        let kind = match kind {
            Underline::Words if blank => Underline::None,
            kind => kind,
        };
        let strike = style.and_then(|f| f.strike).unwrap_or_default();
        if kind == Underline::None && strike == Strike::None {
            if let Some(line) = under.take() {
                line.draw(&mut out);
            }
            flush(struck.take(), &mut out);
            continue;
        }
        let face = match known {
            Some((same, face)) if same.font == cluster.font && same.axes == cluster.axes => face,
            _ => measure(fonts, cluster)?,
        };
        known = Some((cluster, face));
        let text = style.and_then(|f| f.color_rgb);
        let rgb = style.and_then(|f| f.underline_rgb).or(text);
        let from = cluster.start as f64;
        let follows = |span: &Span| (from - span.to).abs() <= 2.;
        let span = |rgb| Span {
            from,
            to: from,
            rgb,
        };
        // Lowered text has a line of its own. Raised text shares that of its neighbours.
        let joins = under.as_ref().is_some_and(|line| {
            line.kind == kind
                && line.span.rgb == rgb
                && follows(&line.span)
                && line.base.min(0) == cluster.rise_emu.min(0)
        });
        if !joins {
            if let Some(line) = under.take() {
                line.draw(&mut out);
            }
            under = (kind != Underline::None).then(|| Under {
                span: span(rgb),
                kind,
                base: cluster.rise_emu,
                sums: [0.; 3],
                east_asian: true,
            });
        }
        if let Some(line) = &mut under {
            line.include(cluster, &face);
        }
        let size = size(cluster);
        let [top, thick] = face.strike.map(|v| v * size);
        let place = [cluster.rise_emu as f64 + top - thick / 2., thick];
        let joins = struck.as_ref().is_some_and(|(span, kind, at)| {
            *kind == strike && span.rgb == text && follows(span) && *at == place
        });
        if !joins {
            flush(struck.take(), &mut out);
            struck = (strike != Strike::None).then(|| (span(text), strike, place));
        }
        if let Some((span, ..)) = &mut struck {
            span.to = (cluster.start + cluster.advance) as f64;
        }
    }
    if let Some(line) = under {
        line.draw(&mut out);
    }
    flush(struck, &mut out);
    Ok(out)
}
