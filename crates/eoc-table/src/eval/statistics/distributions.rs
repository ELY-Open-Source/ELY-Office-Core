//! Excel's distribution functions: conversions, limits and the choice of tails.
use std::f64::consts::SQRT_2;

use super::{Culture, Scalar, Value, error, number, numeric, range_error, tails};
use crate::eval::scalar::logical;

const MAX_FREEDOM: f64 = 1e10;
const MAX_TRIALS: f64 = 2_147_483_647.0;
const LOST_SUM: f64 = 1e-250;

/// How each argument converts: n number, i integer, b logical.
pub(super) fn kinds(name: &str) -> Option<&'static str> {
    Some(match name {
        "FISHER" | "FISHERINV" | "GAMMA" | "GAMMALN" | "GAMMALN.PRECISE" | "GAUSS"
        | "NORM.S.INV" | "NORMSDIST" | "NORMSINV" | "PHI" => "n",
        "NORM.S.DIST" => "nb",
        "CHIDIST" | "CHIINV" | "CHISQ.DIST.RT" | "CHISQ.INV" | "CHISQ.INV.RT" | "T.DIST.2T"
        | "T.DIST.RT" | "T.INV" | "T.INV.2T" | "TINV" => "ni",
        "CHISQ.DIST" | "T.DIST" => "nib",
        "CONFIDENCE" | "CONFIDENCE.NORM" | "CONFIDENCE.T" => "nni",
        "EXPON.DIST" | "EXPONDIST" => "nnb",
        "GAMMA.INV" | "GAMMAINV" | "LOGINV" | "LOGNORM.INV" | "LOGNORMDIST" | "NORM.INV"
        | "NORMINV" => "nnn",
        "GAMMA.DIST" | "GAMMADIST" | "LOGNORM.DIST" | "NORM.DIST" | "NORMDIST" | "WEIBULL"
        | "WEIBULL.DIST" => "nnnb",
        "BETA.DIST" => "nnnbnn",
        "BETA.INV" | "BETADIST" | "BETAINV" => "nnnnn",
        "BINOM.DIST" | "BINOMDIST" => "iinb",
        "BINOM.DIST.RANGE" => "inii",
        "BINOM.INV" | "CRITBINOM" => "inn",
        "NEGBINOM.DIST" => "iinb",
        "NEGBINOMDIST" => "iin",
        "POISSON" | "POISSON.DIST" => "inb",
        "F.DIST" => "niib",
        "F.DIST.RT" | "F.INV" | "F.INV.RT" | "FDIST" | "FINV" | "TDIST" => "nii",
        "HYPGEOM.DIST" => "iiiib",
        "HYPGEOMDIST" => "iiii",
        _ => return None,
    })
}

pub(super) fn evaluate(name: &str, kinds: &str, args: &[Value], culture: Culture) -> Scalar<Value> {
    let mut numbers = Vec::with_capacity(args.len());
    for (kind, value) in kinds.chars().zip(args) {
        numbers.push(match kind {
            'b' => f64::from(u8::from(logical(value)?)),
            'i' => numeric(value, culture)?.trunc(),
            _ => numeric(value, culture)?,
        });
    }
    calculate(name, &numbers).map(number)
}

fn calculate(name: &str, v: &[f64]) -> Scalar<f64> {
    match *v {
        [x] => of_one(name, x),
        [x, y] => of_two(name, x, y),
        [x, y, z] => of_three(name, [x, y, z]),
        [x, y, z, w] => of_four(name, [x, y, z, w]),
        _ => of_beta(name, v),
    }
    .ok_or_else(range_error)?
}

type Found = Option<Scalar<f64>>;

fn chance(p: f64) -> bool {
    p > 0.0 && p < 1.0
}

fn free(d: f64) -> bool {
    (1.0..=MAX_FREEDOM).contains(&d)
}

fn when(valid: bool, result: impl FnOnce() -> f64) -> Found {
    valid.then(|| Ok(result()))
}

fn quantile(p: f64) -> f64 {
    tails::normal_quantile(p, 1.0 - p)
}

fn of_one(name: &str, x: f64) -> Found {
    match name {
        "NORMSDIST" => when(true, || tails::normal(x)),
        "PHI" => when(true, || tails::normal_density(x)),
        "GAUSS" => when(true, || libm::erf(x / SQRT_2) / 2.0),
        "NORM.S.INV" | "NORMSINV" => when(chance(x), || quantile(x)),
        "FISHER" => when(x.abs() < 1.0, || x.abs().atanh().copysign(x)),
        "FISHERINV" => when(true, || x.tanh()),
        "GAMMA" => when(
            x.abs() >= f64::MIN_POSITIVE && (x > 0.0 || x.fract() != 0.0),
            || libm::tgamma(x),
        ),
        _ => when(x > 0.0, || libm::lgamma(x)),
    }
}

fn gamma_density(x: f64, shape: f64, scale: f64) -> Found {
    if x == 0.0 {
        return when(shape > 1.0, || 0.0);
    }
    let x = x / scale;
    when(true, || shape * tails::poisson(shape, x) / x / scale)
}

/// The value of Student's distribution with the given part below it.
fn student_quantile(below: f64, freedom: f64) -> Found {
    if !free(freedom) || !(0.0..1.0).contains(&below) {
        return None;
    }
    if below == 0.0 {
        return (freedom == 1.0).then(|| Err(error("#DIV/0!")));
    }
    let size = tails::student_quantile(below.min(1.0 - below), freedom);
    when(true, || if below < 0.5 { -size } else { size })
}

fn of_two(name: &str, x: f64, y: f64) -> Found {
    match name {
        "NORM.S.DIST" if y != 0.0 => when(true, || tails::normal(x)),
        "NORM.S.DIST" => when(true, || tails::normal_density(x)),
        "CHIDIST" | "CHISQ.DIST.RT" => {
            when(x >= 0.0 && free(y), || tails::gamma(y / 2.0, x / 2.0).1)
        }
        "CHISQ.INV" => when((0.0..1.0).contains(&x) && free(y), || {
            if x == 0.0 {
                return 0.0;
            }
            2.0 * tails::gamma_quantile(y / 2.0, (x, 1.0 - x))
        }),
        "CHIINV" | "CHISQ.INV.RT" if x <= 0.0 || x > 1.0 || y < 1.0 => None,
        // Excel squares a normal quantile here, which loses the digits of a small chance.
        "CHIINV" | "CHISQ.INV.RT" if y == 1.0 => {
            let below = 1.0 - x / 2.0;
            when(below < 1.0, || quantile(below).powi(2))
        }
        "CHIINV" | "CHISQ.INV.RT" if x == 1.0 => when(true, || 0.0),
        "CHIINV" | "CHISQ.INV.RT" => {
            when(true, || 2.0 * tails::gamma_quantile(y / 2.0, (1.0 - x, x)))
        }
        "T.DIST.2T" => when(x >= 0.0 && free(y), || 2.0 * tails::student(x, y)),
        "T.DIST.RT" => when(free(y), || {
            let beyond = tails::student(x, y);
            if x < 0.0 { 1.0 - beyond } else { beyond }
        }),
        "T.INV" => student_quantile(x, y),
        _ => student_quantile(x / 2.0, y).map(|found| found.map(|n| -n)),
    }
}

fn of_three(name: &str, [x, y, z]: [f64; 3]) -> Found {
    let positive = y > 0.0 && z > 0.0;
    match name {
        "CHISQ.DIST" if z != 0.0 => when(x >= 0.0 && free(y), || tails::gamma(y / 2.0, x / 2.0).0),
        "CHISQ.DIST" if x >= 0.0 && free(y) => {
            if x == 0.0 && y == 2.0 {
                return when(true, || 0.5);
            }
            gamma_density(x, y / 2.0, 2.0)
        }
        "T.DIST" if z != 0.0 => when(free(y), || {
            let beyond = tails::student(x, y);
            if x < 0.0 { beyond } else { 1.0 - beyond }
        }),
        "T.DIST" if y == 0.0 || x * x == -y => Some(Err(error("#DIV/0!"))),
        "T.DIST" => when(y > 0.0, || {
            let size = x.abs().max(1e-150);
            let all = y + size * size;
            tails::beta_weight(y / 2.0, 0.5, y / all, size * size / all) / size
        }),
        "CONFIDENCE.T" if z == 1.0 && chance(x) && y > 0.0 => Some(Err(error("#DIV/0!"))),
        "CONFIDENCE" | "CONFIDENCE.NORM" | "CONFIDENCE.T" => {
            when(chance(x) && y > 0.0 && z >= 1.0, || {
                let size = if name == "CONFIDENCE.T" {
                    tails::student_quantile(x / 2.0, z - 1.0)
                } else {
                    quantile(1.0 - x / 2.0)
                };
                size * y / z.sqrt()
            })
        }
        "EXPON.DIST" | "EXPONDIST" => when(x >= 0.0 && y > 0.0, || {
            if z != 0.0 {
                -(-y * x).exp_m1()
            } else {
                y * (-y * x).exp()
            }
        }),
        "GAMMA.INV" | "GAMMAINV" => {
            if !(0.0..1.0).contains(&x) || !positive {
                return None;
            }
            if x == 0.0 {
                return when(true, || 0.0);
            }
            when(true, || z * tails::gamma_quantile(y, (x, 1.0 - x)))
        }
        "NORM.INV" | "NORMINV" => when(chance(x) && z > 0.0, || y + z * quantile(x)),
        "LOGINV" | "LOGNORM.INV" => when(chance(x) && z > 0.0, || (y + z * quantile(x)).exp()),
        "LOGNORMDIST" => when(x > 0.0 && z > 0.0, || tails::normal((x.ln() - y) / z)),
        "BINOM.DIST.RANGE" => successes(x, y, z, z),
        "BINOM.INV" | "CRITBINOM" => critical(x, y, z),
        "NEGBINOMDIST" => negative_binomial(x, y, z, false),
        "POISSON" | "POISSON.DIST" if x == 0.0 => when(true, || (-y).exp()),
        "POISSON" | "POISSON.DIST" => when(x >= 0.0 && y >= 0.0, || {
            if z != 0.0 {
                tails::gamma(x + 1.0, y).1
            } else {
                tails::poisson(x, y)
            }
        }),
        "F.DIST.RT" | "FDIST" => when(x >= 0.0 && free(y) && free(z), || tails::ratio(x, y, z).1),
        "F.INV" => when((0.0..1.0).contains(&x) && free(y) && free(z), || {
            ratio_quantile((x, 1.0 - x), y, z)
        }),
        "F.INV.RT" | "FINV" => when(x > 0.0 && x <= 1.0 && free(y) && free(z), || {
            ratio_quantile((1.0 - x, x), y, z)
        }),
        "TDIST" => when(x >= 0.0 && free(y) && (z == 1.0 || z == 2.0), || {
            z * tails::student(x, y)
        }),
        "BETA.INV" | "BETADIST" | "BETAINV" => of_beta(name, &[x, y, z]),
        _ => None,
    }
}

fn ratio_quantile(wanted: (f64, f64), first: f64, second: f64) -> f64 {
    if wanted.0 == 0.0 {
        return 0.0;
    }
    let (x, y) = tails::beta_quantile(first / 2.0, second / 2.0, wanted);
    second * x / (first * y)
}

fn binomial_up_to(k: f64, n: f64, p: f64) -> f64 {
    if k >= n {
        return 1.0;
    }
    let chance = tails::beta(n - k, k + 1.0, 1.0 - p, p).0;
    // Excel adds products whose power of the failure chance can vanish.
    if chance < LOST_SUM && (1.0 - p).powf(n - k) < f64::MIN_POSITIVE {
        return 0.0;
    }
    chance
}

/// The chance of any count from the first to the last number of successes.
fn successes(n: f64, p: f64, first: f64, last: f64) -> Found {
    if !(0.0..=MAX_TRIALS).contains(&n) || !(0.0..=1.0).contains(&p) || !(0.0..=n).contains(&first)
    {
        return None;
    }
    if !(first..=n).contains(&last) {
        return None;
    }
    if p == 0.0 {
        return when(true, || if first == 0.0 { 1.0 } else { 0.0 });
    }
    let q = 1.0 - p;
    let top = (n * p).floor().clamp(first, last);
    let weight = tails::binomial(top, n, p, q);
    let mut total = weight;
    let (mut k, mut term) = (top, weight);
    while k < last && term > total * 1e-18 {
        term *= (n - k) / (k + 1.0) * (p / q);
        total += term;
        k += 1.0;
    }
    (k, term) = (top, weight);
    while k > first && term > total * 1e-18 {
        term *= k / (n - k + 1.0) * (q / p);
        total += term;
        k -= 1.0;
    }
    when(true, || total)
}

/// The smallest number of successes whose chance up to it reaches the limit.
fn critical(n: f64, p: f64, limit: f64) -> Found {
    if !(0.0..=MAX_TRIALS).contains(&n) || !chance(p) || !chance(limit) {
        return None;
    }
    let (mut low, mut high) = (-1.0, n);
    while high - low > 1.0 {
        let middle = f64::midpoint(low, high).floor();
        if binomial_up_to(middle, n, p) >= limit {
            high = middle;
        } else {
            low = middle;
        }
    }
    when(true, || high)
}

fn negative_binomial(failures: f64, wins: f64, p: f64, up_to: bool) -> Found {
    when(failures >= 0.0 && wins >= 1.0 && chance(p), || {
        let (q, all) = (1.0 - p, failures + wins);
        if up_to {
            tails::beta(wins, failures + 1.0, p, q).0
        } else {
            wins / all * tails::binomial(wins, all, p, q)
        }
    })
}

/// Drawing without putting back. Impossible counts have no chance, impossible sizes are errors.
fn hypergeometric([k, drawn, marked, all]: [f64; 4], up_to: bool) -> Found {
    let sizes = 0.0..=all;
    if k < 0.0 || all <= 0.0 || !sizes.contains(&drawn) || !sizes.contains(&marked) {
        return None;
    }
    let (first, last) = ((drawn - all + marked).max(0.0), drawn.min(marked));
    let share = drawn / all;
    let weight = |k: f64| {
        if k < first || k > last {
            return 0.0;
        }
        let rest = 1.0 - share;
        tails::binomial(k, marked, share, rest)
            * tails::binomial(drawn - k, all - marked, share, rest)
            / tails::binomial(drawn, all, share, rest)
    };
    if !up_to {
        return when(true, || weight(k));
    }
    if k >= last || k < first {
        return when(true, || if k >= last { 1.0 } else { 0.0 });
    }
    // Sum from the limit outwards on the side where the terms shrink.
    let down = k < drawn * marked / all;
    let mut k = if down { k } else { k + 1.0 };
    let mut term = weight(k);
    let mut total = 0.0;
    while (first..=last).contains(&k) && term > total * 1e-18 {
        total += term;
        if down {
            term *= k * (all - marked - drawn + k) / ((marked - k + 1.0) * (drawn - k + 1.0));
            k -= 1.0;
        } else {
            term *= (marked - k) * (drawn - k) / ((k + 1.0) * (all - marked - drawn + k + 1.0));
            k += 1.0;
        }
    }
    when(true, || if down { total } else { 1.0 - total })
}

fn of_four(name: &str, [x, y, z, w]: [f64; 4]) -> Found {
    let up_to = w != 0.0;
    match name {
        "NORM.DIST" | "NORMDIST" => when(z > 0.0, || {
            let score = (x - y) / z;
            if up_to {
                tails::normal(score)
            } else {
                tails::normal_density(score) / z
            }
        }),
        "LOGNORM.DIST" => when(x > 0.0 && z > 0.0, || {
            let score = (x.ln() - y) / z;
            if up_to {
                tails::normal(score)
            } else {
                tails::normal_density(score) / z / x
            }
        }),
        "GAMMA.DIST" | "GAMMADIST" if x < 0.0 || y <= 0.0 || z <= 0.0 => None,
        "GAMMA.DIST" | "GAMMADIST" if up_to => when(true, || tails::gamma(y, x / z).0),
        "GAMMA.DIST" | "GAMMADIST" => gamma_density(x, y, z),
        "WEIBULL" | "WEIBULL.DIST" => {
            let power = (x / z).powf(y);
            when(x >= 0.0 && y > 0.0 && z > 0.0 && power.is_finite(), || {
                if up_to {
                    -(-power).exp_m1()
                } else if x == 0.0 {
                    0.0
                } else {
                    y / z * (x / z).powf(y - 1.0) * (-power).exp()
                }
            })
        }
        "BINOM.DIST" | "BINOMDIST" => {
            if !(0.0..=MAX_TRIALS).contains(&y)
                || !(0.0..=y).contains(&x)
                || !(0.0..=1.0).contains(&z)
            {
                return None;
            }
            if up_to {
                return when(true, || binomial_up_to(x, y, z));
            }
            when(x > 0.0 || z < 1.0 || y == 0.0, || {
                tails::binomial(x, y, z, 1.0 - z)
            })
        }
        "BINOM.DIST.RANGE" => successes(x, y, z, w),
        "NEGBINOM.DIST" => negative_binomial(x, y, z, up_to),
        "F.DIST" if x < 0.0 || !free(y) || !free(z) => None,
        "F.DIST" if up_to => when(true, || tails::ratio(x, y, z).0),
        "F.DIST" if x == 0.0 => when(y >= 2.0, || if y == 2.0 { 1.0 } else { 0.0 }),
        "F.DIST" => when(true, || {
            let all = z + y * x;
            tails::beta_weight(y / 2.0, z / 2.0, y * x / all, z / all) / x
        }),
        "HYPGEOMDIST" => hypergeometric([x, y, z, w], false),
        _ => of_beta(name, &[x, y, z, w]),
    }
}

fn of_beta(name: &str, v: &[f64]) -> Found {
    if let ("HYPGEOM.DIST", &[k, drawn, marked, all, up_to]) = (name, v) {
        return hypergeometric([k, drawn, marked, all], up_to != 0.0);
    }
    let [x, a, b] = *v.first_chunk()?;
    let (up_to, bounds) = if name == "BETA.DIST" {
        (v.get(3) != Some(&0.0), v.get(4..).unwrap_or_default())
    } else {
        (true, v.get(3..).unwrap_or_default())
    };
    let low = bounds.first().copied().unwrap_or(0.0);
    let high = bounds.get(1).copied().unwrap_or(1.0);
    if a <= 0.0 || b <= 0.0 || low >= high {
        return None;
    }
    let width = high - low;
    if matches!(name, "BETA.INV" | "BETAINV") {
        if !chance(x) {
            return None;
        }
        // Excel gives up where the share or its distance from one is too small for a number.
        let (share, rest) = tails::beta_quantile(a, b, (x, 1.0 - x));
        return when(share.min(rest) >= f64::MIN_POSITIVE, || low + width * share);
    }
    if !(low..=high).contains(&x) {
        return None;
    }
    let (share, rest) = ((x - low) / width, (high - x) / width);
    if up_to {
        return when(true, || tails::beta(a, b, share, rest).0);
    }
    // Excel looks for the poles of the density at 0 and 1 even when the bounds are others.
    if x == 0.0 && a <= 1.0 || x == 1.0 && b <= 1.0 {
        return None;
    }
    when(true, || {
        if share == 0.0 || rest == 0.0 {
            0.0
        } else {
            tails::beta_weight(a, b, share, rest) / (share * rest) / width
        }
    })
}
