use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepKind {
    Increase,
    Decrease,
    Total,
}

/// One bar of a waterfall chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub kind: StepKind,
    pub from: f64,
    pub to: f64,
}

/// A total starts at zero, shows its own value, and the next bar continues from there.
pub fn waterfall(values: &[Option<f64>], is_total: impl Fn(u32) -> bool) -> Vec<Option<Step>> {
    let mut level = 0.;
    let step = |(index, value): (usize, &Option<f64>)| {
        let value = (*value)?;
        let (kind, from) = if is_total(index as u32) {
            (StepKind::Total, 0.)
        } else if value < 0. {
            (StepKind::Decrease, level)
        } else {
            (StepKind::Increase, level)
        };
        level = from + value;
        Some(Step {
            kind,
            from,
            to: level,
        })
    };
    values.iter().enumerate().map(step).collect()
}

/// One category of a Pareto chart.
#[derive(Clone, Debug, PartialEq)]
pub struct ParetoBar {
    pub name: String,
    pub value: f64,
    /// Share of this bar and all before it, from 0 to 1.
    pub share: f64,
    /// Places of its values in the source.
    pub points: Vec<u32>,
}

/// Adds up equal names, largest sum first. Negative sums are left out.
pub fn pareto(names: &[Option<String>], values: &[Option<f64>]) -> Vec<ParetoBar> {
    let mut places = HashMap::new();
    let mut bars: Vec<ParetoBar> = Vec::new();
    for (index, (name, value)) in names.iter().zip(values).enumerate() {
        let name = name.as_deref().unwrap_or_default();
        let place = *places.entry(name).or_insert_with(|| {
            bars.push(ParetoBar {
                name: name.to_owned(),
                value: 0.,
                share: 0.,
                points: Vec::new(),
            });
            bars.len() - 1
        });
        bars[place].value += value.unwrap_or_default();
        bars[place].points.push(index as u32);
    }
    bars.retain(|bar| bar.value >= 0.);
    bars.sort_by(|a, b| b.value.total_cmp(&a.value));
    let whole: f64 = bars.iter().map(|bar| bar.value).sum();
    let mut sum = 0.;
    for bar in &mut bars {
        sum += bar.value;
        bar.share = if whole > 0. { sum / whole } else { 0. };
    }
    bars
}
