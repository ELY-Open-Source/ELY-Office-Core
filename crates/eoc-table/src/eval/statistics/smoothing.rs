//! Exponential smoothing with additive errors, trend and season. Start, candidates and score follow Excel's answers.
use super::tails::normal_quantile;

/// Weights of the error for the level, the slope and the season.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Weights(f64, f64, f64);

/// Excel tries these. The first of several equal scores wins.
const PLAIN: [(f64, f64); 23] = [
    (0.9, 0.001),
    (0.25, 0.001),
    (0.002, 0.001),
    (0.998, 0.899),
    (0.126, 0.001),
    (0.9, 0.899),
    (0.1, 0.001),
    (0.5, 0.001),
    (0.75, 0.001),
    (0.5, 0.499),
    (0.998, 0.749),
    (0.75, 0.749),
    (0.998, 0.249),
    (0.998, 0.499),
    (0.1, 0.099),
    (0.25, 0.249),
    (0.998, 0.099),
    (0.833333, 0.75),
    (0.666667, 0.5),
    (0.126, 0.125),
    (0.666667, 0.166667),
    (0.833333, 0.0833333),
    (0.166667, 0.0833333),
];
const SEASONAL: [(f64, f64, f64); 39] = [
    (0.751, 0.001, 0.001),
    (0.126, 0.001, 0.001),
    (0.002, 0.001, 0.125),
    (0.251, 0.001, 0.001),
    (0.501, 0.001, 0.001),
    (0.251, 0.001, 0.25),
    (0.002, 0.001, 0.25),
    (0.5, 0.001, 0.499),
    (0.002, 0.001, 0.5),
    (0.9, 0.001, 0.099),
    (0.833333, 0.0833333, 0.0833333),
    (0.75, 0.001, 0.249),
    (0.666667, 0.166667, 0.166667),
    (0.998, 0.099, 0.001),
    (0.251, 0.25, 0.001),
    (0.126, 0.125, 0.001),
    (0.002, 0.001, 0.75),
    (0.5, 0.25, 0.001),
    (0.751, 0.75, 0.001),
    (0.1, 0.001, 0.899),
    (0.25, 0.249, 0.749),
    (0.998, 0.249, 0.001),
    (0.5, 0.25, 0.25),
    (0.501, 0.5, 0.001),
    (0.998, 0.499, 0.001),
    (0.75, 0.749, 0.249),
    (0.25, 0.001, 0.749),
    (0.666667, 0.5, 0.166667),
    (0.333333, 0.166667, 0.5),
    (0.333333, 0.166667, 0.166667),
    (0.1, 0.099, 0.899),
    (0.166667, 0.0833333, 0.0833333),
    (0.166667, 0.0833333, 0.75),
    (0.5, 0.499, 0.499),
    (0.998, 0.749, 0.001),
    (0.251, 0.25, 0.25),
    (0.998, 0.899, 0.001),
    (0.9, 0.899, 0.099),
    (0.833333, 0.75, 0.0833333),
];
/// What Excel shows as the weight of a season that is not there.
const NO_SEASON: f64 = f64::EPSILON;
const SMALL: f64 = 0.001;

#[derive(Clone)]
struct State {
    level: f64,
    slope: f64,
    /// One value without a season.
    season: Vec<f64>,
}

/// The least squares slope over equal steps.
fn slope(values: &[f64]) -> f64 {
    let count = values.len() as f64;
    if values.len() < 2 {
        return 0.0;
    }
    let middle = (count - 1.0) / 2.0;
    let products = values.iter().enumerate();
    let sum: f64 = products.map(|(at, v)| (at as f64 - middle) * v).sum();
    sum / (count * (count * count - 1.0) / 12.0)
}

/// How many of the last values the score forecasts from the values before them.
fn held_back(count: usize, period: usize) -> usize {
    if count <= 10 {
        return 0;
    }
    (count * 2 / 5).min((2 * period).max(count / 5).max(10))
}

/// Short series continue with their average growth until they hold three and a half periods.
fn extended(values: &[f64], period: usize) -> Vec<f64> {
    let cycle = period.max(2);
    let growth = if period < 2 {
        slope(values)
    } else {
        let phases = (0..period).map(|phase| {
            let own: Vec<f64> = values.iter().skip(phase).step_by(period).copied().collect();
            slope(&own)
        });
        phases.sum::<f64>() / (period * period) as f64
    };
    let mut longer = values.to_vec();
    for at in values.len()..(7 * cycle).div_ceil(2) {
        let steps = (at / cycle * cycle) as f64;
        longer.push(values[at % cycle] + steps * growth);
    }
    longer
}

impl State {
    /// The state before the first value, which it forecasts without an error.
    fn start(first: f64, longer: &[f64], period: usize) -> Self {
        let mut season = vec![0.0; period];
        if period > 1 {
            let width = 2 * period;
            let windows = (longer.len() - width).min(3 * period);
            let mut counts = vec![0.0; period];
            for from in 0..windows {
                let at = from + period / 2 - 1;
                let trend = longer[from..from + width].iter().sum::<f64>() / width as f64;
                season[at % period] += longer[at] - trend;
                counts[at % period] += 1.0;
            }
            for (value, count) in season.iter_mut().zip(counts) {
                *value /= count;
            }
        }
        let plain = longer.iter().enumerate();
        let plain: Vec<f64> = plain.map(|(at, v)| v - season[at % period]).collect();
        let slope = slope(&plain);
        Self {
            level: first - slope - season[0],
            slope,
            season,
        }
    }

    fn forecast(&self, at: usize, steps: i64) -> f64 {
        self.level + steps as f64 * self.slope + self.season[self.place(at, steps)]
    }

    fn place(&self, at: usize, steps: i64) -> usize {
        (at as i64 + steps - 1).rem_euclid(self.season.len() as i64) as usize
    }

    /// Takes the value at a place and gives the error of its forecast.
    fn take(&mut self, at: usize, value: f64, weights: Weights) -> f64 {
        let error = value - self.forecast(at, 1);
        self.level += self.slope + weights.0 * error;
        self.slope += weights.1 * error;
        let place = at % self.season.len();
        self.season[place] += weights.2 * error;
        error
    }
}

/// Single steps through the first values and one forecast of all the others.
fn score(start: &State, values: &[f64], known: usize, weights: Weights) -> f64 {
    let mut state = start.clone();
    let steps = values[..known].iter().enumerate();
    let near: f64 = steps
        .map(|(at, v)| state.take(at, *v, weights).powi(2))
        .sum();
    let rest = values[known..].iter().enumerate();
    let far = rest.map(|(at, v)| (v - state.forecast(known, at as i64 + 1)).powi(2));
    near + far.sum::<f64>()
}

pub(super) struct Smoothing {
    weights: Weights,
    values: Vec<f64>,
    errors: Vec<f64>,
    last: State,
    course: Course,
}

/// How a forecast goes on behind the last value.
#[derive(Clone, Copy, PartialEq)]
enum Course {
    Model,
    /// From the last value with the starting slope, as Excel does when the slope varied a lot.
    Drift(f64),
    /// Too close to the limit to tell which one Excel takes.
    Unknown,
}

impl Smoothing {
    /// Fits at least two values. A period below two stands for no season.
    pub fn new(values: Vec<f64>, period: usize) -> Self {
        let period = period.max(1);
        let longer = extended(&values, period);
        let start = State::start(values[0], &longer, period);
        let known = longer.len() - held_back(longer.len(), period);
        let candidates: Vec<Weights> = if period > 1 {
            SEASONAL.iter().map(|&(a, b, c)| Weights(a, b, c)).collect()
        } else {
            PLAIN.iter().map(|&(a, b)| Weights(a, b, 0.0)).collect()
        };
        let mut weights = candidates[0];
        let mut least = f64::INFINITY;
        // What rounding leaves of a perfect fit does not decide.
        let noise = 1e-24 * longer.iter().map(|v| v * v).sum::<f64>();
        for candidate in candidates {
            let found = score(&start, &longer, known, candidate);
            let found = if found < noise { 0.0 } else { found };
            if found < least {
                (weights, least) = (candidate, found);
            }
        }
        let mut last = start.clone();
        let mut slopes = vec![start.slope];
        let mut errors = Vec::with_capacity(values.len());
        for (at, value) in values.iter().enumerate() {
            errors.push(last.take(at, *value, weights));
            slopes.push(last.slope);
        }
        let course = course(&slopes);
        Self {
            weights,
            values,
            errors,
            last,
            course,
        }
    }

    pub fn forecast(&self, steps: i64) -> Option<f64> {
        let count = self.values.len();
        let drift = match self.course {
            Course::Model => return Some(self.last.forecast(count, steps)),
            Course::Drift(slope) => slope,
            Course::Unknown => return None,
        };
        let season = &self.last.season;
        let change = season[self.last.place(count, steps)] - season[self.last.place(count, 0)];
        Some(self.values[count - 1] + steps as f64 * drift + change)
    }

    /// How much wider than after one step the errors scatter, as a variance. Nothing is uncertain before.
    pub fn spread(&self, steps: i64) -> Option<f64> {
        let Weights(alpha, _, gamma) = self.weights;
        let beta = self.shown_beta();
        if steps > 1 && beta.is_none() {
            return None;
        }
        let beta = beta.unwrap_or_default();
        let period = self.last.season.len() as i64;
        let mut spread = if steps > 0 { 1.0 } else { 0.0 };
        for step in 1..steps {
            let season = if period > 1 && step % period == 0 {
                gamma
            } else {
                0.0
            };
            spread += (alpha + beta * step as f64 + season).powi(2);
        }
        Some(spread)
    }

    fn shown_beta(&self) -> Option<f64> {
        match self.course {
            Course::Model => Some(self.weights.1),
            Course::Drift(_) => Some(SMALL),
            Course::Unknown => None,
        }
    }

    /// Half the width of the interval that holds the next value with some probability.
    pub fn width(&self, level: f64) -> f64 {
        let squares: f64 = self.errors.iter().map(|e| e * e).sum();
        let deviation = (squares / self.errors.len() as f64).sqrt();
        let beyond = (1.0 - level) / 2.0;
        normal_quantile(1.0 - beyond, beyond) * deviation
    }

    /// Alpha, beta, gamma, MASE, SMAPE, MAE and RMSE.
    pub fn statistics(&self) -> [Option<f64>; 7] {
        let count = self.values.len();
        let Weights(alpha, _, gamma) = self.weights;
        let held = held_back(count, self.last.season.len());
        let from = if held == 0 { 0 } else { count - held };
        let errors = &self.errors[from..];
        let size = errors.len() as f64;
        let absolute = errors.iter().map(|e| e.abs()).sum::<f64>() / size;
        let squares = errors.iter().map(|e| e * e).sum::<f64>() / size;
        let pairs = self.values[from..].iter().zip(errors);
        let relative = pairs.map(|(value, error)| {
            let scale = (value.abs() + (value - error).abs()) / 2.0;
            if *error == 0.0 {
                0.0
            } else {
                error.abs() / scale
            }
        });
        let known = if held == 0 { count } else { from };
        let steps = self.values[..known]
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs());
        let naive = steps.sum::<f64>() / (known - 1) as f64;
        [
            Some(alpha),
            self.shown_beta(),
            Some(if self.last.season.len() > 1 {
                gamma
            } else {
                NO_SEASON
            }),
            Some(if absolute == 0.0 {
                0.0
            } else {
                absolute / naive
            }),
            Some(relative.sum::<f64>() / size),
            Some(absolute),
            Some(squares.sqrt()),
        ]
    }
}

/// The limits come from Excel's answers for 2,808 longer and 469 shorter series. None of them contradicts.
fn course(slopes: &[f64]) -> Course {
    let count = slopes.len() - 1;
    let short = count <= 10;
    let from = if short { 2 } else { count - count * 2 / 5 };
    let recent = slopes.get(from..).unwrap_or_default();
    if recent.len() < 2 {
        return Course::Model;
    }
    let mean = recent.iter().sum::<f64>() / recent.len() as f64;
    let squares: f64 = recent.iter().map(|slope| (slope - mean).powi(2)).sum();
    let freedom = if short { 1 } else { 0 };
    let deviation = (squares / (recent.len() - freedom) as f64).sqrt();
    let (steady, varied) = if short { (0.9446, 0.9461) } else { (0.5, 1.03) };
    if deviation >= varied * mean.abs() && deviation > 0.0 {
        Course::Drift(slopes[0])
    } else if deviation <= steady * mean.abs() && (short || slopes[0] * mean >= 0.0) {
        Course::Model
    } else {
        Course::Unknown
    }
}
