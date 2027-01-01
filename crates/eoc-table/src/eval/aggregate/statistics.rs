use std::collections::HashMap;

use super::{Engine, EvalError, Function, Operand, Result, Value, scalar};

#[derive(Default)]
pub(super) struct Moments {
    origin: f64,
    scale: f64,
    mean: f64,
    squares: f64,
    raw: f64,
}

impl Moments {
    pub(super) fn record(&mut self, value: f64, count: u64) {
        self.raw += value * value;
        // Work on scaled differences from the first observation to preserve small spreads.
        if count == 0 {
            self.origin = value;
        }
        if value.abs() > self.scale {
            let factor = self.scale / value.abs();
            self.mean *= factor;
            self.squares *= factor * factor;
            self.scale = value.abs();
        }
        if self.scale == 0.0 {
            return;
        }
        let difference = value - self.origin;
        let offset = if difference.is_finite() {
            difference / self.scale
        } else {
            value / self.scale - self.origin / self.scale
        };
        let delta = offset - self.mean;
        self.mean += delta / (count + 1) as f64;
        self.squares += delta * (offset - self.mean);
    }

    pub(super) fn finish(&self, function: Function, count: u64) -> Value {
        use Function::*;
        // Excel gives up once the plain sum of squares overflows.
        if self.raw.is_infinite() {
            return scalar::error("#NUM!");
        }
        let lost = u64::from(matches!(function, SampleDeviation | SampleVariance));
        if count <= lost {
            return scalar::error("#DIV/0!");
        }
        let variance = self.squares / (count - lost) as f64;
        if matches!(function, SampleDeviation | PopulationDeviation) {
            scalar::number(variance.sqrt() * self.scale)
        } else {
            scalar::number(variance * self.scale * self.scale)
        }
    }
}

pub(super) fn permut(values: &[Value], culture: super::Culture) -> Value {
    let [n, k] = values else {
        return scalar::error("#VALUE!");
    };
    let n = match scalar::numeric(n, culture) {
        Ok(n) => n.trunc(),
        Err(e) => return e,
    };
    let k = match scalar::numeric(k, culture) {
        Ok(n) => n.trunc(),
        Err(e) => return e,
    };
    // Even the smallest product of 171 distinct positive integers exceeds binary64.
    if n < 0.0 || k < 0.0 || n < k || k > 170.0 {
        return scalar::error("#NUM!");
    }
    scalar::number((0..k as u32).fold(1.0, |total, i| total * (n - f64::from(i))))
}

fn rank(items: &[f64], code: u8, k: &Value, culture: super::Culture) -> Value {
    let mut k = match scalar::numeric(k, culture) {
        Ok(n) => n,
        Err(e) => return e,
    };
    let count = items.len();
    if count == 0 {
        return scalar::error("#NUM!");
    }
    if code == 14 || code == 15 {
        if k < 1.0 || k > count as f64 {
            return scalar::error("#NUM!");
        }
        let i = if code == 14 {
            count - k.ceil() as usize
        } else {
            k as usize - 1
        };
        return scalar::number(items[i]);
    }
    if code == 17 || code == 19 {
        k = k.trunc() / 4.0;
    }
    if !(0.0..=1.0).contains(&k) {
        return scalar::error("#NUM!");
    }
    let index = if code < 18 {
        (count - 1) as f64 * k
    } else {
        (count + 1) as f64 * k - 1.0
    };
    if !(0.0..=(count - 1) as f64).contains(&index) {
        return scalar::error("#NUM!");
    }
    let a = items[index.floor() as usize];
    let b = items[index.ceil() as usize];
    let fraction = index.fract();
    scalar::number(if a.is_sign_negative() == b.is_sign_negative() {
        a + (b - a) * fraction
    } else {
        a * (1.0 - fraction) + b * fraction
    })
}

pub(in crate::eval) fn ordered(
    engine: &mut Engine<'_>,
    function: Function,
    mut items: Vec<f64>,
    k: Option<Operand>,
    failure: Option<Value>,
) -> Result<Operand> {
    if let Some(error) = &failure
        && k.is_none()
    {
        return Ok(Operand::Scalar(error.clone()));
    }
    if function == Function::Mode {
        engine.charge(
            items
                .len()
                .checked_mul(4 * size_of::<u64>())
                .ok_or(EvalError::Limit)?,
        )?;
        let mut counts = HashMap::new();
        counts
            .try_reserve(items.len())
            .map_err(|_| EvalError::Limit)?;
        let mut most = 0;
        for n in &items {
            let next = counts.entry(n.to_bits()).or_insert(0_usize);
            *next += 1;
            most = most.max(*next);
        }
        if most <= 1 {
            return Ok(Operand::error("#N/A"));
        }
        let first = items
            .into_iter()
            .find(|n| counts[&n.to_bits()] == most)
            .ok_or(EvalError::Limit)?;
        return Ok(Operand::Scalar(scalar::number(first)));
    }
    items.sort_unstable_by(f64::total_cmp);
    if let Function::Rank(code) = function {
        let Some(k) = k else {
            return Ok(Operand::error("#VALUE!"));
        };
        let culture = engine.culture;
        return engine.map_scalars(vec![k], |v| {
            match (scalar::numeric(&v[0], culture), &failure) {
                (Ok(_), Some(error)) => error.clone(),
                _ => rank(&items, code, &v[0], culture),
            }
        });
    }
    if items.is_empty() {
        return Ok(Operand::error("#NUM!"));
    }
    let lower = items[(items.len() - 1) / 2];
    let upper = items[items.len() / 2];
    Ok(Operand::Scalar(scalar::number(lower.midpoint(upper))))
}
