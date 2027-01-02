//! Signs of emphasis as Word 16.0.20625 prints them. They are signs of its own fonts there, whatever font the
//! text has. Here they are drawn as shapes, so that they look the same without those fonts.
use eoc_model::{Emphasis, Format};
use eoc_text::Cluster;

use super::{AsianText, TextRule};

/// A round sign: its distance from the middle of the letter, the height of its centre above the baseline and
/// its radius, in parts of the type size.
type Round = [f64; 3];
/// SimSun, U+FF0E.
const BELOW: Round = [0., -0.308, 0.065];
/// MingLiU, U+2027.
const TRADITIONAL: Round = [-0.001, 0.904, 0.1];
/// Yu Gothic, U+FF0E.
const JAPANESE: Round = [-0.052, 1.27, 0.063];
/// Malgun Gothic, U+02D9.
const KOREAN: Round = [0., 1.04, 0.048];
/// Malgun Gothic, U+02DA, and the radius of its open middle.
const RING: (Round, f64) = ([-0.004, 1.066, 0.1], 0.057);
/// Yu Gothic, U+3001. Word puts it above the letters in every language.
const COMMA: [[f64; 2]; 10] = [
    [-0.118, 1.407],
    [-0.091, 1.435],
    [-0.081, 1.441],
    [-0.069, 1.436],
    [0.03, 1.353],
    [0.124, 1.249],
    [0.12, 1.235],
    [0.083, 1.205],
    [0.07, 1.213],
    [-0.02, 1.32],
];
const CORNERS: usize = 24;

fn circle([aside, height, radius]: Round) -> impl Iterator<Item = [f64; 2]> {
    (0..=CORNERS).map(move |corner| {
        let turn = std::f64::consts::TAU * corner as f64 / CORNERS as f64;
        [aside + radius * turn.cos(), height + radius * turn.sin()]
    })
}

fn sign(emphasis: Emphasis, asian: AsianText) -> Vec<[f64; 2]> {
    match (emphasis, asian) {
        (Emphasis::None, _) => Vec::new(),
        (Emphasis::UnderDot, _) | (Emphasis::Dot, AsianText::Chinese) => circle(BELOW).collect(),
        (Emphasis::Dot, AsianText::Traditional) => circle(TRADITIONAL).collect(),
        (Emphasis::Dot, AsianText::Japanese) => circle(JAPANESE).collect(),
        (Emphasis::Dot, AsianText::Korean) => circle(KOREAN).collect(),
        (Emphasis::Comma, _) => COMMA.into(),
        (Emphasis::Circle, _) => {
            let ([aside, height, _], open) = RING;
            // One outline: round the outside, then back round the open middle.
            let mut corners: Vec<_> = circle(RING.0).collect();
            let mut inside: Vec<_> = circle([aside, height, open]).collect();
            inside.reverse();
            corners.extend(inside);
            corners
        }
    }
}

pub(super) fn rules<'f>(
    clusters: &[&Cluster],
    blank: &[bool],
    format: impl Fn(&Cluster) -> Option<&'f Format>,
    asian: AsianText,
) -> Vec<TextRule> {
    let mut result = Vec::new();
    for (&cluster, &blank) in clusters.iter().zip(blank) {
        let Some(format) = format(cluster).filter(|_| !blank) else {
            continue;
        };
        let mut corners = sign(format.emphasis.unwrap_or_default(), asian);
        if corners.is_empty() {
            continue;
        }
        let middle = cluster.start as f64 + cluster.advance as f64 / 2.;
        let (wide, high) = (cluster.x_size_emu as f64, cluster.size_emu as f64);
        for [x, y] in &mut corners {
            *x = middle + *x * wide;
            *y = cluster.rise_emu as f64 + *y * high;
        }
        result.push(TextRule {
            corners,
            rgb: format.color_rgb,
        });
    }
    result
}
