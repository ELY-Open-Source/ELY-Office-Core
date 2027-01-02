//! Depreciation of an asset over its life.
use super::{divided, invalid};
use crate::eval::scalar::Scalar;

pub(super) fn straight(cost: f64, salvage: f64, life: f64) -> Scalar<f64> {
    divided(cost - salvage, life)
}

pub(super) fn digits(args: [f64; 4]) -> Scalar<f64> {
    let [cost, salvage, life, period] = args;
    if salvage < 0.0 || life <= 0.0 || period <= 0.0 || period > life {
        return Err(invalid());
    }
    divided(
        (cost - salvage) * (life - period + 1.0) * 2.0,
        life * (life + 1.0),
    )
}

/// DB: a fixed rate of three decimals, with a first year of some months.
pub(super) fn fixed(args: [f64; 5]) -> Scalar<f64> {
    let [cost, salvage, life, period, months] = args;
    if period <= 0.0 {
        return Err(invalid());
    }
    let (period, months) = (period.trunc().max(1.0), months.trunc());
    let last = if months < 12.0 { life + 1.0 } else { life };
    if cost < 0.0 || salvage < 0.0 || life <= 0.0 || period > last {
        return Err(invalid());
    }
    if !(1.0..=12.0).contains(&months) {
        return Err(invalid());
    }
    if cost == 0.0 {
        return Ok(0.0);
    }
    let rate = ((1.0 - (salvage / cost).powf(1.0 / life)) * 1000.0 + 0.5).floor() / 1000.0;
    let first = cost * rate * months / 12.0;
    if period == 1.0 && life >= 1.0 {
        return Ok(first);
    }
    let left = (cost - first) * (1.0 - rate).powf((period - 2.0).max(0.0));
    Ok(if period > life {
        left * rate * (12.0 - months) / 12.0
    } else {
        left * rate
    })
}

/// The declining balance of a whole period, which stops at the salvage value.
fn declining(left: f64, salvage: f64, rate: f64) -> f64 {
    (left * rate.min(1.0)).min(left - salvage)
}

pub(super) fn double(args: [f64; 5]) -> Scalar<f64> {
    let [cost, salvage, life, period, factor] = args;
    if cost < 0.0 || salvage < 0.0 || life <= 0.0 || factor <= 0.0 {
        return Err(invalid());
    }
    if period <= 0.0 || period > life {
        return Err(invalid());
    }
    let rate = (factor / life).min(1.0);
    let left = cost * (1.0 - rate).powf(period.max(1.0) - 1.0);
    Ok(declining(left, salvage, rate).max(0.0))
}

/// The depreciation in a span of time that starts now. The straight line takes over once it gives more.
fn written(
    mut left: f64,
    salvage: f64,
    mut life: f64,
    mut span: f64,
    rate: f64,
    keep: bool,
) -> f64 {
    let mut total = 0.0;
    while span > 0.0 {
        let amount = declining(left, salvage, rate);
        let line = (left - salvage) / life;
        if !keep && amount < left - salvage && line > amount {
            return total + line * span;
        }
        total += amount * span.min(1.0);
        left -= amount;
        life -= 1.0;
        span -= 1.0;
    }
    total
}

/// The value of the asset at a time. After the first period a part of one is limited as a whole.
fn book(cost: f64, salvage: f64, life: f64, until: f64, rate: f64) -> f64 {
    let whole = until.floor();
    let left = cost - written(cost, salvage, life, whole, rate, false);
    if until == whole {
        return left;
    }
    let rest = left - salvage;
    let mut amount = left * rate.min(1.0);
    if whole == 0.0 {
        amount = amount.min(rest);
    }
    if amount < rest {
        amount = amount.max(rest / (life - whole));
    }
    left - (amount * (until - whole)).min(rest)
}

/// The steps that one call of VDB takes.
pub(super) fn span(end: f64) -> usize {
    end.clamp(0.0, 1e12) as usize
}

pub(super) fn variable(args: [f64; 6], keep: bool) -> Scalar<f64> {
    let [cost, salvage, life, start, end, factor] = args;
    if cost < 0.0 || salvage < 0.0 || life <= 0.0 || factor < 0.0 {
        return Err(invalid());
    }
    if start < 0.0 || end < start || end > life {
        return Err(invalid());
    }
    if cost < salvage {
        return Ok(if start < 1.0 && !keep {
            (cost - salvage) * (end - start).min(1.0)
        } else {
            0.0
        });
    }
    let rate = factor / life;
    if keep {
        let until = |time: f64| written(cost, salvage, life, time, rate, true);
        return Ok(until(end) - until(start));
    }
    let left = book(cost, salvage, life, start, rate);
    Ok(written(
        left,
        salvage,
        life - start,
        end - start,
        rate,
        false,
    ))
}

/// An asset under the French rules: cost, salvage value, yearly rate and the part of the first year.
pub(super) struct Asset {
    pub cost: f64,
    pub salvage: f64,
    pub rate: f64,
    pub first: f64,
}

/// AMORLINC: equal amounts after the first one, until the salvage value is reached.
pub(super) fn french_line(asset: &Asset, period: f64) -> f64 {
    let yearly = asset.cost * asset.rate;
    let first = yearly * asset.first;
    let total = asset.cost - asset.salvage;
    let whole = ((total - first) / yearly).trunc();
    if period == 0.0 {
        first.min(total)
    } else if period <= whole {
        yearly
    } else if period == whole + 1.0 {
        (total - first - yearly * whole).max(0.0)
    } else {
        0.0
    }
}

/// AMORDEGRC: a raised rate, and two equal amounts for what is left at the end. Results are whole numbers.
pub(super) fn french_declining(asset: &Asset, period: f64) -> f64 {
    let Asset {
        cost,
        salvage,
        rate,
        first,
    } = *asset;
    if cost == salvage {
        return 0.0;
    }
    let life = 1.0 / rate;
    let raise = match life {
        _ if life <= 4.0 => 1.5,
        _ if life <= 6.0 => 2.0,
        _ => 2.5,
    };
    let round = |value: f64| (value + 0.5).floor();
    // Without a first part the first year is a whole one and the life one year shorter.
    let (share, mut count) = if first == 0.0 {
        (1.0, life.ceil() - 1.0)
    } else {
        (first, life.ceil())
    };
    let steady = count < 3.0;
    if steady {
        count = 4.0;
    }
    if period >= count {
        return 0.0;
    }
    let mut amount = (cost * (rate * raise * share)).min(cost - salvage);
    let mut left = cost - round(amount);
    for index in 1..=period as u64 {
        if left < salvage {
            return 0.0;
        }
        let index = index as f64;
        if steady || index < count - 2.0 {
            amount = left * raise * rate;
        } else if index == count - 2.0 {
            amount = left / 2.0;
        }
        left -= amount;
    }
    round(amount)
}
