//! Bins, steps and sorted bars compared with what Microsoft Excel 16.0.20625 shows.
use eoc_model::{
    BinLimit, BinRule, Binning, Branch, Quartiles, Scalar, Step, StepKind, bins, branches, pareto,
    summarize, waterfall,
};

const ANSWERS: &str = include_str!("../../../tests/fixtures/charts/excel-bins.tsv");

fn rows() -> Vec<(f64, usize, Vec<Option<f64>>)> {
    let lines = ANSWERS.lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            let values = fields[2].split(' ').map(|v| Some(v.parse().unwrap()));
            (
                fields[0].parse().unwrap(),
                fields[1].parse().unwrap(),
                values.collect(),
            )
        })
        .collect()
}

fn sample() -> Vec<Option<f64>> {
    rows().swap_remove(0).2
}

/// Labels as in Excel's axis, with the number of values.
fn shown(how: Binning) -> Vec<(String, usize)> {
    let text = |v: f64| {
        let v = (v * 1e8).round() / 1e8;
        v.to_string()
    };
    bins(&sample(), &how)
        .unwrap()
        .iter()
        .map(|bin| {
            let name = match (bin.low, bin.high) {
                (Some(low), Some(high)) => format!(
                    "{}{}, {}{}",
                    if bin.low_closed { '[' } else { '(' },
                    text(low),
                    text(high),
                    if bin.high_closed { ']' } else { ')' }
                ),
                (None, Some(high)) if bin.high_closed => format!("≤ {}", text(high)),
                (None, Some(high)) => format!("< {}", text(high)),
                (Some(low), None) if bin.low_closed => format!("≥ {}", text(low)),
                (Some(low), None) => format!("> {}", text(low)),
                (None, None) => unreachable!(),
            };
            (name, bin.points.len())
        })
        .collect()
}

fn number(value: f64) -> Scalar {
    Scalar::new(value).unwrap()
}

fn at(value: f64) -> Option<BinLimit> {
    Some(BinLimit::At(number(value)))
}

#[track_caller]
fn check(how: Binning, expected: &[(&str, usize)]) {
    let expected: Vec<_> = expected.iter().map(|(n, c)| (n.to_string(), *c)).collect();
    assert_eq!(shown(how), expected);
}

#[test]
fn automatic_bins_equal_those_of_excel_for_every_data_set() {
    let rows = rows();
    assert_eq!(rows.len(), 46);
    for (width, count, values) in rows {
        let found = bins(&values, &Binning::default()).unwrap();
        assert_eq!(found.len(), count, "{values:?}");
        let (low, high) = (found[0].low.unwrap(), found[0].high.unwrap());
        assert_eq!(high, low + width, "{values:?}");
        let points: usize = found.iter().map(|bin| bin.points.len()).sum();
        assert_eq!(points, values.len());
    }
}

#[test]
fn bins_by_width_count_and_limits_hold_the_values_that_excel_counts() {
    let plain = Binning::default();
    let width = |width| Binning {
        rule: BinRule::Width(number(width)),
        ..plain
    };
    let limits = |rule| Binning {
        rule,
        underflow: at(30.),
        overflow: at(65.),
        ..plain
    };
    let automatic = [
        ("[23.3, 38.3]", 17),
        ("(38.3, 53.3]", 16),
        ("(53.3, 68.3]", 14),
        ("(68.3, 83.3]", 13),
    ];
    check(plain, &automatic);
    check(
        width(7.5),
        &[
            ("[23.3, 30.8]", 10),
            ("(30.8, 38.3]", 7),
            ("(38.3, 45.8]", 7),
            ("(45.8, 53.3]", 9),
            ("(53.3, 60.8]", 5),
            ("(60.8, 68.3]", 9),
            ("(68.3, 75.8]", 12),
            ("(75.8, 83.3]", 1),
        ],
    );
    check(
        Binning {
            closed_left: true,
            ..width(10.)
        },
        &[
            ("[23.3, 33.3)", 15),
            ("[33.3, 43.3)", 6),
            ("[43.3, 53.3)", 12),
            ("[53.3, 63.3)", 8),
            ("[63.3, 73.3)", 13),
            ("[73.3, 83.3]", 6),
        ],
    );
    check(
        limits(BinRule::Automatic),
        &[
            ("≤ 30", 8),
            ("(30, 45]", 16),
            ("(45, 60]", 12),
            ("(60, 65]", 9),
            ("> 65", 15),
        ],
    );
    check(
        limits(BinRule::Width(number(10.))),
        &[
            ("≤ 30", 8),
            ("(30, 40]", 9),
            ("(40, 50]", 12),
            ("(50, 60]", 7),
            ("(60, 65]", 9),
            ("> 65", 15),
        ],
    );
    check(
        limits(BinRule::Count(5)),
        &[
            ("≤ 30", 8),
            ("(30, 41.66666667]", 11),
            ("(41.66666667, 53.33333333]", 14),
            ("(53.33333333, 65]", 12),
            ("> 65", 15),
        ],
    );
    // Without room for an inner bin the last one takes what lies above the first.
    check(limits(BinRule::Count(2)), &[("≤ 30", 8), ("> 65", 52)]);
    check(
        Binning {
            closed_left: true,
            rule: BinRule::Width(number(10.)),
            underflow: at(30.4),
            overflow: at(64.7),
        },
        &[
            ("< 30.4", 8),
            ("[30.4, 40.4)", 9),
            ("[40.4, 50.4)", 13),
            ("[50.4, 60.4)", 6),
            ("[60.4, 64.7)", 7),
            ("≥ 64.7", 17),
        ],
    );
    let count = |n| Binning {
        rule: BinRule::Count(n),
        ..plain
    };
    check(count(1), &[("[23.3, 76.5]", 60)]);
    let nine: Vec<_> = shown(count(9)).into_iter().map(|bin| bin.1).collect();
    assert_eq!(nine, [6, 10, 1, 9, 7, 3, 7, 6, 11]);
    // No value lies beyond these limits.
    let wide = Binning {
        underflow: at(10.),
        overflow: at(90.),
        ..plain
    };
    check(wide, &automatic);
    let three_deviations = Binning {
        underflow: Some(BinLimit::Automatic),
        overflow: Some(BinLimit::Automatic),
        ..plain
    };
    check(three_deviations, &automatic);
}

#[test]
fn unusable_bins_are_refused_and_gaps_keep_their_places() {
    let values = [Some(1.), None, Some(2.), Some(0.), Some(9.), Some(10.)];
    let found = bins(&values, &Binning::default()).unwrap();
    assert_eq!(found[0].high, Some(9.7));
    assert_eq!(found[0].points, [0, 2, 3, 4]);
    assert_eq!(found[1].points, [5]);
    assert_eq!(bins(&[None, None], &Binning::default()), Some(Vec::new()));
    for rule in [
        BinRule::Width(number(0.)),
        BinRule::Width(number(-1.)),
        BinRule::Width(number(1e-9)),
        BinRule::Count(u32::MAX),
    ] {
        let how = Binning {
            rule,
            ..Binning::default()
        };
        assert_eq!(bins(&values, &how), None, "{rule:?}");
    }
    let crossed = Binning {
        underflow: at(8.),
        overflow: at(3.),
        ..Binning::default()
    };
    assert_eq!(bins(&values, &crossed), None);
}

#[test]
fn totals_start_at_zero_and_the_next_bar_continues_from_their_value() {
    use StepKind::*;
    let values = [120., 45., -60., 50., 30., 999.].map(Some);
    let bar = |kind, from, to| Some(Step { kind, from, to });
    assert_eq!(
        waterfall(&values, |index| [3, 5].contains(&index)),
        [
            bar(Increase, 0., 120.),
            bar(Increase, 120., 165.),
            bar(Decrease, 165., 105.),
            bar(Total, 0., 50.),
            bar(Increase, 50., 80.),
            bar(Total, 0., 999.),
        ]
    );
    let values = [Some(80.), Some(20.), Some(-130.), None, Some(-30.)];
    assert_eq!(
        waterfall(&values, |index| index == 0 || index == 4),
        [
            bar(Total, 0., 80.),
            bar(Increase, 80., 100.),
            bar(Decrease, 100., -30.),
            None,
            bar(Total, 0., -30.),
        ]
    );
}

#[test]
fn a_pareto_chart_adds_equal_names_and_sorts_them_like_excel() {
    let list = |rows: &[(&str, Option<f64>)]| {
        let names: Vec<_> = rows.iter().map(|r| Some(r.0.to_owned())).collect();
        let values: Vec<_> = rows.iter().map(|r| r.1).collect();
        pareto(&names, &values)
            .into_iter()
            .map(|bar| (bar.name, bar.value, bar.points))
            .collect::<Vec<_>>()
    };
    let bar = |name: &str, value, points: &[u32]| (name.to_owned(), value, points.to_vec());
    let faults = [
        ("Scratch", Some(14.)),
        ("Dent", Some(41.)),
        ("Color", Some(7.)),
        ("Size", Some(23.)),
        ("Other", Some(4.)),
        ("Dent", Some(9.)),
    ];
    assert_eq!(
        list(&faults),
        [
            bar("Dent", 50., &[1, 5]),
            bar("Size", 23., &[3]),
            bar("Scratch", 14., &[0]),
            bar("Color", 7., &[2]),
            bar("Other", 4., &[4]),
        ]
    );
    let ties = [
        ("b", Some(5.)),
        ("a", Some(5.)),
        ("c", Some(9.)),
        ("d", Some(0.)),
        ("e", Some(5.)),
        ("f", None),
        ("g", Some(-3.)),
    ];
    let order: Vec<_> = list(&ties).into_iter().map(|bar| bar.0).collect();
    assert_eq!(order, ["c", "b", "a", "e", "d", "f"]);
    let case = [
        ("x", Some(5.)),
        ("", Some(4.)),
        ("X", Some(9.)),
        ("x ", Some(2.)),
    ];
    let order: Vec<_> = list(&case).into_iter().map(|bar| bar.0).collect();
    assert_eq!(order, ["X", "x", "", "x "]);
    let shares = pareto(
        &["a", "b", "c"].map(|n| Some(n.to_owned())),
        &[Some(1.), Some(2.), Some(1.)],
    );
    assert_eq!(
        shares.iter().map(|b| b.share).collect::<Vec<_>>(),
        [0.5, 0.75, 1.]
    );
    assert!(pareto(&[None], &[None])[0].share == 0.);
}

const BOXES: &str = include_str!("../../../tests/fixtures/charts/excel-boxes.tsv");

#[test]
fn boxes_and_whiskers_stand_where_excel_draws_them() {
    let mut count = 0;
    for line in BOXES.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').collect();
        let number = |text: &str| text.parse::<f64>().unwrap();
        let method = match fields[1] {
            "exclusive" => Quartiles::Exclusive,
            _ => Quartiles::Inclusive,
        };
        let values: Vec<f64> = fields[3].split(' ').map(number).collect();
        let found = summarize(&values, method).unwrap();
        // Lines are one pixel wide and stand on whole pixels.
        let pixel = number(fields[2]) * 1.5;
        let places = [found.low, found.first, found.third, found.high];
        for (place, drawn) in places.into_iter().zip(&fields[4..]) {
            let drawn = number(drawn);
            assert!((place - drawn).abs() <= pixel, "{line}\n{place} {drawn}");
        }
        count += 1;
    }
    assert_eq!(count, 20);
    assert_eq!(summarize(&[], Quartiles::Exclusive), None);
    let flat = summarize(&[5.; 4], Quartiles::Exclusive).unwrap();
    assert_eq!((flat.low, flat.median, flat.high), (5., 5., 5.));
}

/// Every node as its name, its whole size and its number, with the depth as dots.
fn outline(list: &[Branch], depth: usize, out: &mut Vec<String>) {
    for branch in list {
        let dots = ".".repeat(depth);
        out.push(format!(
            "{dots}{} {} #{}",
            branch.name, branch.size, branch.index
        ));
        outline(&branch.children, depth + 1, out);
    }
}

fn tree(rows: &[(&[&str], f64)]) -> Vec<String> {
    let depth = rows[0].0.len();
    let levels: Vec<Vec<Option<String>>> = (0..depth)
        .map(|level| {
            let names = rows.iter().map(|(names, _)| names[level]);
            names
                .map(|name| (!name.is_empty()).then(|| name.to_owned()))
                .collect()
        })
        .collect();
    let values: Vec<_> = rows.iter().map(|(_, value)| Some(*value)).collect();
    let mut out = Vec::new();
    outline(&branches(&levels, &values), 0, &mut out);
    out
}

// The groups are read from pictures of Excel's treemap and sunburst charts of the same cells.
#[test]
fn nested_names_form_the_groups_that_excel_shows() {
    let again = tree(&[(&["A", "x"], 10.), (&["B", "y"], 8.), (&["A", "z"], 6.)]);
    assert_eq!(
        again,
        [
            "A 10 #0", ".x 10 #1", "B 8 #2", ".y 8 #3", "A 6 #4", ".z 6 #5"
        ]
    );
    let repeated = tree(&[(&["A", "x"], 10.), (&["A", "x"], 6.), (&["A", "y"], 4.)]);
    assert_eq!(repeated, ["A 20 #0", ".x 10 #1", ".x 6 #2", ".y 4 #3"]);
    let blank_row = tree(&[(&["A", "x"], 10.), (&["", ""], 6.), (&["B", "y"], 9.)]);
    assert_eq!(blank_row, ["A 10 #0", ".x 10 #1", "B 9 #2", ".y 9 #3"]);
    let own_value = tree(&[(&["A", ""], 10.), (&["", "x"], 6.), (&["", "y"], 4.)]);
    assert_eq!(own_value, ["A 20 #0", ".x 6 #1", ".y 4 #2"]);
    let without_group = tree(&[(&["", "x"], 10.), (&["", "y"], 6.), (&["B", "z"], 9.)]);
    assert_eq!(without_group, ["x 10 #0", "y 6 #1", "B 9 #2", ".z 9 #3"]);
    let skipped = tree(&[
        (&["A", "", "p"], 10.),
        (&["", "m", "q"], 6.),
        (&["B", "n", ""], 9.),
    ]);
    assert_eq!(
        skipped,
        [
            "A 16 #0", ".p 10 #1", ".m 6 #2", "..q 6 #3", "B 9 #4", ".n 9 #5"
        ]
    );
    let gaps = tree(&[
        (&["North", "Food", "p"], 20.),
        (&["", "", "q"], 10.),
        (&["", "Tools", "r"], 15.),
    ]);
    assert_eq!(
        gaps,
        [
            "North 45 #0",
            ".Food 30 #1",
            "..p 20 #2",
            "..q 10 #3",
            ".Tools 15 #4",
            "..r 15 #5"
        ]
    );
    let negative = tree(&[(&["A", "x"], 10.), (&["A", "y"], -5.)]);
    assert_eq!(negative, ["A 10 #0", ".x 10 #1", ".y 0 #2"]);
}

#[test]
fn rows_without_a_value_group_the_rows_below_them_in_a_single_column() {
    let tree = |rows: &[(&str, Option<f64>)]| {
        let names = rows.iter().map(|(name, _)| name);
        let names = names.map(|name| (!name.is_empty()).then(|| (*name).to_owned()));
        let values: Vec<_> = rows.iter().map(|(_, value)| *value).collect();
        let mut out = Vec::new();
        outline(&branches(&[names.collect()], &values), 0, &mut out);
        out
    };
    let middle = tree(&[
        ("a", Some(3.)),
        ("b", None),
        ("c", Some(12.)),
        ("d", Some(25.)),
    ]);
    assert_eq!(middle, ["a 3 #0", "b 37 #1", ".c 12 #2", ".d 25 #3"]);
    let two = tree(&[("a", None), ("b", Some(5.)), ("c", None), ("d", Some(25.))]);
    assert_eq!(two, ["a 5 #0", ".b 5 #1", "c 25 #2", ".d 25 #3"]);
    let last = tree(&[("a", Some(3.)), ("b", None)]);
    assert_eq!(last, ["a 3 #0", "b 0 #1"]);
    let nameless = tree(&[("a", Some(3.)), ("", Some(7.)), ("c", Some(0.))]);
    assert_eq!(nameless, ["a 3 #0", " 7 #1", "c 0 #2"]);
}
