use super::*;

fn single(values: impl IntoIterator<Item = f64>) -> Vec<Vec<f64>> {
    values.into_iter().map(|v| vec![v]).collect()
}

fn sample(family: &str, file: &str, pairs: impl IntoIterator<Item = (f64, f64)>) -> FileSample {
    FileSample {
        family: family.into(),
        file: file.into(),
        pairs: pairs
            .into_iter()
            .map(|(a, b)| Pair {
                a: vec![a],
                b: vec![b],
            })
            .collect(),
    }
}

fn time(files: &[FileSample]) -> Result<Comparison, Fault> {
    compare(
        files,
        Direction::CandidateOverBaseline,
        11,
        fingerprint(["1"]),
        RESAMPLES,
    )
}

fn share(values: &[f64], hit: impl Fn(f64) -> bool) -> f64 {
    values.iter().filter(|&&v| hit(v)).count() as f64 / values.len() as f64
}

#[test]
fn quantiles_are_the_first_observation_reaching_the_share() {
    let hundred = distribution(&[single((1..=100).map(f64::from))]).unwrap();
    assert_eq!((hundred.p50, hundred.p95), (50., 95.));
    let twenty = distribution(&[single((1..=20).map(f64::from))]).unwrap();
    assert_eq!((twenty.p50, twenty.p95), (10., 19.));
    let one = distribution(&[single([3.])]).unwrap();
    assert_eq!((one.p50, one.p95), (3., 3.));
    let ties = distribution(&[single([2., 1., 2., 2., 9.])]).unwrap();
    assert_eq!((ties.p50, ties.p95), (2., 9.));
}

#[test]
fn files_weigh_the_same_whatever_their_number_of_rounds_or_events() {
    // Two rounds of 1/4 each reach one half exactly at the second value.
    let uneven = distribution(&[single([1., 2.]), single([10.; 7])]).unwrap();
    assert_eq!((uneven.p50, uneven.p95), (2., 10.));
    // Four events share one round and cannot outvote the single event of the other round.
    let events = distribution(&[vec![vec![1.; 4], vec![9.]]]).unwrap();
    assert_eq!((events.p50, events.p95), (1., 9.));
    let events = distribution(&[vec![vec![9.; 400], vec![1.]]]).unwrap();
    assert_eq!(events.p50, 1.);
}

#[test]
fn files_are_pooled_before_taking_quantiles() {
    let low = single((1..=100).map(f64::from));
    let high = single((101..=200).map(f64::from));
    // Averaging the two per-file P95 values would give 145.
    assert_eq!(distribution(&[low, high]).unwrap().p95, 190.);
}

#[test]
fn pairing_keeps_a_constant_factor_exact_in_every_replicate() {
    let files = [
        sample(
            "1",
            "1",
            (1..=40).map(|n| (f64::from(n) * 2., f64::from(n))),
        ),
        sample(
            "2",
            "2",
            (5..=44).map(|n| (f64::from(n) * 2., f64::from(n))),
        ),
    ];
    let doubled = time(&files).unwrap();
    for bound in [doubled.p50, doubled.p95] {
        assert_eq!((bound.ratio, bound.upper), (2., 2.));
    }
    assert!(doubled.p95_replicates.iter().all(|&r| r == 2.));
    let inverse = compare(&files, Direction::BaselineOverCandidate, 11, 1, RESAMPLES).unwrap();
    assert_eq!((inverse.p50.ratio, inverse.p95.upper), (0.5, 0.5));
}

#[test]
fn two_rounds_give_the_enumerated_resampling_distribution() {
    // Of the four equally likely draws only (2,2) moves P50 and only (1,1) leaves P95 at one.
    let result = compare(
        &[sample("1", "1", [(1., 1.), (3., 1.)])],
        Direction::CandidateOverBaseline,
        3,
        1,
        40_000,
    )
    .unwrap();
    assert_eq!((result.p50.ratio, result.p95.ratio), (1., 3.));
    assert_eq!((result.p50.upper, result.p95.upper), (3., 3.));
    assert_eq!(result.p95_replicates.len(), 40_000);
    let kept = share(&result.p95_replicates, |r| r == 1.);
    assert!((kept - 0.25).abs() < 0.01, "{kept}");
}

#[test]
fn families_are_drawn_before_their_files() {
    let files = [
        sample("1", "1", [(1., 1.)]),
        sample("1", "2", [(1., 1.)]),
        sample("2", "3", [(2., 1.)]),
    ];
    let result = time(&files).unwrap();
    // Two family draws both miss family 2 with chance 1/4. Drawing files directly would give 8/27.
    let missed = share(&result.p95_replicates, |r| r == 1.);
    assert!((missed - 0.25).abs() < 0.015, "{missed}");
}

#[test]
fn a_round_is_drawn_with_all_of_its_events() {
    let pair = |value: f64| Pair {
        a: vec![value; 50],
        b: vec![1.; 3],
    };
    let file = FileSample {
        family: "1".into(),
        file: "1".into(),
        pairs: vec![pair(1.), pair(4.)],
    };
    let result = time(&[file]).unwrap();
    let kept = share(&result.p95_replicates, |r| r == 1.);
    assert!((kept - 0.25).abs() < 0.015, "{kept}");
}

#[test]
fn seeds_and_file_order_reproduce_the_same_bounds() {
    let mut files = vec![
        sample(
            "1",
            "1",
            (1..=9).map(|n| (f64::from(n * n % 7 + 1), f64::from(n))),
        ),
        sample(
            "2",
            "2",
            (1..=9).map(|n| (f64::from(n * 5 % 11), f64::from(n))),
        ),
    ];
    let first = time(&files).unwrap();
    files.reverse();
    let second = time(&files).unwrap();
    assert_eq!(first.p95_replicates, second.p95_replicates);
    assert_eq!(first.p50, second.p50);
    let other = compare(
        &files,
        Direction::CandidateOverBaseline,
        12,
        fingerprint(["1"]),
        RESAMPLES,
    )
    .unwrap();
    assert_ne!(first.p95_replicates, other.p95_replicates);
    assert_eq!(first.p95.ratio, other.p95.ratio);
}

#[test]
fn scenarios_on_one_corpus_share_their_file_draws() {
    let files = |scale: f64| {
        [1., 2., 5.].map(|n: f64| {
            let name = n.to_string();
            sample(&name, &name, [(n * scale, 1.); 3])
        })
    };
    let run = |scale: f64, id: &str| {
        compare(
            &files(scale),
            Direction::CandidateOverBaseline,
            11,
            fingerprint([id]),
            RESAMPLES,
        )
        .unwrap()
        .p95_replicates
    };
    let tripled = run(3., "2");
    assert!(run(1., "1").iter().zip(&tripled).all(|(x, y)| x * 3. == *y));
}

#[test]
fn the_upper_bound_covers_a_known_ratio_at_its_nominal_rate() {
    let mut random = Random::new(2026);
    let mut uniform = || 1. + (random.next() >> 11) as f64 / (1_u64 << 53) as f64;
    let mut covered = 0;
    for trial in 0..60 {
        let pairs: Vec<_> = (0..30).map(|_| (uniform(), uniform())).collect();
        let result = compare(
            &[sample("1", "1", pairs)],
            Direction::CandidateOverBaseline,
            trial,
            1,
            RESAMPLES,
        )
        .unwrap();
        // Both sides have the same median, so the true ratio is one.
        covered += u32::from(result.p50.upper >= 1.);
    }
    assert!((52..60).contains(&covered), "{covered}");
}

#[test]
fn uniform_quantiles_converge_to_their_known_values() {
    let mut random = Random::new(5);
    let rounds = single((0..40_000).map(|_| (random.next() >> 11) as f64 / (1_u64 << 53) as f64));
    let result = distribution(&[rounds]).unwrap();
    assert!((result.p50 - 0.5).abs() < 0.01 && (result.p95 - 0.95).abs() < 0.005);
}

#[test]
fn unusable_observations_are_errors() {
    let good = || sample("1", "1", [(1., 1.), (2., 2.)]);
    assert_eq!(time(&[]).unwrap_err(), Fault::NoData);
    assert_eq!(time(&[sample("1", "1", [])]).unwrap_err(), Fault::NoData);
    assert_eq!(time(&[good(), good()]).unwrap_err(), Fault::DuplicateFile);
    for bad in [f64::NAN, f64::INFINITY, -1.] {
        let file = sample("1", "1", [(1., bad)]);
        assert_eq!(time(&[file]).unwrap_err(), Fault::InvalidValue);
    }
    for pair in [(1., 0.), (0., 1.), (0., 0.)] {
        let file = sample("1", "1", [pair]);
        assert_eq!(time(&[file]).unwrap_err(), Fault::ZeroDenominator);
    }
    // A zero that only a resample exposes is still not a usable ratio.
    let mixed = sample("1", "1", [(1., 1.), (1., 0.), (1., 1.)]);
    assert_eq!(time(&[mixed]).unwrap_err(), Fault::ZeroDenominator);
    let few = compare(
        &[good()],
        Direction::CandidateOverBaseline,
        1,
        1,
        RESAMPLES - 1,
    );
    assert_eq!(few.unwrap_err(), Fault::TooFewResamples);
    assert_eq!(upper_bound(&[1.; 9]).unwrap_err(), Fault::TooFewResamples);
    assert_eq!(distribution(&[]).unwrap_err(), Fault::NoData);
    assert_eq!(distribution(&[vec![vec![]]]).unwrap_err(), Fault::NoData);
}

#[test]
fn the_bound_is_the_ninety_fifth_percentile_of_the_replicates() {
    let values: Vec<_> = (1..=10_000).rev().map(f64::from).collect();
    assert_eq!(upper_bound(&values).unwrap(), 9_500.);
}

#[test]
fn groups_weigh_the_same_in_the_geometric_mean() {
    let fixed = |ratio| Term {
        ratio,
        replicates: None,
    };
    let bound = combine(&[vec![fixed(0.5), fixed(2.)], vec![fixed(0.25)]]).unwrap();
    assert!((bound.ratio - 0.5).abs() < 1e-12 && (bound.upper - 0.5).abs() < 1e-12);
    // Opposite movements cancel inside each replicate, which separate bounds would miss.
    let up: Vec<_> = (0..RESAMPLES).map(|i| 1. + (i % 7) as f64).collect();
    let down: Vec<_> = up.iter().map(|v| 1. / v).collect();
    let terms = [&up, &down].map(|list| Term {
        ratio: 1.,
        replicates: Some(list.as_slice()),
    });
    let bound = combine(&[terms.to_vec()]).unwrap();
    assert!((bound.upper - 1.).abs() < 1e-12);
    assert_eq!(combine(&[]).unwrap_err(), Fault::NoData);
    assert_eq!(combine(&[vec![]]).unwrap_err(), Fault::NoData);
    assert_eq!(
        combine(&[vec![fixed(0.)]]).unwrap_err(),
        Fault::InvalidValue
    );
}
