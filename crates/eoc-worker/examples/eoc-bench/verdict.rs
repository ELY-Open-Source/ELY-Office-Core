use std::collections::{BTreeMap, BTreeSet};

use crate::operation::{Artifact, Category, Operation, Pass, State, keyed};
use crate::stats::{
    Bound, Comparison, Direction, Fault, FileSample, Quantiles, RESAMPLES, Term, combine, compare,
    distribution, fingerprint,
};

pub const UNCERTAINTY: f64 = 1.03;
pub const OVERALL_LIMIT: f64 = 0.80;
pub const FIRST_SCREEN_LIMIT: f64 = 0.85;
pub const MEMORY_LIMIT: f64 = 0.90;
pub const TAIL_PAIRS: usize = 100;
pub const MEDIAN_PAIRS: usize = 30;

keyed!(Metric {
    Time = "time",
    Memory = "memory",
    Throughput = "throughput",
});

keyed!(
    /// General scenarios must not be worse. Special ones must lead on their own.
    Rule {
        General = "general",
        Special = "special",
    }
);

/// Results are never averaged across any of these.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope {
    pub baseline: String,
    pub layer: String,
    pub app: String,
    pub platform: String,
    pub machine: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    pub id: String,
    pub scope: Scope,
    pub format: String,
    pub load: String,
    pub operation: Operation,
    pub state: State,
    pub pass: Pass,
    pub metric: Metric,
    pub rule: Rule,
    pub first_screen: bool,
    /// Independent files fixed before the first round.
    pub files: usize,
    pub events: usize,
    /// Evidence registered before the freeze that the baseline has no such function.
    pub not_applicable: Option<String>,
}

impl Scenario {
    /// First opens after installing or restarting are compared by their median only.
    fn first_use(&self) -> bool {
        matches!(self.state, State::AfterInstall | State::AfterRestart)
    }

    pub fn pairs(&self) -> usize {
        if self.metric == Metric::Throughput || self.first_use() {
            MEDIAN_PAIRS
        } else {
            TAIL_PAIRS
        }
    }

    pub fn pairs_per_file(&self) -> usize {
        self.pairs().div_ceil(self.files.max(1))
    }

    fn direction(&self) -> Direction {
        if self.metric == Metric::Throughput {
            Direction::BaselineOverCandidate
        } else {
            Direction::CandidateOverBaseline
        }
    }

    /// Each judged bound with its rule and the quantiles of both sides behind it.
    fn bounds(&self, comparison: &Comparison) -> Vec<(Bound, Rule, [f64; 2])> {
        let Comparison { a, b, .. } = comparison;
        let middle = (comparison.p50, self.rule, [a.p50, b.p50]);
        let tail = (comparison.p95, self.rule, [a.p95, b.p95]);
        match self.metric {
            Metric::Memory => vec![tail],
            Metric::Throughput => vec![middle],
            Metric::Time if self.first_use() => vec![middle],
            // A special scenario has to lead in P95 only.
            Metric::Time => vec![(middle.0, Rule::General, middle.2), tail],
        }
    }
}

/// Presented frames per response, with each side's quality results from the same rounds.
#[derive(Clone, Debug)]
pub struct Frames {
    pub files: Vec<FileSample>,
    pub within_budget: [bool; 2],
    pub dropped: [f64; 2],
    pub timed_out: [f64; 2],
}

#[derive(Clone, Debug)]
pub struct Evidence {
    pub files: Vec<FileSample>,
    pub original_pairs: usize,
    pub original_valid: usize,
    pub candidate_failures: usize,
    pub artifacts: BTreeSet<Artifact>,
    /// Largest absolute error of one observation on each side, in the metric's unit.
    pub error: [f64; 2],
    pub frames: Option<Frames>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Pass,
    Unverified,
    Fail,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The same words as scripts/check_acceptance.py.
        f.write_str(match self {
            Self::Pass => "通过",
            Self::Unverified => "未验证",
            Self::Fail => "未通过",
        })
    }
}

keyed!(Gap {
    Missing = "missing",
    Unranked = "unranked",
    Coverage = "coverage",
    Files = "files",
    Pairs = "pairs",
    Events = "events",
    Artifact = "artifact",
    Uncalibrated = "uncalibrated",
    Value = "value",
    ZeroDenominator = "zero_denominator",
    Resamples = "resamples",
    /// The measurement error could change the conclusion, which includes every tie.
    Unresolved = "unresolved",
    WideBound = "wide_bound",
    SameFrame = "same_frame",
    /// Both sides of a same-build comparison took the same path, or did not record it.
    SamePath = "same_path",
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Leads,
    SameFrame,
    NotWorse,
    Regressed,
    CandidateFailed,
    Insufficient(Gap),
    NotComparable,
}

impl Finding {
    /// None leaves the scenario out of the denominator.
    pub fn status(self) -> Option<Status> {
        match self {
            Self::Leads | Self::SameFrame | Self::NotWorse => Some(Status::Pass),
            Self::Insufficient(_) => Some(Status::Unverified),
            Self::Regressed | Self::CandidateFailed => Some(Status::Fail),
            Self::NotComparable => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Leads => "leads",
            Self::SameFrame => "same_frame",
            Self::NotWorse => "not_worse",
            Self::Regressed => "regressed",
            Self::CandidateFailed => "candidate_failed",
            Self::Insufficient(_) => "insufficient",
            Self::NotComparable => "not_comparable",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Judgement {
    pub finding: Finding,
    pub comparison: Option<Comparison>,
    pub original_pairs: usize,
    pub original_valid: usize,
}

fn covered(valid: usize, total: usize, percent: usize) -> bool {
    total > 0 && valid * 100 >= total * percent
}

fn sampling_gap(scenario: &Scenario, evidence: &Evidence) -> Option<Gap> {
    if evidence.original_pairs == 0 {
        return Some(Gap::Missing);
    }
    if !scenario.operation.ranked() {
        return Some(Gap::Unranked);
    }
    if !covered(evidence.original_valid, evidence.original_pairs, 90) {
        return Some(Gap::Coverage);
    }
    if evidence.artifacts.len() != 1 {
        return Some(Gap::Artifact);
    }
    if scenario.files == 0 || evidence.files.len() != scenario.files {
        return Some(Gap::Files);
    }
    let per_file = scenario.pairs_per_file();
    if evidence.files.iter().any(|f| f.pairs.len() < per_file) {
        return Some(Gap::Pairs);
    }
    if evidence
        .files
        .iter()
        .flat_map(|f| &f.pairs)
        .any(|p| p.a.len().min(p.b.len()) < scenario.events)
    {
        return Some(Gap::Events);
    }
    None
}

fn same_frame(frames: &Frames) -> Result<bool, Fault> {
    let side = |pick: fn(&crate::stats::Pair) -> &Vec<f64>| {
        let files: Vec<Vec<Vec<f64>>> = frames
            .files
            .iter()
            .map(|f| f.pairs.iter().map(|p| pick(p).clone()).collect())
            .collect();
        distribution(&files)
    };
    Ok(side(|p| &p.a)? == side(|p| &p.b)?
        && frames.within_budget == [true; 2]
        && frames.dropped[0] <= frames.dropped[1]
        && frames.timed_out[0] <= frames.timed_out[1])
}

fn grade(bounds: &[(Bound, Rule)]) -> Finding {
    let exceeds = |(bound, rule): &(Bound, Rule)| match rule {
        Rule::General => bound.ratio > 1.,
        Rule::Special => bound.ratio >= 1.,
    };
    let uncertain = |(bound, rule): &(Bound, Rule)| match rule {
        Rule::General => bound.upper > UNCERTAINTY,
        Rule::Special => bound.upper >= 1.,
    };
    if bounds.iter().any(exceeds) {
        Finding::Regressed
    } else if bounds.iter().all(|(b, _)| b.ratio < 1. && b.upper < 1.) {
        Finding::Leads
    } else if bounds.iter().any(uncertain) {
        Finding::Insufficient(Gap::WideBound)
    } else {
        Finding::NotWorse
    }
}

/// The bound at both ends of the measurement error, or None when the error swallows a value.
fn shifted(bound: Bound, [top, bottom]: [f64; 2], error: [f64; 2]) -> Option<[Bound; 2]> {
    if top <= error[0] || bottom <= error[1] {
        return None;
    }
    let ends = [
        (top - error[0]) / (bottom + error[1]),
        (top + error[0]) / (bottom - error[1]),
    ];
    Some(ends.map(|ratio| Bound {
        ratio,
        upper: bound.upper * (ratio / bound.ratio),
    }))
}

fn resolve(scenario: &Scenario, evidence: &Evidence, comparison: &Comparison) -> Finding {
    if evidence.error.iter().any(|e| !e.is_finite() || *e <= 0.) {
        return Finding::Insufficient(Gap::Uncalibrated);
    }
    let mut points = Vec::new();
    let mut ends = [Vec::new(), Vec::new()];
    for (bound, rule, mut sides) in scenario.bounds(comparison) {
        let mut error = evidence.error;
        if scenario.direction() == Direction::BaselineOverCandidate {
            sides.reverse();
            error.reverse();
        }
        let Some([low, high]) = shifted(bound, sides, error) else {
            return Finding::Insufficient(Gap::Unresolved);
        };
        points.push((bound, rule));
        ends[0].push((low, rule));
        ends[1].push((high, rule));
    }
    let finding = grade(&points);
    if matches!(finding, Finding::Insufficient(_)) {
        return finding;
    }
    let possible = ends.map(|end| grade(&end));
    if possible == [finding; 2] {
        finding
    } else if possible
        .iter()
        .chain([&finding])
        .all(|f| f.status() == Some(Status::Pass))
    {
        Finding::NotWorse
    } else {
        Finding::Insufficient(Gap::Unresolved)
    }
}

pub fn judge(scenario: &Scenario, evidence: &Evidence, seed: u64) -> Judgement {
    let result = |finding, comparison| Judgement {
        finding,
        comparison,
        original_pairs: evidence.original_pairs,
        original_valid: evidence.original_valid,
    };
    if scenario.not_applicable.is_some() {
        return result(Finding::NotComparable, None);
    }
    if evidence.candidate_failures > 0 {
        return result(Finding::CandidateFailed, None);
    }
    let gap = sampling_gap(scenario, evidence);
    // Too few pairs still describe what was measured. They never support a conclusion.
    let few = gap == Some(Gap::Pairs) && evidence.files.iter().all(|f| !f.pairs.is_empty());
    if let Some(gap) = gap.filter(|_| !few) {
        return result(Finding::Insufficient(gap), None);
    }
    let comparison = match compare(
        &evidence.files,
        scenario.direction(),
        seed,
        fingerprint([scenario.id.as_str()]),
        RESAMPLES,
    ) {
        Ok(comparison) => comparison,
        Err(fault) => {
            let gap = match fault {
                Fault::NoData => Gap::Missing,
                Fault::InvalidValue => Gap::Value,
                Fault::DuplicateFile => Gap::Files,
                Fault::ZeroDenominator => Gap::ZeroDenominator,
                Fault::TooFewResamples => Gap::Resamples,
            };
            return result(Finding::Insufficient(gap), None);
        }
    };
    if few {
        return result(Finding::Insufficient(Gap::Pairs), Some(comparison));
    }
    let finding = match &evidence.frames {
        Some(frames)
            if scenario.metric == Metric::Time
                && scenario.operation.refresh_limited()
                && same_frame(frames) == Ok(true) =>
        {
            if scenario.rule == Rule::Special {
                Finding::Insufficient(Gap::SameFrame)
            } else {
                Finding::SameFrame
            }
        }
        _ => resolve(scenario, evidence, &comparison),
    };
    result(finding, Some(comparison))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Group {
    pub bound: Option<Bound>,
    pub status: Status,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub scope: Scope,
    pub categories: BTreeMap<Category, Group>,
    pub overall: Option<Group>,
    pub first_screen: Option<Group>,
    pub memory: Option<Group>,
    /// Batch, scrolling and presentation capacity are each judged on their own.
    pub throughput: BTreeMap<String, Group>,
    pub every_scenario_leads: bool,
    pub pairs_covered: bool,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportError {
    MixedScope,
    DuplicateScenario,
    NothingRequired,
}

fn group(
    judged: &[(&Scenario, Option<&Judgement>)],
    categories: bool,
    passes: impl Fn(Bound) -> Status,
) -> Option<Group> {
    if judged.is_empty() {
        return None;
    }
    let mut terms = BTreeMap::<Option<Category>, Vec<Term<'_>>>::new();
    for (scenario, judgement) in judged {
        // Only tail scenarios reach this point, so P95 is always the judged quantile.
        let term = match judgement {
            Some(Judgement {
                finding: Finding::SameFrame,
                ..
            }) => Term {
                ratio: 1.,
                replicates: None,
            },
            Some(Judgement {
                finding: Finding::Leads | Finding::NotWorse | Finding::Regressed,
                comparison: Some(comparison),
                ..
            }) => Term {
                ratio: comparison.p95.ratio,
                replicates: Some(&comparison.p95_replicates),
            },
            _ => {
                return Some(Group {
                    bound: None,
                    status: Status::Unverified,
                });
            }
        };
        terms
            .entry(categories.then(|| scenario.operation.category()))
            .or_default()
            .push(term);
    }
    let bound = combine(&terms.into_values().collect::<Vec<_>>()).ok();
    Some(Group {
        bound,
        status: bound.map_or(Status::Unverified, passes),
    })
}

fn leading(bound: Bound) -> Status {
    if bound.ratio >= 1. {
        Status::Fail
    } else if bound.upper >= 1. {
        Status::Unverified
    } else {
        Status::Pass
    }
}

fn at_most(limit: f64) -> impl Fn(Bound) -> Status {
    move |bound| {
        if bound.ratio <= limit {
            Status::Pass
        } else {
            Status::Fail
        }
    }
}

/// Every scenario registered before the freeze must appear, or the result stays unverified.
pub fn application(
    required: &[Scenario],
    results: &BTreeMap<String, Judgement>,
) -> Result<Report, ReportError> {
    let scope = &required.first().ok_or(ReportError::NothingRequired)?.scope;
    if required.iter().any(|s| s.scope != *scope) {
        return Err(ReportError::MixedScope);
    }
    let ids: BTreeSet<_> = required.iter().map(|s| &s.id).collect();
    if ids.len() != required.len() {
        return Err(ReportError::DuplicateScenario);
    }
    let judged: Vec<_> = required
        .iter()
        .filter(|s| s.operation.ranked() && s.not_applicable.is_none())
        .map(|s| (s, results.get(&s.id)))
        .collect();
    let select = |keep: &dyn Fn(&Scenario) -> bool| -> Vec<_> {
        judged.iter().filter(|(s, _)| keep(s)).copied().collect()
    };
    let tail = |s: &Scenario| s.metric == Metric::Time && !s.first_use();

    let times = select(&tail);
    let mut categories = BTreeMap::new();
    for category in times.iter().map(|(s, _)| s.operation.category()) {
        let members = select(&|s| tail(s) && s.operation.category() == category);
        if let Some(value) = group(&members, false, leading) {
            categories.insert(category, value);
        }
    }
    let overall = group(&times, true, at_most(OVERALL_LIMIT));
    let first_screen = group(
        &select(&|s| tail(s) && s.first_screen),
        false,
        at_most(FIRST_SCREEN_LIMIT),
    );
    let memory = group(&select(&|s| s.metric == Metric::Memory), false, |bound| {
        at_most(MEMORY_LIMIT)(bound).max(leading(bound))
    });
    let mut throughput = BTreeMap::new();
    for (scenario, judgement) in select(&|s| s.metric == Metric::Throughput) {
        let bound = judgement.and_then(|j| j.comparison.as_ref()).map(|c| c.p50);
        let status = match judgement.and_then(|j| j.finding.status()) {
            Some(Status::Pass) => bound.map_or(Status::Unverified, leading),
            Some(status) => status,
            None => Status::Unverified,
        };
        throughput.insert(scenario.id.clone(), Group { bound, status });
    }

    let original: usize = results.values().map(|j| j.original_pairs).sum();
    let valid: usize = results.values().map(|j| j.original_valid).sum();
    let pairs_covered = covered(valid, original, 95);
    let mut status = if pairs_covered && !judged.is_empty() {
        Status::Pass
    } else {
        Status::Unverified
    };
    for (_, judgement) in &judged {
        status = status.max(
            judgement
                .and_then(|j| j.finding.status())
                .unwrap_or(Status::Unverified),
        );
    }
    for value in categories
        .values()
        .chain(&overall)
        .chain(&first_screen)
        .chain(&memory)
        .chain(throughput.values())
    {
        status = status.max(value.status);
    }
    Ok(Report {
        scope: scope.clone(),
        categories,
        overall,
        first_screen,
        memory,
        throughput,
        every_scenario_leads: !judged.is_empty()
            && judged
                .iter()
                .all(|(_, j)| j.is_some_and(|j| j.finding == Finding::Leads)),
        pairs_covered,
        status,
    })
}

/// An absolute limit uses the candidate's original rounds, never the reruns.
pub fn budget(
    rounds: &[Vec<Vec<f64>>],
    failures: usize,
    limit: f64,
    error: f64,
) -> (Status, Option<f64>) {
    if failures > 0 {
        return (Status::Fail, None);
    }
    let count: usize = rounds.iter().map(Vec::len).sum();
    let Ok(Quantiles { p95, .. }) = distribution(rounds) else {
        return (Status::Unverified, None);
    };
    let status = if count < TAIL_PAIRS || !error.is_finite() || error <= 0. {
        Status::Unverified
    } else if p95 + error <= limit {
        Status::Pass
    } else if p95 - error > limit {
        Status::Fail
    } else {
        Status::Unverified
    };
    (status, Some(p95))
}

#[cfg(test)]
mod tests;
