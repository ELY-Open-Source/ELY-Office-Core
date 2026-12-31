//! Comparisons of whole number columns. Reads and results equal the cell-by-cell pass.
use super::{
    Accumulator, Binary, Conditional, Criterion, Engine, Series, Value, index::Signature, scalar,
    size,
};
use crate::eval::scans::{Cost, Scans};
use eoc_render::simd::{Band, Kernels, Masks, select};

const BLOCK: usize = 4096;
const WORDS: usize = BLOCK / 64;

/// Only values within 128 representable steps can share the target's 15-digit form.
fn band(target: f64) -> Band {
    let (mut low, mut high) = (target, target);
    if target != 0.0 {
        let bits = target.abs().to_bits();
        let near = f64::from_bits(bits.saturating_sub(128));
        let far = f64::from_bits((bits + 128).min(f64::MAX.to_bits()));
        (low, high) = if target < 0.0 {
            (-far, -near)
        } else {
            (near, far)
        };
    }
    Band { target, low, high }
}

impl Criterion {
    fn number(&self) -> Option<f64> {
        match self.expected {
            Value::Number(n) if !self.pattern => Some(n),
            _ => None,
        }
    }

    fn accepted(&self, kernels: &Kernels, values: &[f64], target: f64) -> [u64; WORDS] {
        let words = values.len().div_ceil(64);
        let (mut less, mut equal, mut near) = ([0; WORDS], [0; WORDS], [0; WORDS]);
        let out = Masks {
            less: &mut less[..words],
            equal: &mut equal[..words],
            near: &mut near[..words],
        };
        kernels.compare(values, band(target), out);
        std::array::from_fn(|word| {
            let mut rest = near[word];
            while rest != 0 {
                let bit = rest.trailing_zeros() as usize;
                if scalar::compare_numbers(values[word * 64 + bit], target).is_eq() {
                    less[word] &= !(1 << bit);
                    equal[word] |= 1 << bit;
                }
                rest &= rest - 1;
            }
            let (less, equal) = (less[word], equal[word]);
            match self.op {
                Binary::Equal => equal,
                Binary::NotEqual => !equal,
                Binary::Less => less,
                Binary::LessEqual => less | equal,
                Binary::Greater => !(less | equal),
                Binary::GreaterEqual => !less,
                _ => unreachable!(),
            }
        })
    }
}

impl Conditional {
    /// One dense column per input when every cell and criterion is a number at matching offsets.
    pub(super) fn columns(
        &self,
        scans: &mut Scans,
        signature: &Signature,
        tests: &[Criterion],
    ) -> Option<Vec<&[f64]>> {
        if !signature.fixed() || tests.iter().any(|test| test.number().is_none()) {
            return None;
        }
        let mut sources = Vec::with_capacity(self.inputs.len());
        for input in &self.inputs {
            let Series::Indexed { data, .. } = input else {
                return None;
            };
            sources.push(data);
        }
        let first = sources.first()?;
        if !sources.iter().all(|source| source.aligned(first)) {
            return None;
        }
        sources.into_iter().map(|s| scans.numbers(s)).collect()
    }

    /// None means cancellation or a numeric error, which the cell-by-cell pass reports in order.
    pub(super) fn filter(
        &self,
        engine: &Engine<'_>,
        columns: &[&[f64]],
        tests: &[Criterion],
    ) -> Option<(Accumulator, Cost)> {
        let kernels = Kernels::active();
        let length = columns.first()?.len();
        let mut acc = Accumulator::new(self.function);
        let mut cost = Cost::default();
        if self.result.is_none() {
            let blank = |test: &Criterion| test.test(&Value::Blank, self.average_ifs, |_| Ok(()));
            if tests.iter().all(|test| blank(test) == Ok(true)) {
                acc.count += size(self.inputs[0].shape()) - length as u64;
            }
        }
        let mut selected = Vec::new();
        for start in (0..length).step_by(BLOCK) {
            engine.checkpoint().ok()?;
            let range = start..length.min(start + BLOCK);
            let words = range.len().div_ceil(64);
            let mut mask = [u64::MAX; WORDS];
            if !range.len().is_multiple_of(64) {
                mask[words - 1] = (1 << (range.len() % 64)) - 1;
            }
            let mask = &mut mask[..words];
            let mut passed = range.len();
            for (index, ((column, _), test)) in self.tests.iter().zip(tests).enumerate() {
                if self.tests[..index]
                    .iter()
                    .all(|earlier| earlier.0 != *column)
                {
                    cost.reads += passed;
                }
                let values = &columns[*column][range.clone()];
                let accepted = test.accepted(&kernels, values, test.number()?);
                kernels.intersect(mask, &accepted[..words]);
                passed = kernels.count(mask) as usize;
            }
            let Some(result) = self.result else {
                acc.count += passed as u64;
                continue;
            };
            if self.tests.iter().all(|test| test.0 != result) {
                cost.reads += passed;
            }
            selected.clear();
            select(&columns[result][range], mask, &mut selected);
            acc.extend(&kernels, &selected).ok()?;
        }
        Some((acc, cost))
    }
}
