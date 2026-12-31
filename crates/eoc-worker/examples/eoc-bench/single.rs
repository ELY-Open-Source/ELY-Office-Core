//! Comparisons of one build with itself where exactly one setting differs.
use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::manifest::Variable;
use crate::sampling::Side;
use crate::stats::Comparison;
use crate::verdict::{Finding, Gap, Status, UNCERTAINTY};

/// Required reduction of the operator's and the whole task's median.
pub const OPERATOR_LIMIT: f64 = 0.90;
pub const TASK_LIMIT: f64 = 0.98;

/// What each side reported having used for the varied setting.
#[derive(Clone, Debug, Default)]
pub struct Paths([BTreeSet<String>; 2]);

impl Paths {
    pub fn add(&mut self, side: Side, vary: &Variable, path: &Map<String, Value>) {
        let used = path.get(&vary.key).map_or(String::new(), Value::to_string);
        self.0[usize::from(side == Side::Baseline)].insert(used);
    }

    /// Without two different recorded paths a faster side proves nothing about the setting.
    pub fn distinct(&self) -> bool {
        let [a, b] = &self.0;
        !a.is_empty() && !b.is_empty() && a.is_disjoint(b) && !a.contains("") && !b.contains("")
    }

    pub fn confirm(&self, finding: Finding) -> Finding {
        if self.distinct() || finding.status() != Some(Status::Pass) {
            finding
        } else {
            Finding::Insufficient(Gap::SamePath)
        }
    }
}

/// Whether hand-written assembly may become the default over the best Rust version.
pub fn accelerates(operator: Option<&Comparison>, task: Option<&Comparison>) -> Status {
    let (Some(operator), Some(task)) = (operator, task) else {
        return Status::Unverified;
    };
    if operator.p50.ratio > OPERATOR_LIMIT || task.p50.ratio > TASK_LIMIT || task.p95.ratio > 1. {
        Status::Fail
    } else if operator.p50.upper >= 1. || task.p50.upper >= 1. || task.p95.upper > UNCERTAINTY {
        Status::Unverified
    } else {
        Status::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::{Bound, Quantiles};
    use serde_json::json;

    fn paths(a: &[Value], b: &[Value]) -> Paths {
        let vary = Variable {
            key: "parallelism".into(),
            candidate: Value::Null,
            baseline: json!(1),
        };
        let mut result = Paths::default();
        for (side, values) in [(Side::Candidate, a), (Side::Baseline, b)] {
            for value in values {
                let path = json!({"parallelism": value});
                result.add(side, &vary, path.as_object().unwrap());
            }
        }
        result
    }

    #[test]
    fn a_gain_needs_two_different_recorded_paths() {
        let real = paths(&[json!(8), json!(7)], &[json!(1)]);
        assert_eq!(real.confirm(Finding::Leads), Finding::Leads);
        // The default fell back to one thread at least once.
        let mixed = paths(&[json!(8), json!(1)], &[json!(1)]);
        let gap = Finding::Insufficient(Gap::SamePath);
        assert_eq!(mixed.confirm(Finding::Leads), gap);
        assert_eq!(mixed.confirm(Finding::Regressed), Finding::Regressed);
        assert_eq!(paths(&[], &[json!(1)]).confirm(Finding::Leads), gap);
        let vary = Variable {
            key: "gpu".into(),
            candidate: json!(true),
            baseline: json!(false),
        };
        let mut silent = Paths::default();
        silent.add(Side::Candidate, &vary, &Map::new());
        silent.add(Side::Baseline, &vary, &Map::new());
        assert!(!silent.distinct());
    }

    fn comparison(p50: (f64, f64), p95: (f64, f64)) -> Comparison {
        let side = Quantiles { p50: 1., p95: 1. };
        let bound = |(ratio, upper)| Bound { ratio, upper };
        Comparison {
            a: side,
            b: side,
            p50: bound(p50),
            p95: bound(p95),
            p95_replicates: Vec::new(),
        }
    }

    #[test]
    fn assembly_needs_ten_and_two_percent_with_certain_gains() {
        let check = |operator, task| accelerates(Some(&operator), Some(&task));
        let fast = || comparison((0.9, 0.99), (2., 2.));
        let task = || comparison((0.98, 0.999), (1., 1.03));
        assert_eq!(check(fast(), task()), Status::Pass);
        let slow = comparison((0.901, 0.95), (1., 1.));
        assert_eq!(check(slow, task()), Status::Fail);
        assert_eq!(
            check(fast(), comparison((0.981, 0.99), (1., 1.))),
            Status::Fail
        );
        assert_eq!(
            check(fast(), comparison((0.9, 0.95), (1.001, 1.01))),
            Status::Fail
        );
        assert_eq!(
            check(comparison((0.8, 1.), (1., 1.)), task()),
            Status::Unverified
        );
        assert_eq!(
            check(fast(), comparison((0.9, 0.95), (1., 1.04))),
            Status::Unverified
        );
        assert_eq!(accelerates(None, Some(&task())), Status::Unverified);
    }
}
