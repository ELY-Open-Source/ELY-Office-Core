//! Arithmetic with twice the digits of a double. Excel rounds the functions of complex numbers only once.
use std::f64::consts::LN_2;
use std::ops::{Add, Div, Mul, Neg, Sub};

/// A sum of two doubles, where the second one lies below the last digit of the first.
#[derive(Clone, Copy)]
pub(super) struct Wide {
    high: f64,
    low: f64,
}

const ONE: Wide = Wide {
    high: 1.0,
    low: 0.0,
};
const LOG_TWO: Wide = Wide {
    high: LN_2,
    low: 2.319_046_813_846_299_6e-17,
};
/// Enough for angles up to a quarter turn and for the remainder of a power.
const TERMS: u32 = 20;

fn joined(high: f64, low: f64) -> Wide {
    let sum = high + low;
    Wide {
        high: sum,
        low: low - (sum - high),
    }
}

impl Wide {
    pub(super) fn sum(a: f64, b: f64) -> Self {
        let high = a + b;
        let part = high - a;
        Self {
            high,
            low: (a - (high - part)) + (b - part),
        }
    }

    pub(super) fn value(self) -> f64 {
        self.high
    }
}

impl From<f64> for Wide {
    fn from(high: f64) -> Self {
        Self { high, low: 0.0 }
    }
}

impl Neg for Wide {
    type Output = Self;

    fn neg(self) -> Self {
        Self {
            high: -self.high,
            low: -self.low,
        }
    }
}

impl Add for Wide {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let (high, low) = (
            Self::sum(self.high, other.high),
            Self::sum(self.low, other.low),
        );
        let first = joined(high.high, high.low + low.high);
        joined(first.high, first.low + low.low)
    }
}

impl Sub for Wide {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Add::add(self, -other)
    }
}

impl Mul for Wide {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        let high = self.high * other.high;
        let rest = self.high.mul_add(other.high, -high);
        joined(high, rest + (self.high * other.low + self.low * other.high))
    }
}

impl Div for Wide {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        let first = self.high / other.high;
        let rest = self - other * first.into();
        let second = rest.high / other.high;
        let rest = rest - other * second.into();
        joined(first, second) + (rest.high / other.high).into()
    }
}

/// The power of e.
pub(super) fn exp(x: Wide) -> Wide {
    let turns = (x.high / LN_2).round();
    let rest = x - LOG_TWO * turns.into();
    let mut sum = ONE;
    for term in (1..=2 * TERMS).rev() {
        sum = ONE + rest * sum / f64::from(term).into();
    }
    // The scale may leave the range of a double where the result does not.
    let half = (turns / 2.0).trunc();
    let (a, b) = (half.exp2(), (turns - half).exp2());
    Wide {
        high: sum.high * a * b,
        low: sum.low * a * b,
    }
}

/// Sine and cosine of an angle up to a quarter turn.
pub(super) fn sin_cos(x: Wide) -> (Wide, Wide) {
    let square = x * x;
    let series = |first: f64| {
        let mut sum = ONE;
        for term in (0..TERMS).rev() {
            let n = first + 2.0 * f64::from(term);
            sum = ONE - square * sum / (n * (n + 1.0)).into();
        }
        sum
    };
    (x * series(2.0), series(1.0))
}

/// The natural logarithm of a positive number, from a close value and one step of Newton's method.
pub(super) fn ln(x: f64) -> Wide {
    let scale = x.log2().round();
    let part = x * (-scale).exp2();
    let close = libm::log(part);
    let rest = exp((-close).into()) * part.into() - ONE;
    LOG_TWO * scale.into() + close.into() + rest
}

pub(super) fn atan(x: f64) -> f64 {
    let close = libm::atan(x);
    if x.abs() > 1e150 {
        return close;
    }
    let (sin, cos) = sin_cos(close.into());
    let x = Wide::from(x);
    (Wide::from(close) + (x * cos - sin) / (cos + x * sin)).value()
}
