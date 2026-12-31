use std::collections::{BTreeMap, BTreeSet};

use crate::random::Random;

pub const RESAMPLES: usize = 10_000;
/// Cumulative weights are sums of binary fractions, so a quantile boundary needs a rounding margin.
const MARGIN: f64 = 1e-9;

/// Every event one round produced on each side, kept together because the round is the sampling unit.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub a: Vec<f64>,
    pub b: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileSample {
    pub family: String,
    pub file: String,
    pub pairs: Vec<Pair>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Lower is better, as for elapsed time and peak memory.
    CandidateOverBaseline,
    /// Higher is better, so the ratio is inverted and still wins below one.
    BaselineOverCandidate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    NoData,
    InvalidValue,
    DuplicateFile,
    ZeroDenominator,
    TooFewResamples,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quantiles {
    pub p50: f64,
    pub p95: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bound {
    pub ratio: f64,
    /// One-sided 95 percent upper confidence bound.
    pub upper: f64,
}

/// Paired ratios. The replicates keep their order so that scenarios can be combined draw by draw.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub a: Quantiles,
    pub b: Quantiles,
    pub p50: Bound,
    pub p95: Bound,
    pub p95_replicates: Vec<f64>,
}

/// The first value whose cumulative weight reaches the share. Weights must sum to one.
fn reach(sorted: &[(f64, usize)], weights: &[f64], shares: [f64; 2]) -> Option<[f64; 2]> {
    let mut found = [None; 2];
    let mut total = 0.;
    for &(value, slot) in sorted {
        total += weights[slot];
        for (result, share) in found.iter_mut().zip(shares) {
            if result.is_none() && total + MARGIN >= share {
                *result = Some(value);
            }
        }
        if found[1].is_some() {
            break;
        }
    }
    Some([found[0]?, found[1]?])
}

struct Side {
    sorted: Vec<(f64, usize)>,
    events: Vec<usize>,
}

impl Side {
    fn new<'a>(rounds: impl Iterator<Item = &'a [f64]>) -> Result<Self, Fault> {
        let mut sorted = Vec::new();
        let mut events = Vec::new();
        for (slot, values) in rounds.enumerate() {
            if values.is_empty() {
                return Err(Fault::NoData);
            }
            if values.iter().any(|v| !v.is_finite() || *v < 0.) {
                return Err(Fault::InvalidValue);
            }
            events.push(values.len());
            sorted.extend(values.iter().map(|&v| (v, slot)));
        }
        sorted.sort_unstable_by(|x, y| x.0.total_cmp(&y.0));
        Ok(Self { sorted, events })
    }

    fn quantiles(&self, rounds: &[f64], scratch: &mut Vec<f64>) -> Result<Quantiles, Fault> {
        scratch.clear();
        scratch.extend(rounds.iter().zip(&self.events).map(|(w, &n)| w / n as f64));
        let [p50, p95] = reach(&self.sorted, scratch, [0.5, 0.95]).ok_or(Fault::NoData)?;
        Ok(Quantiles { p50, p95 })
    }
}

/// Files share a total weight of one and the rounds of a file share that file's weight.
pub fn distribution(files: &[Vec<Vec<f64>>]) -> Result<Quantiles, Fault> {
    if files.is_empty() || files.iter().any(Vec::is_empty) {
        return Err(Fault::NoData);
    }
    let side = Side::new(files.iter().flatten().map(Vec::as_slice))?;
    let mut weights = Vec::new();
    for file in files {
        let share = 1. / (files.len() * file.len()) as f64;
        weights.extend(std::iter::repeat_n(share, file.len()));
    }
    side.quantiles(&weights, &mut Vec::new())
}

fn divide(a: f64, b: f64, direction: Direction) -> Result<f64, Fault> {
    let (top, bottom) = match direction {
        Direction::CandidateOverBaseline => (a, b),
        Direction::BaselineOverCandidate => (b, a),
    };
    if top <= 0. || bottom <= 0. {
        return Err(Fault::ZeroDenominator);
    }
    Ok(top / bottom)
}

pub fn upper_bound(replicates: &[f64]) -> Result<f64, Fault> {
    if replicates.len() < RESAMPLES {
        return Err(Fault::TooFewResamples);
    }
    let mut sorted = replicates.to_vec();
    sorted.sort_unstable_by(f64::total_cmp);
    Ok(sorted[(sorted.len() * 95).div_ceil(100) - 1])
}

/// FNV-1a over separated parts. Its definition is fixed, unlike the standard library's hasher.
pub fn fingerprint<'a>(parts: impl IntoIterator<Item = &'a str>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for part in parts {
        for &byte in part.as_bytes().iter().chain(&[0]) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Resamples families, then files within a family, then whole pairs within a file.
pub fn compare(
    files: &[FileSample],
    direction: Direction,
    seed: u64,
    scenario: u64,
    resamples: usize,
) -> Result<Comparison, Fault> {
    if resamples < RESAMPLES {
        return Err(Fault::TooFewResamples);
    }
    if files.is_empty() || files.iter().any(|f| f.pairs.is_empty()) {
        return Err(Fault::NoData);
    }
    let mut families = BTreeMap::<&str, Vec<&FileSample>>::new();
    for file in files {
        families.entry(&file.family).or_default().push(file);
    }
    let mut names = BTreeSet::new();
    if files.iter().any(|f| !names.insert(&f.file)) {
        return Err(Fault::DuplicateFile);
    }
    for group in families.values_mut() {
        group.sort_unstable_by(|x, y| x.file.cmp(&y.file));
    }
    let ordered: Vec<_> = families.values().flatten().copied().collect();
    let side = |pick: fn(&Pair) -> &Vec<f64>| {
        Side::new(
            ordered
                .iter()
                .flat_map(|f| f.pairs.iter().map(move |p| pick(p).as_slice())),
        )
    };
    let (a, b) = (side(|p| &p.a)?, side(|p| &p.b)?);

    let mut weights = Vec::new();
    // Each family lists its files as the first slot and the number of rounds.
    let mut spans = Vec::new();
    for group in families.values() {
        let mut members = Vec::new();
        for file in group {
            members.push((weights.len(), file.pairs.len()));
            let share = 1. / (ordered.len() * file.pairs.len()) as f64;
            weights.extend(std::iter::repeat_n(share, file.pairs.len()));
        }
        spans.push(members);
    }
    let mut scratch = Vec::new();
    let point_a = a.quantiles(&weights, &mut scratch)?;
    let point_b = b.quantiles(&weights, &mut scratch)?;
    let ratio50 = divide(point_a.p50, point_b.p50, direction)?;
    let ratio95 = divide(point_a.p95, point_b.p95, direction)?;

    // Scenarios over the same corpus draw the same families and files, preserving their correlation.
    let key = fingerprint(families.iter().flat_map(|(&family, files)| {
        ["\u{1}", family]
            .into_iter()
            .chain(files.iter().map(|f| f.file.as_str()))
    }));
    let mut p50 = Vec::with_capacity(resamples);
    let mut p95 = Vec::with_capacity(resamples);
    let mut drawn = Vec::new();
    for replicate in 0..resamples as u64 {
        let mut source = Random::stream(seed, &[0, key, replicate]);
        drawn.clear();
        for _ in 0..spans.len() {
            let family = &spans[source.below(spans.len())];
            for _ in 0..family.len() {
                drawn.push(family[source.below(family.len())]);
            }
        }
        let mut rounds = Random::stream(seed, &[1, scenario, replicate]);
        weights.fill(0.);
        for &(first, count) in &drawn {
            let share = 1. / (drawn.len() * count) as f64;
            for _ in 0..count {
                weights[first + rounds.below(count)] += share;
            }
        }
        let next_a = a.quantiles(&weights, &mut scratch)?;
        let next_b = b.quantiles(&weights, &mut scratch)?;
        p50.push(divide(next_a.p50, next_b.p50, direction)?);
        p95.push(divide(next_a.p95, next_b.p95, direction)?);
    }
    Ok(Comparison {
        a: point_a,
        b: point_b,
        p50: Bound {
            ratio: ratio50,
            upper: upper_bound(&p50)?,
        },
        p95: Bound {
            ratio: ratio95,
            upper: upper_bound(&p95)?,
        },
        p95_replicates: p95,
    })
}

/// A ratio with its replicates, or an exact tie that contributes one to every draw.
#[derive(Clone, Copy)]
pub struct Term<'a> {
    pub ratio: f64,
    pub replicates: Option<&'a [f64]>,
}

/// Geometric mean of groups of terms. Each group has equal weight, as does each term within it.
pub fn combine(groups: &[Vec<Term<'_>>]) -> Result<Bound, Fault> {
    if groups.is_empty() || groups.iter().any(Vec::is_empty) {
        return Err(Fault::NoData);
    }
    let mean = |value: &dyn Fn(&Term<'_>) -> Result<f64, Fault>| -> Result<f64, Fault> {
        let mut total = 0.;
        for group in groups {
            let mut sum = 0.;
            for term in group {
                let ratio = value(term)?;
                if !ratio.is_finite() || ratio <= 0. {
                    return Err(Fault::InvalidValue);
                }
                sum += ratio.ln();
            }
            total += sum / group.len() as f64;
        }
        Ok((total / groups.len() as f64).exp())
    };
    let mut replicates = Vec::with_capacity(RESAMPLES);
    for i in 0..RESAMPLES {
        replicates.push(mean(&|term| match term.replicates {
            None => Ok(term.ratio),
            Some(list) => list.get(i).copied().ok_or(Fault::TooFewResamples),
        })?);
    }
    Ok(Bound {
        ratio: mean(&|term| Ok(term.ratio))?,
        upper: upper_bound(&replicates)?,
    })
}

#[cfg(test)]
mod tests;
