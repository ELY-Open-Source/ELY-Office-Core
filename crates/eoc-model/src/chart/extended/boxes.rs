//! Quartiles and whiskers of a box and whisker chart.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Quartiles {
    /// The median belongs to neither half.
    #[default]
    Exclusive,
    Inclusive,
}

/// Which parts of a box and whisker series are shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BoxParts {
    /// A line through the means of neighbouring boxes.
    pub mean_line: bool,
    pub mean_mark: bool,
    pub inner_points: bool,
    pub outliers: bool,
    pub quartiles: Quartiles,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoxSummary {
    /// Ends of the whiskers.
    pub low: f64,
    pub high: f64,
    pub first: f64,
    pub median: f64,
    pub third: f64,
    /// Of all values, outliers too.
    pub mean: f64,
    pub inner: Vec<f64>,
    pub outliers: Vec<f64>,
}

fn quantile(sorted: &[f64], part: f64, method: Quartiles) -> f64 {
    let count = sorted.len() as f64;
    let place = match method {
        Quartiles::Exclusive => part * (count + 1.) - 1.,
        Quartiles::Inclusive => part * (count - 1.),
    };
    let place = place.clamp(0., count - 1.);
    let index = place as usize;
    let next = sorted[(index + 1).min(sorted.len() - 1)];
    sorted[index] + (next - sorted[index]) * (place - index as f64)
}

/// None without a value.
pub fn summarize(values: &[f64], method: Quartiles) -> Option<BoxSummary> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    if sorted.is_empty() {
        return None;
    }
    let [first, median, third] = [0.25, 0.5, 0.75].map(|part| quantile(&sorted, part, method));
    let reach = (third - first) * 1.5;
    let near = first - reach..=third + reach;
    let (inner, outliers): (Vec<f64>, Vec<f64>) = sorted
        .iter()
        .copied()
        .partition(|value| near.contains(value));
    Some(BoxSummary {
        low: inner.first().copied().unwrap_or(first),
        high: inner.last().copied().unwrap_or(third),
        first,
        median,
        third,
        mean: sorted.iter().sum::<f64>() / sorted.len() as f64,
        inner,
        outliers,
    })
}
