//! Rounding to places and multiples. Excel takes 15 digits of a number or quotient before it rounds.
use super::{Scalar, error, invalid};

fn fifteen(x: f64) -> f64 {
    format!("{x:.14e}").parse().unwrap_or(x)
}

/// Cut a number after the given decimal place, away from zero or towards it.
pub(super) fn places(x: f64, places: f64, up: bool) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    let places = i64::from(places as i32);
    let text = format!("{:.14e}", x.abs());
    let Some((mantissa, exponent)) = text.split_once('e') else {
        return x;
    };
    let digits = mantissa.replace('.', "");
    let point = exponent.parse::<i64>().unwrap_or(0) + 1;
    let keep = usize::try_from(point + places).unwrap_or(0);
    if keep >= digits.len() {
        return x;
    }
    let (kept, rest) = digits.split_at(keep);
    let whole = kept.parse::<u64>().unwrap_or(0);
    let more = up && rest.bytes().any(|b| b != b'0');
    let result = format!("{}e{}", whole + u64::from(more), -places);
    result.parse::<f64>().unwrap_or(x).copysign(x)
}

pub(super) fn whole(x: f64) -> f64 {
    fifteen(x).floor()
}

pub(super) fn even(x: f64) -> f64 {
    (2.0 * (x.abs() / 2.0).ceil()).copysign(x)
}

pub(super) fn odd(x: f64) -> f64 {
    let whole = x.abs().ceil();
    let next = if whole % 2.0 == 0.0 {
        whole + 1.0
    } else {
        whole
    };
    next.copysign(x)
}

pub(super) fn ceiling(x: f64, step: f64) -> Scalar<f64> {
    if x == 0.0 || step == 0.0 {
        return Ok(0.0);
    }
    if x > 0.0 && step < 0.0 {
        return Err(invalid());
    }
    Ok(fifteen(x / step).ceil() * step)
}

pub(super) fn floor(x: f64, step: f64) -> Scalar<f64> {
    if x == 0.0 {
        return Ok(0.0);
    }
    if step == 0.0 {
        return Err(error("#DIV/0!"));
    }
    if x > 0.0 && step < 0.0 {
        return Err(invalid());
    }
    Ok(fifteen(x / step).floor() * step)
}

/// The next multiple above or below. The sign of the step does not count.
pub(super) fn next(x: f64, step: f64, up: bool) -> f64 {
    if step == 0.0 {
        return 0.0;
    }
    let quotient = fifteen(x / step.abs());
    let whole = if up {
        quotient.ceil()
    } else {
        quotient.floor()
    };
    whole * step.abs()
}

pub(super) fn multiple(x: f64, step: f64) -> Scalar<f64> {
    if x == 0.0 || step == 0.0 {
        return Ok(0.0);
    }
    if (x > 0.0) != (step > 0.0) {
        return Err(invalid());
    }
    Ok((fifteen(x) / step + 0.5).floor() * step)
}
