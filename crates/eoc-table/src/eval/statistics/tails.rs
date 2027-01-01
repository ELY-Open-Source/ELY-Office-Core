//! Areas under distributions, each with both tails so that the small one keeps its digits.
//!
//! Binomial and Poisson weights follow C. Loader, "Fast and Accurate Computation of Binomial
//! Probabilities" (2000). Series and fractions are DLMF 5.11.1, 8.11.4, 8.9.2 and 8.17.22. The error
//! and gamma functions come from libm.
use std::f64::consts::{FRAC_1_SQRT_2, TAU};

const MOST_TERMS: usize = 4_000_000;
const TINY: f64 = 1e-300;

/// How far Stirling's formula misses the logarithm of n!.
fn stirling(n: f64) -> f64 {
    if n <= 16.0 {
        return libm::lgamma(n + 1.0) - (n + 0.5) * n.ln() + n - 0.5 * TAU.ln();
    }
    let s = 1.0 / (n * n);
    (1.0 / 12.0 - s * (1.0 / 360.0 - s * (1.0 / 1260.0 - s * (1.0 / 1680.0 - s / 1188.0)))) / n
}

/// x ln(x/m) + m - x without cancellation where x is close to m.
fn deviance(x: f64, m: f64) -> f64 {
    if (x - m).abs() >= 0.1 * (x + m) {
        return x * (x / m).ln() + m - x;
    }
    let v = (x - m) / (x + m);
    let mut total = (x - m) * v;
    let mut term = 2.0 * x * v;
    for j in 1..1000 {
        term *= v * v;
        let next = total + term / f64::from(2 * j + 1);
        if next == total {
            break;
        }
        total = next;
    }
    total
}

/// m^x e^-m / x! for any x from zero.
pub(super) fn poisson(x: f64, m: f64) -> f64 {
    if x == 0.0 {
        return (-m).exp();
    }
    if m == 0.0 {
        return 0.0;
    }
    (-stirling(x) - deviance(x, m)).exp() / (TAU * x).sqrt()
}

/// n! / (x! (n-x)!) p^x q^(n-x) for any x from zero to n, with p + q = 1.
pub(super) fn binomial(x: f64, n: f64, p: f64, q: f64) -> f64 {
    if x < 0.0 || x > n {
        return 0.0;
    }
    if p == 0.0 || q == 0.0 {
        let certain = if p == 0.0 { 0.0 } else { n };
        return if x == certain { 1.0 } else { 0.0 };
    }
    let power = |chance: f64, other: f64| {
        let log = if other < 0.5 {
            (-other).ln_1p()
        } else {
            chance.ln()
        };
        (n * log).exp()
    };
    if x == 0.0 {
        return power(q, p);
    }
    if x == n {
        return power(p, q);
    }
    let log =
        stirling(n) - stirling(x) - stirling(n - x) - deviance(x, n * p) - deviance(n - x, n * q);
    log.exp() * (n / (TAU * x * (n - x))).sqrt()
}

fn nonzero(x: f64) -> f64 {
    if x.abs() < TINY { TINY } else { x }
}

/// The parts of the gamma distribution with the given shape below and above x.
pub(super) fn gamma(shape: f64, x: f64) -> (f64, f64) {
    if x <= 0.0 {
        return (0.0, 1.0);
    }
    if x.is_infinite() {
        return (1.0, 0.0);
    }
    let weight = poisson(shape, x);
    if x < shape + 1.0 {
        let (mut term, mut total, mut n) = (1.0, 1.0, shape);
        for _ in 0..MOST_TERMS {
            n += 1.0;
            term *= x / n;
            total += term;
            if term < total * 1e-17 {
                break;
            }
        }
        let below = (weight * total).min(1.0);
        return (below, 1.0 - below);
    }
    let mut b = x + 1.0 - shape;
    let mut c = 1.0 / TINY;
    let mut d = 1.0 / nonzero(b);
    let mut h = d;
    for i in 1..MOST_TERMS {
        let i = i as f64;
        let a = -i * (i - shape);
        b += 2.0;
        d = 1.0 / nonzero(a * d + b);
        c = nonzero(b + a / c);
        let step = c * d;
        h *= step;
        if (step - 1.0).abs() < 1e-16 {
            break;
        }
    }
    let above = (weight * shape * h).clamp(0.0, 1.0);
    (1.0 - above, above)
}

/// x^a y^b / B(a,b) with x + y = 1.
pub(super) fn beta_weight(a: f64, b: f64, x: f64, y: f64) -> f64 {
    a * b / (a + b) * binomial(a, a + b, x, y)
}

fn beta_fraction(a: f64, b: f64, x: f64) -> f64 {
    let mut c = 1.0;
    let mut d = 1.0 / nonzero(1.0 - (a + b) * x / (a + 1.0));
    let mut h = d;
    for m in 1..MOST_TERMS {
        let m = m as f64;
        let twice = a + 2.0 * m;
        let even = m * (b - m) * x / ((twice - 1.0) * twice);
        let odd = -(a + m) * (a + b + m) * x / (twice * (twice + 1.0));
        let mut step = 1.0;
        for part in [even, odd] {
            d = 1.0 / nonzero(1.0 + part * d);
            c = nonzero(1.0 + part / c);
            step = c * d;
            h *= step;
        }
        if (step - 1.0).abs() < 1e-16 {
            break;
        }
    }
    h
}

/// The parts of the beta distribution below and above x, where y is 1 - x.
pub(super) fn beta(a: f64, b: f64, x: f64, y: f64) -> (f64, f64) {
    if x <= 0.0 {
        return (0.0, 1.0);
    }
    if y <= 0.0 {
        return (1.0, 0.0);
    }
    let weight = beta_weight(a, b, x, y);
    if x <= (a + 1.0) / (a + b + 2.0) {
        let below = (weight * beta_fraction(a, b, x) / a).clamp(0.0, 1.0);
        (below, 1.0 - below)
    } else {
        let above = (weight * beta_fraction(b, a, y) / b).clamp(0.0, 1.0);
        (1.0 - above, above)
    }
}

pub(super) fn normal_density(z: f64) -> f64 {
    (-z * z / 2.0).exp() / TAU.sqrt()
}

pub(super) fn normal(z: f64) -> f64 {
    0.5 * libm::erfc(-z * FRAC_1_SQRT_2)
}

/// Find t where the wanted part is reached. The closure gives both parts and their change with t.
/// Newton's method runs on the logarithm of the smaller part and stays inside a shrinking bracket.
fn solve(wanted: (f64, f64), start: f64, parts: impl Fn(f64) -> (f64, f64, f64)) -> f64 {
    let (mut low, mut high) = (-1500.0, 1500.0);
    let mut t = start.clamp(-700.0, 700.0);
    for _ in 0..400 {
        let (below, above, change) = parts(t);
        let (miss, slope) = if wanted.0 <= wanted.1 {
            (below.ln() - wanted.0.ln(), change / below)
        } else {
            (wanted.1.ln() - above.ln(), change / above)
        };
        if miss == 0.0 {
            return t;
        }
        if miss < 0.0 {
            low = t;
        } else {
            high = t;
        }
        let mut next = t - miss / slope;
        if !(next > low && next < high) {
            next = low.midpoint(high);
        }
        if (next - t).abs() <= 1e-16 * t.abs().max(1.0) || next == low || next == high {
            return next;
        }
        t = next;
    }
    t
}

/// The standard normal value with the given parts below and above.
pub(super) fn normal_quantile(below: f64, above: f64) -> f64 {
    let small = below.min(above);
    if small == 0.5 {
        return 0.0;
    }
    // Abramowitz and Stegun 26.2.23 starts the iteration.
    let t = (-2.0 * small.ln()).sqrt();
    let top = 2.515_517 + t * (0.802_853 + t * 0.010_328);
    let bottom = 1.0 + t * (1.432_788 + t * (0.189_269 + t * 0.001_308));
    let mut z = top / bottom - t;
    for _ in 0..8 {
        let miss = (normal(z) - small) / normal_density(z);
        let step = miss / (1.0 + z * miss / 2.0);
        z -= step;
        if step.abs() <= 1e-16 * z.abs() {
            break;
        }
    }
    if below <= above { z } else { -z }
}

pub(super) fn gamma_quantile(shape: f64, wanted: (f64, f64)) -> f64 {
    let z = normal_quantile(wanted.0, wanted.1);
    let cube = 1.0 - 1.0 / (9.0 * shape) + z / (3.0 * shape.sqrt());
    let start = if shape > 1.0 && cube > 0.1 {
        (shape * cube.powi(3)).ln()
    } else {
        ((wanted.0.ln() + libm::lgamma(shape + 1.0)) / shape).min((shape + 1.0).ln())
    };
    solve(wanted, start, |t| {
        let x = t.exp();
        let (below, above) = gamma(shape, x);
        (below, above, shape * poisson(shape, x))
    })
    .exp()
}

/// The value with the given parts below and above, and its distance from one.
pub(super) fn beta_quantile(a: f64, b: f64, wanted: (f64, f64)) -> (f64, f64) {
    let share = |t: f64| (1.0 / (1.0 + (-t).exp()), 1.0 / (1.0 + t.exp()));
    let t = solve(wanted, (a / b).ln(), |t| {
        let (x, y) = share(t);
        let (below, above) = beta(a, b, x, y);
        (below, above, beta_weight(a, b, x, y))
    });
    share(t)
}

/// The part of Student's distribution beyond |x| on one side.
pub(super) fn student(x: f64, freedom: f64) -> f64 {
    let share = freedom / (freedom + x * x);
    0.5 * beta(freedom / 2.0, 0.5, share, 1.0 - share).0
}

/// The positive value with the given part beyond it, up to one half.
pub(super) fn student_quantile(beyond: f64, freedom: f64) -> f64 {
    let both = 2.0 * beyond;
    if both >= 1.0 {
        return 0.0;
    }
    let (x, y) = beta_quantile(freedom / 2.0, 0.5, (both, 1.0 - both));
    (freedom * y / x).sqrt()
}

/// The parts of the F distribution below and above x.
pub(super) fn ratio(x: f64, first: f64, second: f64) -> (f64, f64) {
    let all = second + first * x;
    beta(first / 2.0, second / 2.0, first * x / all, second / all)
}
