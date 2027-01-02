use eoc_model::Fill;

const SAMPLES: u32 = 4;

/// The color of one pixel of a pattern. `at` maps a place in the pixel, from 0 to 1 along both
/// axes, to the surface that the pattern is fixed to. Partly covered dots mix, as in PowerPoint.
/// None for any other fill.
pub fn pattern_color(fill: &Fill, at: impl Fn([f64; 2]) -> [f64; 2]) -> Option<[u8; 4]> {
    let Fill::Pattern {
        rows,
        foreground,
        background,
        unit_emu,
    } = fill
    else {
        return None;
    };
    let mut inked = 0;
    for i in 0..SAMPLES * SAMPLES {
        let part = |n: u32| (f64::from(n) + 0.5) / f64::from(SAMPLES);
        let [col, row] = at([part(i % SAMPLES), part(i / SAMPLES)])
            .map(|v| ((v / *unit_emu as f64).floor() as i64).rem_euclid(8) as usize);
        inked += u32::from(rows[row] & (128 >> col) != 0);
    }
    let all = SAMPLES * SAMPLES;
    if inked == 0 {
        return Some(*background);
    }
    if inked == all {
        return Some(*foreground);
    }
    let weights = [
        inked * u32::from(foreground[3]),
        (all - inked) * u32::from(background[3]),
    ];
    let alpha = weights[0] + weights[1];
    let mut rgba = [0; 4];
    for (i, value) in rgba.iter_mut().enumerate().take(3) {
        let sum = weights[0] * u32::from(foreground[i]) + weights[1] * u32::from(background[i]);
        *value = (sum + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
    }
    rgba[3] = ((alpha + all / 2) / all) as u8;
    Some(rgba)
}
