use crate::Scalar;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BinRule {
    /// Scott's rule, rounded to two digits.
    #[default]
    Automatic,
    Width(Scalar),
    /// Includes the bins beyond the limits.
    Count(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BinLimit {
    /// Three standard deviations from the mean.
    Automatic,
    At(Scalar),
}

/// How a histogram groups its values.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Binning {
    pub rule: BinRule,
    /// Bins contain their lower end instead of their upper one.
    pub closed_left: bool,
    pub underflow: Option<BinLimit>,
    pub overflow: Option<BinLimit>,
}

impl Binning {
    pub(super) fn valid(&self) -> bool {
        let crossed = match (self.underflow, self.overflow) {
            (Some(BinLimit::At(low)), Some(BinLimit::At(high))) => low.get() >= high.get(),
            _ => false,
        };
        let rule = match self.rule {
            BinRule::Automatic => true,
            BinRule::Width(width) => width.get() > 0.,
            BinRule::Count(count) => count > 0,
        };
        rule && !crossed
    }
}

/// An open end has no number.
#[derive(Clone, Debug, PartialEq)]
pub struct Bin {
    pub low: Option<f64>,
    pub high: Option<f64>,
    pub low_closed: bool,
    pub high_closed: bool,
    /// Places of its values in the source.
    pub points: Vec<u32>,
}

/// More bins than this cannot be told apart and would only use memory.
const MAX_BINS: f64 = 65_536.;

fn deviation(values: &[f64], mean: f64) -> f64 {
    let sum: f64 = values.iter().map(|v| (v - mean).powi(2)).sum();
    (sum / (values.len() - 1) as f64).sqrt()
}

fn automatic_width(count: usize, deviation: f64) -> f64 {
    let width = 3.5 * deviation / (count as f64).cbrt();
    if width.is_nan() || width <= 0. {
        return 5.;
    }
    let scale = 10f64.powi(1 - width.log10().floor() as i32);
    (width * scale).round() / scale
}

/// Groups the numbers, whose gaps keep their places. None when the bins cannot be told apart.
pub fn bins(values: &[Option<f64>], how: &Binning) -> Option<Vec<Bin>> {
    let found: Vec<f64> = values.iter().flatten().copied().collect();
    if found.is_empty() {
        return Some(Vec::new());
    }
    let low = found.iter().copied().fold(f64::INFINITY, f64::min);
    let high = found.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mean = found.iter().sum::<f64>() / found.len() as f64;
    let spread = if found.len() > 1 {
        deviation(&found, mean)
    } else {
        0.
    };
    // A limit that no value lies beyond has no bin.
    let limit = |limit: Option<BinLimit>, side: f64| {
        limit
            .map(|limit| match limit {
                BinLimit::Automatic => mean + side * 3. * spread,
                BinLimit::At(value) => value.get(),
            })
            .filter(|at| (low..high).contains(at))
    };
    let (under, over) = (limit(how.underflow, -1.), limit(how.overflow, 1.));
    if under.zip(over).is_some_and(|(under, over)| under >= over) {
        return None;
    }
    let (start, end) = (under.unwrap_or(low), over.unwrap_or(high));
    let limits = usize::from(under.is_some()) + usize::from(over.is_some());
    let (width, count) = match how.rule {
        BinRule::Count(count) => {
            let inner = (count as usize).saturating_sub(limits);
            let inner = if limits == 0 { inner.max(1) } else { inner };
            ((end - start) / inner as f64, inner as f64)
        }
        rule => {
            let width = match rule {
                BinRule::Width(width) => width.get(),
                _ => automatic_width(found.len(), spread),
            };
            (width, ((end - start) / width).ceil().max(1.))
        }
    };
    if count > 0. && !(width >= 0. && width.is_finite()) || !(0. ..=MAX_BINS).contains(&count) {
        return None;
    }
    let count = count as usize;
    let mut result = Vec::with_capacity(count + limits);
    let right = !how.closed_left;
    if let Some(at) = under {
        result.push(Bin {
            low: None,
            high: Some(at),
            low_closed: false,
            high_closed: right,
            points: Vec::new(),
        });
    }
    let edge = |index: usize| match over {
        Some(at) if index == count => at,
        _ => start + index as f64 * width,
    };
    for index in 0..count {
        result.push(Bin {
            low: Some(edge(index)),
            high: Some(edge(index + 1)),
            low_closed: !right || index == 0 && under.is_none(),
            high_closed: right || index + 1 == count && over.is_none(),
            points: Vec::new(),
        });
    }
    if let Some(at) = over {
        result.push(Bin {
            low: Some(at),
            high: None,
            low_closed: !right,
            high_closed: false,
            points: Vec::new(),
        });
    }
    let last = result.len() - 1;
    for (index, value) in values.iter().enumerate() {
        let Some(value) = *value else { continue };
        // Rounding can leave the largest value above the last edge.
        let place = result[..last].partition_point(|bin| {
            bin.high
                .is_some_and(|high| if right { value > high } else { value >= high })
        });
        result[place].points.push(index as u32);
    }
    Some(result)
}
