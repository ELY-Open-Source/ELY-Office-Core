//! Bessel functions of whole order, by the published approximations that Excel's digits show.
use super::{Scalar, invalid};

/// 2/pi and two phases, with the nine digits that Excel uses.
const TWO_OVER_PI: f64 = 636_619_772.0 / 1e9;
const PHASE: [f64; 2] = [785_398_164.0 / 1e9, 2_356_194_491.0 / 1e9];
/// How far beyond the order a downward recurrence starts.
const EXTRA: f64 = 40.0;
const LARGE: f64 = 1e10;

/// A polynomial from its constant term up.
fn polynomial(x: f64, terms: &[f64]) -> f64 {
    terms.iter().rev().fold(0.0, |sum, term| sum * x + term)
}

/// The amplitude and phase polynomials of order 0 or 1 above 8.
fn wave(x: f64, order: usize, second: bool) -> f64 {
    // Excel's first table differs between the two kinds: two digits are swapped in order 0, and one
    // term stands twice in order 1.
    const P0: [f64; 5] = [
        1.0,
        -0.1098628267e-2,
        0.2734510407e-4,
        -0.2073370639e-5,
        0.2093887211e-6,
    ];
    const P0_SECOND: [f64; 5] = [1.0, -0.1098628627e-2, P0[2], P0[3], P0[4]];
    const Q0: [f64; 5] = [
        -0.1562499995e-1,
        0.1430488765e-3,
        -0.6911147651e-5,
        0.7621095161e-6,
        -0.934945152e-7,
    ];
    const P1: [f64; 6] = [
        1.0,
        0.183105e-2,
        -0.3516396496e-4,
        -0.3516396496e-4,
        0.2457520174e-5,
        -0.240337019e-6,
    ];
    const P1_SECOND: [f64; 5] = [1.0, P1[1], P1[2], P1[4], P1[5]];
    const Q1: [f64; 5] = [
        0.04687499995,
        -0.2002690873e-3,
        0.8449199096e-5,
        -0.88228987e-6,
        0.105787412e-6,
    ];
    let z = 8.0 / x;
    let y = z * z;
    let (p, q): (&[f64], &[f64]) = match (order, second) {
        (0, false) => (&P0, &Q0),
        (0, true) => (&P0_SECOND, &Q0),
        (_, false) => (&P1, &Q1),
        (_, true) => (&P1_SECOND, &Q1),
    };
    let (p, q) = (polynomial(y, p), z * polynomial(y, q));
    let angle = x - PHASE[order];
    let (sin, cos) = (libm::sin(angle), libm::cos(angle));
    let wave = if second {
        sin * p + cos * q
    } else {
        cos * p - sin * q
    };
    (TWO_OVER_PI / x).sqrt() * wave
}

fn first_kind(x: f64, order: usize) -> f64 {
    const P0: [f64; 6] = [
        57568490574.0,
        -13362590354.0,
        651619640.7,
        -11214424.18,
        77392.33017,
        -184.9052456,
    ];
    const Q0: [f64; 6] = [
        57568490411.0,
        1029532985.0,
        9494680.718,
        59272.64853,
        267.8532712,
        1.0,
    ];
    const P1: [f64; 6] = [
        72362614232.0,
        -7895059235.0,
        242396853.1,
        -2972611.439,
        15704.48260,
        -30.16036606,
    ];
    const Q1: [f64; 6] = [
        144725228442.0,
        2300535178.0,
        18583304.74,
        99447.43394,
        376.9991397,
        1.0,
    ];
    let y = x * x;
    match order {
        0 if x < 8.0 => polynomial(y, &P0) / polynomial(y, &Q0),
        1 if x < 8.0 => x * polynomial(y, &P1) / polynomial(y, &Q1),
        _ => wave(x, order, false),
    }
}

fn second_kind(x: f64, order: usize) -> f64 {
    const P0: [f64; 6] = [
        -2957821389.0,
        7062834065.0,
        -512359803.6,
        10879881.29,
        -86327.92757,
        228.4622733,
    ];
    const Q0: [f64; 6] = [
        40076544269.0,
        745249964.8,
        7189466.438,
        47447.26470,
        226.1030244,
        1.0,
    ];
    const P1: [f64; 6] = [
        -0.4900604943e13,
        0.1275274390e13,
        -0.5153438139e11,
        0.7349264551e9,
        -0.4237922726e7,
        0.8511937935e4,
    ];
    const Q1: [f64; 7] = [
        0.2499580570e14,
        0.4244419664e12,
        0.3733650367e10,
        0.2245904002e8,
        0.1020426050e6,
        0.3549632885e3,
        1.0,
    ];
    let y = x * x;
    let regular = |order| first_kind(x, order) * libm::log(x);
    match order {
        0 if x < 8.0 => polynomial(y, &P0) / polynomial(y, &Q0) + TWO_OVER_PI * regular(0),
        1 if x < 8.0 => {
            let ratio = x * polynomial(y, &P1) / polynomial(y, &Q1);
            ratio + TWO_OVER_PI * (regular(1) - 1.0 / x)
        }
        _ => wave(x, order, true),
    }
}

fn modified_first(x: f64, order: usize) -> f64 {
    const SMALL: [[f64; 7]; 2] = [
        [
            1.0,
            3.5156229,
            3.0899424,
            1.2067492,
            0.2659732,
            0.360768e-1,
            0.45813e-2,
        ],
        [
            0.5,
            0.87890594,
            0.51498869,
            0.15084934,
            0.2658733e-1,
            0.301532e-2,
            0.32411e-3,
        ],
    ];
    const WIDE: [[f64; 9]; 2] = [
        [
            0.39894228,
            0.1328592e-1,
            0.225319e-2,
            -0.157565e-2,
            0.916281e-2,
            -0.2057706e-1,
            0.2635537e-1,
            -0.1647633e-1,
            0.392377e-2,
        ],
        [
            0.39894228,
            -0.3988024e-1,
            -0.362018e-2,
            0.163801e-2,
            -0.1031555e-1,
            0.2282967e-1,
            -0.2895312e-1,
            0.1787654e-1,
            -0.420059e-2,
        ],
    ];
    if x < 3.75 {
        let value = polynomial((x / 3.75).powi(2), &SMALL[order]);
        return if order == 0 { value } else { x * value };
    }
    libm::exp(x) / x.sqrt() * polynomial(3.75 / x, &WIDE[order])
}

fn modified_second(x: f64, order: usize) -> f64 {
    const SMALL: [[f64; 7]; 2] = [
        [
            -57_721_566.0 / 1e8,
            0.42278420,
            0.23069756,
            0.3488590e-1,
            0.262698e-2,
            0.10750e-3,
            0.74e-5,
        ],
        [
            1.0,
            0.15443144,
            -0.67278579,
            -0.18156897,
            -0.1919402e-1,
            -0.110404e-2,
            -0.4686e-4,
        ],
    ];
    const WIDE: [[f64; 7]; 2] = [
        [
            1.25331414,
            -0.7832358e-1,
            0.2189568e-1,
            -0.1062446e-1,
            0.587872e-2,
            -0.251540e-2,
            0.53208e-3,
        ],
        [
            1.25331414,
            0.23498619,
            -0.3655620e-1,
            0.1504268e-1,
            -0.780353e-2,
            0.325614e-2,
            -0.68245e-3,
        ],
    ];
    if x > 2.0 {
        return libm::exp(-x) / x.sqrt() * polynomial(2.0 / x, &WIDE[order]);
    }
    let value = polynomial(x * x / 4.0, &SMALL[order]);
    let log = libm::log(x / 2.0) * modified_first(x, order);
    if order == 0 {
        value - log
    } else {
        log + value / x
    }
}

/// Orders above 1 from the two before them: the next one is `sign * before + 2 * n / x * last`.
fn upward(x: f64, order: u64, start: [f64; 2], sign: f64) -> f64 {
    let [mut before, mut last] = start;
    for n in 1..order {
        let next = sign * before + n as f64 * (2.0 / x) * last;
        (before, last) = (last, next);
    }
    last
}

/// Where an upward recurrence loses its digits, start from nothing far above and scale the result.
fn downward(x: f64, order: u64, sign: f64) -> (f64, f64, f64) {
    let ahead = (order as f64 + (EXTRA * order as f64).sqrt()) as u64;
    let top = if sign < 0.0 { ahead / 2 * 2 } else { ahead * 2 };
    let (mut above, mut now, mut found, mut even) = (0.0, 1.0, 0.0, 0.0);
    for n in (1..=top).rev() {
        let below = sign * above + n as f64 * (2.0 / x) * now;
        (above, now) = (now, below);
        if now.abs() > LARGE {
            for value in [&mut above, &mut now, &mut found, &mut even] {
                *value /= LARGE;
            }
        }
        if n % 2 == 1 {
            even += now;
        }
        if n == order {
            found = above;
        }
    }
    (found, now, 2.0 * even - now)
}

pub(super) fn bessel(name: &str, x: f64, order: f64) -> Scalar<f64> {
    let order = order.trunc();
    let singular = matches!(name, "BESSELK" | "BESSELY");
    if order < 0.0 || singular && x <= 0.0 {
        return Err(invalid());
    }
    let (size, order) = (x.abs(), order as u64);
    let kind = match name {
        "BESSELI" => modified_first,
        "BESSELJ" => first_kind,
        "BESSELK" => modified_second,
        _ => second_kind,
    };
    let value = match name {
        _ if order < 2 => kind(size, order as usize),
        "BESSELK" => upward(size, order, [kind(size, 0), kind(size, 1)], 1.0),
        "BESSELY" => upward(size, order, [kind(size, 0), kind(size, 1)], -1.0),
        _ if x == 0.0 => 0.0,
        "BESSELJ" if size > order as f64 => {
            upward(size, order, [kind(size, 0), kind(size, 1)], -1.0)
        }
        "BESSELJ" => {
            let (found, _, sum) = downward(size, order, -1.0);
            found / sum
        }
        _ => {
            let (found, zeroth, _) = downward(size, order, 1.0);
            found * (kind(size, 0) / zeroth)
        }
    };
    Ok(if x < 0.0 && order % 2 == 1 {
        -value
    } else {
        value
    })
}
