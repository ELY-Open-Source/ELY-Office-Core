//! Loans, annuities and rates of growth.
use super::{divided, invalid};
use crate::eval::scalar::{Scalar, error};

/// Excel multiplies a whole power out, which shows in the last digits at tiny rates.
fn power(base: f64, exponent: f64) -> f64 {
    if exponent.fract() != 0.0 || exponent.abs() > f64::from(u32::MAX) {
        return base.powf(exponent);
    }
    let (mut left, mut square, mut result) = (exponent.abs() as u64, base, 1.0);
    while left > 0 {
        if left & 1 == 1 {
            result *= square;
        }
        square *= square;
        left >>= 1;
    }
    if exponent < 0.0 { 1.0 / result } else { result }
}

/// The growth of one unit and of one payment each period. Excel loses digits at tiny rates here.
fn growth(rate: f64, due: bool, periods: f64) -> (f64, f64) {
    if rate == 0.0 {
        return (1.0, periods);
    }
    let power = power(1.0 + rate, periods);
    let first = if due { 1.0 + rate } else { 1.0 };
    (power, (power - 1.0) / rate * first)
}

/// Principal and interest in one payment of a loan. The principal is never a difference of two sums.
fn shares(rate: f64, due: bool, period: f64, loan: [f64; 3]) -> (f64, f64) {
    let [periods, present, future] = loan;
    let start = if rate == 0.0 {
        -(present + future) / periods
    } else {
        -(present + future) * rate / (periods * rate.ln_1p()).exp_m1()
    };
    let mut payment = start - present * rate;
    let mut principal = start * (1.0 + rate).powf(period - 1.0);
    if due {
        payment /= 1.0 + rate;
        principal = if period == 1.0 {
            payment
        } else {
            principal / (1.0 + rate)
        };
    }
    (principal, payment - principal)
}

pub(super) fn future_value(args: [f64; 5]) -> Scalar<f64> {
    let [rate, periods, payment, present, kind] = args;
    let (power, annuity) = growth(rate, kind != 0.0, periods);
    Ok(-(present * power + payment * annuity))
}

pub(super) fn present_value(args: [f64; 5]) -> Scalar<f64> {
    let [rate, periods, payment, future, kind] = args;
    if rate == -1.0 {
        return Err(if periods == 0.0 {
            invalid()
        } else {
            error("#DIV/0!")
        });
    }
    let (power, annuity) = growth(rate, kind != 0.0, periods);
    divided(-(future + payment * annuity), power)
}

pub(super) fn periods(args: [f64; 5]) -> Scalar<f64> {
    let [rate, payment, present, future, kind] = args;
    if rate == 0.0 {
        return divided(-(present + future), payment);
    }
    if rate <= -1.0 {
        return Err(invalid());
    }
    let first = if kind != 0.0 { 1.0 + rate } else { 1.0 };
    let level = payment * first;
    let ratio = (level - future * rate) / (level + present * rate);
    if ratio.is_nan() || ratio <= 0.0 {
        return Err(invalid());
    }
    Ok(ratio.ln() / (1.0 + rate).ln())
}

// A secant search. Its first step goes down when the balance at the guess is positive.
const RATE_STEP: f64 = 1e-3;
const RATE_STEPS: usize = 200;
const RATE_TOLERANCE: f64 = 1e-7;
// After the last step Excel is content with less.
const RATE_LAST: f64 = 1e-4;

pub(super) fn rate(args: [f64; 6]) -> Scalar<f64> {
    let [periods, payment, present, future, kind, guess] = args;
    if guess <= -1.0 {
        return Err(error("#VALUE!"));
    }
    if periods == 0.0 {
        return Err(invalid());
    }
    let balance = |rate: f64| {
        let (power, annuity) = growth(rate, kind != 0.0, periods);
        present * power + payment * annuity + future
    };
    let (mut last, mut old) = (guess, balance(guess));
    let mut next = if old > 0.0 {
        guess - RATE_STEP
    } else {
        guess + RATE_STEP
    };
    let mut new = balance(next);
    let mut step = next - last;
    let found = |tolerance: f64, step: f64, balance: f64| {
        balance == 0.0 || step.abs() < tolerance && balance.abs() < tolerance
    };
    let mut tolerance = RATE_LAST;
    for _ in 0..RATE_STEPS {
        step = new * (next - last) / (new - old);
        if !step.is_finite() {
            return Err(invalid());
        }
        (last, old) = (next, new);
        next -= step;
        new = balance(next);
        if found(RATE_TOLERANCE, step, new) {
            tolerance = RATE_TOLERANCE;
            break;
        }
    }
    // A rate next to -100 % is none.
    if found(tolerance, step, new) && next > tolerance - 1.0 {
        Ok(next)
    } else {
        Err(invalid())
    }
}

/// IPMT and PPMT.
pub(super) fn part(principal: bool, args: [f64; 6]) -> Scalar<f64> {
    let [rate, period, periods, present, future, kind] = args;
    if period < 1.0 || period >= periods + 1.0 || rate <= -1.0 {
        return Err(invalid());
    }
    let (repaid, interest) = shares(rate, kind != 0.0, period, [periods, present, future]);
    Ok(if principal { repaid } else { interest })
}

pub(super) fn level_interest(args: [f64; 4]) -> Scalar<f64> {
    let [rate, period, periods, present] = args;
    Ok(present * rate * (divided(period, periods)? - 1.0))
}

/// CUMIPMT and CUMPRINC. The first period is rounded up and the last one cut.
pub(super) fn cumulative(principal: bool, args: [f64; 6]) -> Scalar<f64> {
    let [rate, periods, present, start, end, kind] = args;
    let known = kind == 0.0 || kind == 1.0;
    if rate <= 0.0 || periods < 1.0 || present <= 0.0 || !known || start < 1.0 {
        return Err(invalid());
    }
    let (start, end) = (start.ceil(), end.trunc());
    if end < start || end > periods {
        return Err(invalid());
    }
    let mut sum = 0.0;
    for period in start as u64..=end as u64 {
        let loan = [periods, present, 0.0];
        let (repaid, interest) = shares(rate, kind != 0.0, period as f64, loan);
        sum += if principal { repaid } else { interest };
    }
    Ok(sum)
}

/// The steps that one call of a cumulative function takes.
pub(super) fn span(start: f64, end: f64) -> usize {
    (end - start).clamp(0.0, 1e12) as usize
}

pub(super) fn effective(rate: f64, periods: f64) -> Scalar<f64> {
    let periods = periods.trunc();
    if rate <= 0.0 || periods < 1.0 {
        return Err(invalid());
    }
    Ok((1.0 + rate / periods).powf(periods) - 1.0)
}

pub(super) fn nominal(rate: f64, periods: f64) -> Scalar<f64> {
    let periods = periods.trunc();
    if rate <= 0.0 || periods < 1.0 {
        return Err(invalid());
    }
    Ok(periods * ((1.0 + rate).powf(1.0 / periods) - 1.0))
}

pub(super) fn duration(rate: f64, present: f64, future: f64) -> Scalar<f64> {
    if rate <= 0.0 || present <= 0.0 || future <= 0.0 {
        return Err(invalid());
    }
    Ok((future.ln() - present.ln()) / rate.ln_1p())
}

pub(super) fn growth_rate(periods: f64, present: f64, future: f64) -> Scalar<f64> {
    if periods > 0.0 && present == 0.0 && future == 0.0 {
        return Ok(0.0);
    }
    if periods <= 0.0 || present <= 0.0 || future < 0.0 {
        return Err(invalid());
    }
    Ok((future / present).powf(1.0 / periods) - 1.0)
}

/// DOLLARDE and DOLLARFR. The digits after the point count parts of one fraction.
pub(super) fn dollar(decimal: bool, price: f64, fraction: f64) -> Scalar<f64> {
    let fraction = fraction.trunc();
    if fraction < 0.0 {
        return Err(invalid());
    }
    let whole = price.trunc();
    let scale = 10_f64.powf(fraction.log10().ceil());
    let rest = divided(price - whole, fraction)?;
    Ok(if decimal {
        whole + rest * scale
    } else {
        whole + (price - whole) * fraction / scale
    })
}
