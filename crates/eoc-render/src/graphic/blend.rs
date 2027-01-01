//! How PowerPoint mixes the colors of a gradient, measured on pictures of 16.0.20625.
use std::borrow::Cow;

use eoc_model::ColorStop;

const STEPS: u32 = 64;

fn linear(v: u8) -> f64 {
    let v = f64::from(v) / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn encoded(v: f64) -> u8 {
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    };
    (v.clamp(0., 1.) * 255.).round() as u8
}

/// The normal distribution function, Abramowitz and Stegun 26.2.17, to within 1e-7.
fn normal(x: f64) -> f64 {
    if x < 0. {
        return 1. - normal(-x);
    }
    let t = 1. / (1. + 0.231_641_9 * x);
    let tail = [
        1.330_274_429,
        -1.821_255_978,
        1.781_477_937,
        -0.356_563_782,
        0.319_381_530,
    ]
    .iter()
    .fold(0., |sum, factor| (sum + factor) * t);
    1. - (-x * x / 2.).exp() / std::f64::consts::TAU.sqrt() * tail
}

/// Two colors, or three that end as they began, mix in linear light along a bell curve that is
/// cut at two standard deviations. All other gradients mix evenly between their stops.
/// The result is drawn evenly.
pub fn blended(stops: &[ColorStop]) -> Cow<'_, [ColorStop]> {
    let bell = match stops {
        [_, _] => true,
        [first, _, last] => first.rgba == last.rgba,
        _ => false,
    };
    if !bell {
        return Cow::Borrowed(stops);
    }
    let low = normal(-2.);
    let mut all = Vec::with_capacity(stops.len() * STEPS as usize);
    for pair in stops.windows(2) {
        let [from, to] = [pair[0], pair[1]];
        for step in 0..STEPS {
            let at = f64::from(step) / f64::from(STEPS);
            let share = (normal(4. * at - 2.) - low) / (1. - 2. * low);
            let mix = |a: f64, b: f64| a * (1. - share) + b * share;
            let mut rgba = [0; 4];
            for (i, value) in rgba.iter_mut().enumerate().take(3) {
                *value = encoded(mix(linear(from.rgba[i]), linear(to.rgba[i])));
            }
            rgba[3] = mix(f64::from(from.rgba[3]), f64::from(to.rgba[3])).round() as u8;
            let distance = f64::from(to.offset - from.offset);
            all.push(ColorStop {
                offset: from.offset + (distance * at).round() as u32,
                rgba,
            });
        }
    }
    all.extend(stops.last());
    Cow::Owned(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gradient_color;

    fn stops<const N: usize>(list: [(u32, [u8; 3]); N]) -> Vec<ColorStop> {
        list.map(|(offset, [r, g, b])| ColorStop {
            offset,
            rgba: [r, g, b, 255],
        })
        .into()
    }

    #[test]
    fn two_colors_follow_the_curve_of_powerpoint_and_three_mix_evenly() {
        // Read from PowerPoint's pictures: part of the way in thousandths, then the color.
        let blue_yellow = stops([(0, [0, 0, 255]), (100_000, [255, 255, 0])]);
        let measured: &[(u32, [u8; 3])] = &[
            (125, [63, 63, 250]),
            (250, [105, 105, 238]),
            (375, [147, 147, 217]),
            (500, [186, 186, 186]),
            (625, [217, 217, 147]),
            (750, [238, 238, 105]),
            (875, [250, 250, 63]),
        ];
        let drawn = blended(&blue_yellow);
        for &(at, color) in measured {
            let found = gradient_color(&drawn, f64::from(at) / 1000.).unwrap();
            for (a, b) in found.iter().zip(color) {
                assert!(a.abs_diff(b) <= 4, "{at} {found:?} {color:?}");
            }
        }
        let back = stops([(0, [0; 3]), (30_000, [255; 3]), (100_000, [0; 3])]);
        assert!(blended(&back).len() > 100);
        let three = stops([
            (0, [0, 0, 255]),
            (50_000, [255, 0, 0]),
            (100_000, [255, 255, 0]),
        ]);
        assert_eq!(*blended(&three), three);
        assert_eq!(drawn.first(), blue_yellow.first());
        assert_eq!(drawn.last(), blue_yellow.last());
    }
}
