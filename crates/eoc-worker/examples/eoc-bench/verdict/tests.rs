use super::*;
use crate::stats::Pair;

fn scenario(id: &str, operation: Operation) -> Scenario {
    Scenario {
        id: id.into(),
        scope: Scope {
            baseline: "B".into(),
            layer: "kernel".into(),
            app: "doc".into(),
            platform: "linux-x86_64".into(),
            machine: "1".into(),
        },
        format: "docx".into(),
        load: "D1".into(),
        operation,
        state: State::Prepared,
        pass: Pass::Repeated,
        metric: Metric::Time,
        rule: Rule::General,
        first_screen: false,
        files: 10,
        events: 1,
        not_applicable: None,
    }
}

/// Ten files with ten rounds each. Rounds differ so that quantiles are not degenerate.
fn evidence(candidate: impl Fn(usize, f64) -> f64) -> Evidence {
    let files = (0..10)
        .map(|file| FileSample {
            family: file.to_string(),
            file: file.to_string(),
            pairs: (0..10)
                .map(|round| {
                    let base = 100. + (file * 10 + round) as f64;
                    Pair {
                        a: vec![candidate(round, base)],
                        b: vec![base],
                    }
                })
                .collect(),
        })
        .collect();
    Evidence {
        files,
        original_pairs: 100,
        original_valid: 100,
        candidate_failures: 0,
        artifacts: BTreeSet::from([Artifact::Values]),
        error: [0.001; 2],
        frames: None,
    }
}

fn finding(scenario: &Scenario, evidence: &Evidence) -> Finding {
    judge(scenario, evidence, 5).finding
}

#[test]
fn a_clear_win_a_small_uncertain_loss_and_a_regression_are_distinguished() {
    let s = scenario("1", Operation::Save);
    assert_eq!(finding(&s, &evidence(|_, b| b * 0.7)), Finding::Leads);
    assert_eq!(finding(&s, &evidence(|_, b| b * 1.02)), Finding::Regressed);
    // The point estimates stay below one while rare slow rounds lift only the bound.
    let mixed = evidence(|round, b| if round == 0 { b * 1.02 } else { b * 0.995 });
    let result = judge(&s, &mixed, 5);
    let comparison = result.comparison.unwrap();
    assert!(comparison.p95.ratio < 1. && comparison.p95.upper > 1.);
    assert_eq!(result.finding, Finding::NotWorse);
}

#[test]
fn ties_are_unverified_and_never_pass() {
    let tie = evidence(|_, b| b);
    for rule in [Rule::General, Rule::Special] {
        let s = Scenario {
            rule,
            ..scenario("1", Operation::Save)
        };
        let result = finding(&s, &tie);
        assert_eq!(result, Finding::Insufficient(Gap::Unresolved));
        assert_eq!(result.status().unwrap().to_string(), "未验证");
        // A difference below the resolution is the same tie.
        let near = evidence(|_, b| b - 0.0005);
        assert_eq!(finding(&s, &near), Finding::Insufficient(Gap::Unresolved));
    }
}

#[test]
fn an_error_large_enough_to_change_the_result_is_unverified() {
    let s = scenario("1", Operation::Save);
    let mut e = evidence(|_, b| b * 0.9);
    assert_eq!(finding(&s, &e), Finding::Leads);
    e.error = [20., 0.001];
    assert_eq!(finding(&s, &e), Finding::Insufficient(Gap::Unresolved));
    for error in [[1e4, 1.], [1., 1e4]] {
        e.error = error;
        assert_eq!(finding(&s, &e), Finding::Insufficient(Gap::Unresolved));
    }
    for error in [0., -1., f64::NAN, f64::INFINITY] {
        e.error = [error, 1.];
        assert_eq!(finding(&s, &e), Finding::Insufficient(Gap::Uncalibrated));
    }
}

#[test]
fn a_wide_bound_is_unverified() {
    let s = scenario("1", Operation::Save);
    // One file in ten is twice as slow, which reaches P95 in some family draws only.
    let mut e = evidence(|_, b| b * 0.9);
    for pair in &mut e.files[0].pairs[..4] {
        pair.a[0] = 400.;
    }
    let result = judge(&s, &e, 5);
    let comparison = result.comparison.unwrap();
    assert!(comparison.p95.ratio <= 1. && comparison.p95.upper > UNCERTAINTY);
    assert_eq!(result.finding, Finding::Insufficient(Gap::WideBound));
}

#[test]
fn missing_samples_are_unverified_however_good_they_look() {
    let s = scenario("1", Operation::Save);
    let good = || evidence(|_, b| b * 0.1);
    let mut cases = Vec::new();
    let mut add = |gap, change: &dyn Fn(&mut Evidence)| {
        let mut e = good();
        change(&mut e);
        cases.push((gap, e));
    };
    add(Gap::Missing, &|e| e.original_pairs = 0);
    add(Gap::Coverage, &|e| e.original_valid = 89);
    add(Gap::Files, &|e| drop(e.files.pop()));
    add(Gap::Pairs, &|e| drop(e.files[3].pairs.pop()));
    add(Gap::Events, &|e| e.files[3].pairs[2].b.clear());
    add(Gap::Artifact, &|e| {
        e.artifacts.insert(Artifact::Pixels);
    });
    add(Gap::Artifact, &|e| e.artifacts.clear());
    add(Gap::ZeroDenominator, &|e| {
        for pair in e.files.iter_mut().flat_map(|f| &mut f.pairs) {
            pair.b[0] = 0.;
        }
    });
    add(Gap::Value, &|e| e.files[0].pairs[0].a[0] = f64::NAN);
    for (gap, e) in cases {
        let result = finding(&s, &e);
        assert_eq!(result, Finding::Insufficient(gap));
        assert_eq!(result.status(), Some(Status::Unverified));
    }
    let mut e = good();
    e.original_valid = 90;
    assert_eq!(finding(&s, &e), Finding::Leads);
    let unchanged = scenario("1", Operation::CalculateUnchanged);
    assert_eq!(
        finding(&unchanged, &good()),
        Finding::Insufficient(Gap::Unranked)
    );
}

#[test]
fn one_candidate_failure_fails_a_winning_scenario() {
    let mut e = evidence(|_, b| b * 0.1);
    e.candidate_failures = 1;
    let result = finding(&scenario("1", Operation::Save), &e);
    assert_eq!(result, Finding::CandidateFailed);
    assert_eq!(result.status().unwrap().to_string(), "未通过");
}

#[test]
fn special_scenarios_must_lead() {
    let special = Scenario {
        rule: Rule::Special,
        ..scenario("1", Operation::CalculateFull)
    };
    let mixed = evidence(|round, b| if round == 0 { b * 1.02 } else { b * 0.995 });
    assert_eq!(
        finding(&special, &mixed),
        Finding::Insufficient(Gap::WideBound)
    );
    assert_eq!(finding(&special, &evidence(|_, b| b * 0.9)), Finding::Leads);
}

#[test]
fn a_special_scenario_leads_in_p95_while_p50_follows_the_general_rule() {
    let bound = |ratio, upper| Bound { ratio, upper };
    let special = |p50, p95| grade(&[(p50, Rule::General), (p95, Rule::Special)]);
    let lead = bound(0.8, 0.9);
    let wide = Finding::Insufficient(Gap::WideBound);
    assert_eq!(special(lead, lead), Finding::Leads);
    assert_eq!(special(bound(1., 1.03), lead), Finding::NotWorse);
    assert_eq!(special(bound(1., 1.031), lead), wide);
    assert_eq!(special(bound(1.001, 1.02), lead), Finding::Regressed);
    assert_eq!(special(lead, bound(0.99, 1.)), wide);
    assert_eq!(special(lead, bound(1., 1.)), Finding::Regressed);
}

#[test]
fn throughput_inverts_the_ratio_and_needs_thirty_pairs() {
    let s = Scenario {
        metric: Metric::Throughput,
        files: 1,
        ..scenario("1", Operation::BatchSave)
    };
    assert_eq!(s.pairs_per_file(), 30);
    let run = |factor: f64, pairs: usize| {
        let mut e = evidence(|_, b| b * factor);
        let all: Vec<_> = e.files.iter().flat_map(|f| f.pairs.clone()).collect();
        e.files.truncate(1);
        e.files[0].pairs = all[..pairs].to_vec();
        finding(&s, &e)
    };
    assert_eq!(run(2., 30), Finding::Leads);
    assert_eq!(run(0.5, 30), Finding::Regressed);
    assert_eq!(run(2., 29), Finding::Insufficient(Gap::Pairs));
}

#[test]
fn too_few_pairs_are_described_but_never_decided() {
    let s = scenario("1", Operation::Save);
    let mut e = evidence(|_, b| b * 0.1);
    e.files.iter_mut().for_each(|f| f.pairs.truncate(1));
    let judged = judge(&s, &e, 1);
    assert_eq!(judged.finding, Finding::Insufficient(Gap::Pairs));
    assert!(judged.comparison.unwrap().p95.ratio < 1.);
    e.files[0].pairs.clear();
    assert!(judge(&s, &e, 1).comparison.is_none());
}

#[test]
fn first_opens_are_judged_by_their_median() {
    let s = Scenario {
        state: State::AfterRestart,
        files: 3,
        ..scenario("1", Operation::Open)
    };
    assert_eq!((s.pairs(), s.pairs_per_file()), (30, 10));
    // Every tenth round is far slower. That moves P95 and leaves the median alone.
    let mut e = evidence(|round, b| if round == 9 { b * 9. } else { b * 0.8 });
    e.files.truncate(3);
    assert_eq!(finding(&s, &e), Finding::Leads);
}

#[test]
fn equal_frames_are_a_tie_only_for_refresh_limited_responses() {
    let mut e = evidence(|_, b| b * 1.01);
    let frames = |a: f64| Frames {
        files: vec![FileSample {
            family: "1".into(),
            file: "1".into(),
            pairs: vec![
                Pair {
                    a: vec![a],
                    b: vec![1.],
                };
                100
            ],
        }],
        within_budget: [true; 2],
        dropped: [0.; 2],
        timed_out: [0.; 2],
    };
    let typing = scenario("1", Operation::Type);
    assert_eq!(finding(&typing, &e), Finding::Regressed);
    e.frames = Some(frames(1.));
    assert_eq!(finding(&typing, &e), Finding::SameFrame);
    assert_eq!(
        finding(&scenario("1", Operation::Save), &e),
        Finding::Regressed
    );
    let special = Scenario {
        rule: Rule::Special,
        ..typing.clone()
    };
    assert_eq!(finding(&special, &e), Finding::Insufficient(Gap::SameFrame));
    e.frames = Some(frames(2.));
    assert_eq!(finding(&typing, &e), Finding::Regressed);
    for change in [
        |f: &mut Frames| f.within_budget[1] = false,
        |f: &mut Frames| f.dropped[0] = 0.1,
        |f: &mut Frames| f.timed_out[0] = 0.1,
    ] {
        let mut changed = frames(1.);
        change(&mut changed);
        e.frames = Some(changed);
        assert_eq!(finding(&typing, &e), Finding::Regressed);
    }
}

fn report(items: &[(Scenario, f64)]) -> Report {
    let results = items
        .iter()
        .map(|(s, factor)| (s.id.clone(), judge(s, &evidence(|_, b| b * factor), 5)))
        .collect();
    let required: Vec<_> = items.iter().map(|(s, _)| s.clone()).collect();
    application(&required, &results).unwrap()
}

#[test]
fn categories_weigh_the_same_in_the_overall_ratio() {
    let first = Scenario {
        first_screen: true,
        state: State::Hot,
        ..scenario("1", Operation::Open)
    };
    let items = [
        (first, 0.8),
        (scenario("2", Operation::Save), 0.5),
        (scenario("3", Operation::SaveAs), 0.5),
        (scenario("4", Operation::Reopen), 0.5),
    ];
    let result = report(&items);
    let overall = result.overall.unwrap().bound.unwrap();
    // The three save scenarios count once, so this is sqrt(0.8 * 0.5).
    assert!((overall.ratio - 0.4_f64.sqrt()).abs() < 1e-9);
    assert_eq!(result.categories.len(), 2);
    assert_eq!(result.status, Status::Pass);
    assert!(result.every_scenario_leads);
    assert!(result.memory.is_none() && result.throughput.is_empty());
}

#[test]
fn thresholds_apply_beyond_each_scenario_leading() {
    let result = report(&[(scenario("1", Operation::Save), 0.85)]);
    assert_eq!(result.categories[&Category::Save].status, Status::Pass);
    assert_eq!(result.overall.unwrap().status, Status::Fail);
    assert_eq!(result.status, Status::Fail);
    let memory = Scenario {
        metric: Metric::Memory,
        ..scenario("2", Operation::Save)
    };
    let fast = (scenario("1", Operation::Save), 0.5);
    let result = report(&[fast.clone(), (memory.clone(), 0.95)]);
    assert_eq!(result.memory.unwrap().status, Status::Fail);
    assert_eq!(report(&[fast, (memory, 0.85)]).status, Status::Pass);
}

#[test]
fn a_missing_or_undecided_scenario_keeps_the_application_unverified() {
    let required = [
        scenario("1", Operation::Save),
        scenario("2", Operation::Type),
    ];
    let mut results = BTreeMap::from([(
        "1".to_owned(),
        judge(&required[0], &evidence(|_, b| b * 0.5), 5),
    )]);
    let missing = application(&required, &results).unwrap();
    assert_eq!(missing.status.to_string(), "未验证");
    assert_eq!(missing.overall.unwrap().bound, None);
    assert!(!missing.every_scenario_leads);
    results.insert("2".into(), judge(&required[1], &evidence(|_, b| b), 5));
    let tied = application(&required, &results).unwrap();
    assert_eq!(tied.status, Status::Unverified);
    assert_eq!(tied.categories[&Category::Edit].status, Status::Unverified);
    let mut excused = required.clone();
    excused[1].not_applicable = Some("1".into());
    results.insert("2".into(), judge(&excused[1], &evidence(|_, b| b), 5));
    assert_eq!(results["2"].finding.status(), None);
    assert_eq!(
        application(&excused, &results).unwrap().status,
        Status::Pass
    );
}

#[test]
fn original_pairs_across_the_application_need_ninety_five_percent() {
    let s = scenario("1", Operation::Save);
    let mut e = evidence(|_, b| b * 0.5);
    for (valid, expected) in [(94, Status::Unverified), (95, Status::Pass)] {
        e.original_valid = valid;
        let results = BTreeMap::from([("1".to_owned(), judge(&s, &e, 5))]);
        let result = application(std::slice::from_ref(&s), &results).unwrap();
        assert_eq!(result.status, expected);
    }
}

#[test]
fn scopes_are_never_mixed() {
    let a = scenario("1", Operation::Save);
    let mut b = scenario("2", Operation::Save);
    let none = BTreeMap::new();
    assert_eq!(
        application(&[], &none).unwrap_err(),
        ReportError::NothingRequired
    );
    assert_eq!(
        application(&[a.clone(), a.clone()], &none).unwrap_err(),
        ReportError::DuplicateScenario
    );
    b.scope.app = "table".into();
    assert_eq!(
        application(&[a, b], &none).unwrap_err(),
        ReportError::MixedScope
    );
}

#[test]
fn budgets_need_one_hundred_rounds_and_no_failure() {
    let rounds = |count: usize| vec![(1..=count).map(|n| vec![n as f64]).collect::<Vec<_>>()];
    let check = |count, failures, limit, error| budget(&rounds(count), failures, limit, error).0;
    assert_eq!(budget(&rounds(100), 0, 96., 0.5), (Status::Pass, Some(95.)));
    assert_eq!(check(100, 0, 95., 0.5), Status::Unverified);
    assert_eq!(check(100, 0, 94., 0.5), Status::Fail);
    assert_eq!(check(99, 0, 1e9, 0.5), Status::Unverified);
    assert_eq!(check(100, 1, 1e9, 0.5), Status::Fail);
    assert_eq!(check(100, 0, 1e9, 0.), Status::Unverified);
    assert_eq!(budget(&[], 0, 1., 1.), (Status::Unverified, None));
}
