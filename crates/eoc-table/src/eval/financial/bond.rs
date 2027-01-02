//! Prices and durations of securities that pay interest in regular periods.
use super::{Scalar, days::Coupon, invalid};

/// The share of the interest period that is left at the settlement.
fn rest(period: &Coupon) -> Scalar<f64> {
    Ok(1.0 - period.passed()? / period.size())
}

/// The price for each 100 of face value, without the interest that has already built up.
pub(super) fn price(period: Coupon, rate: f64, yields: f64, redemption: f64) -> Scalar<f64> {
    if rate < 0.0 || yields < 0.0 || redemption <= 0.0 {
        return Err(invalid());
    }
    let period = period.inside()?;
    let frequency = f64::from(period.frequency);
    let (size, passed) = (period.size(), period.passed()?);
    let payment = 100.0 * rate / frequency;
    let share = (size - passed) / size;
    if period.count == 1 {
        let value = (redemption + payment) / (1.0 + share * yields / frequency);
        return Ok(value - passed / size * payment);
    }
    let growth = 1.0 + yields / frequency;
    let last = growth.powf(f64::from(period.count - 1) + share);
    // Excel does not go on with a power beyond the largest number.
    if last.is_infinite() {
        return Err(invalid());
    }
    let mut total = redemption / last;
    for k in 0..period.count {
        total += payment / growth.powf(f64::from(k) + share);
    }
    Ok(total - payment * passed / size)
}

/// DURATION and MDURATION.
pub(super) fn duration(period: Coupon, rate: f64, yields: f64, modified: bool) -> Scalar<f64> {
    if rate < 0.0 || yields < 0.0 {
        return Err(invalid());
    }
    let period = period.inside()?;
    let frequency = f64::from(period.frequency);
    let (payment, growth) = (100.0 * rate / frequency, 1.0 + yields / frequency);
    let share = rest(&period)?;
    let (mut total, mut weighted) = (0.0, 0.0);
    for k in 0..period.count {
        let time = f64::from(k) + share;
        let face = if k == period.count - 1 { 100.0 } else { 0.0 };
        let power = growth.powf(time);
        if power.is_infinite() {
            return Err(invalid());
        }
        let flow = (payment + face) / power;
        total += flow;
        weighted += flow * time;
    }
    let years = weighted / total / frequency;
    Ok(if modified { years / growth } else { years })
}

// The search for a yield ends before a step below this limit, which decides the last digits of the result.
pub(super) const YIELD_STEP: f64 = 1e-10;
pub(super) const YIELD_STEPS: usize = 100;

/// Where the search for a yield begins.
pub(super) fn estimate(rate: f64, price: f64, years: f64) -> f64 {
    let gain = 100.0 - price;
    (100.0 * rate + gain / years) / (price + gain * (0.5 - 0.25 / years))
}

/// The yield at which a security has its price: Newton's method from an estimate.
pub(super) fn yields(period: Coupon, rate: f64, price: f64, redemption: f64) -> Scalar<f64> {
    if rate < 0.0 || price <= 0.0 || redemption <= 0.0 {
        return Err(invalid());
    }
    let period = period.inside()?;
    let frequency = f64::from(period.frequency);
    if period.count == 1 {
        let (rest, size) = period.last()?;
        let payment = rate / frequency;
        let cost = price / 100.0 + period.passed()? / size * payment;
        return Ok((redemption / 100.0 + payment - cost) / cost * frequency * size / rest);
    }
    let payment = 100.0 * rate / frequency;
    let passed = period.passed()? / period.size();
    let share = 1.0 - passed;
    let mut found = estimate(rate, price, period.years());
    for _ in 0..YIELD_STEPS {
        let growth = 1.0 + found / frequency;
        let time = f64::from(period.count - 1) + share;
        let mut value = redemption * growth.powf(-time);
        let mut slope = time * value;
        for k in 0..period.count {
            let time = f64::from(k) + share;
            let flow = payment * growth.powf(-time);
            value += flow;
            slope += time * flow;
        }
        let step = (value - payment * passed - price) * growth * frequency / slope;
        if !step.is_finite() {
            break;
        }
        if step.abs() < YIELD_STEP {
            return Ok(found);
        }
        found += step;
    }
    Err(invalid())
}
