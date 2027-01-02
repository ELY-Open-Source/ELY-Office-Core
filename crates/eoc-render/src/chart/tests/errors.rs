use super::*;
use eoc_model::{ErrorAmount, ErrorBars, ErrorSides, ErrorSource, Scalar, Stacking};

/// A, B and N of the workbook that Excel 16.0.20625 was asked about.
const TABLE: [[&str; 4]; 4] = [
    ["42", "31", "-12", "K1"],
    ["55", "28", "20", "K2"],
    ["38", "44", "-35", "K3"],
    ["61", "52", "8", "K4"],
];

fn amount(kind: fn(Scalar) -> ErrorAmount, value: f64) -> ErrorAmount {
    kind(Scalar::new(value).unwrap())
}

fn chart(
    kind: ChartKind,
    columns: &[u32],
    stacking: Stacking,
    sides: ErrorSides,
    amount: ErrorAmount,
) -> Result<ChartLayout> {
    let (doc, id, _) = document(TABLE, kind, |chart, source| {
        let first = chart.series[0].clone();
        let own = |&column: &u32| {
            let mut series = first.clone();
            series.values = Some(range(source, column));
            series.stacking = stacking;
            series.look.errors = vec![ErrorBars {
                across: false,
                sides,
                amount: amount.clone(),
                capped: true,
                line: None,
            }];
            series
        };
        chart.series = columns.iter().map(own).collect();
    });
    draw(&doc, id)
}

/// The upright or level lines of a series in values of the axis.
fn bars(layout: &ChartLayout, series: usize) -> Vec<[f64; 2]> {
    let axes = layout.axes(false).unwrap();
    let plot = layout.plot();
    let value = |p: &Point| {
        let (part, low, high) = if axes.horizontal {
            let part = (p.x - plot.left) / (plot.right - plot.left);
            (part, axes.x_min, axes.x_max)
        } else {
            let part = (plot.bottom - p.y) / (plot.bottom - plot.top);
            (part, axes.y_min, axes.y_max)
        };
        low + part * (high - low)
    };
    let hit = Some(ChartHit {
        series,
        point: None,
    });
    let own = layout.marks().iter().filter(|mark| mark.hit == hit);
    own.filter_map(|mark| match &mark.shape {
        Shape::Stroke { points, .. } => Some([value(&points[0]), value(&points[1])]),
        _ => None,
    })
    .filter(|[a, b]| (a - b).abs() > 1e-9)
    .collect()
}

#[test]
fn error_bars_end_at_the_values_of_excel() -> Result<()> {
    use ChartKind::{Bar, Column, Line};
    let both = ErrorSides::Both;
    let fixed = amount(ErrorAmount::Fixed, 10.);
    let fifth = amount(ErrorAmount::Percent, 20.);
    let one = amount(ErrorAmount::Deviations, 1.);
    for (kind, column, sides, amount, first, last) in [
        (Column, 0, both, fixed.clone(), [32., 52.], [51., 71.]),
        (Column, 0, both, fifth.clone(), [33.6, 50.4], [48.8, 73.2]),
        (Line, 0, both, one.clone(), [38.2, 59.8], [38.2, 59.8]),
        (Bar, 0, both, one.clone(), [38.2, 59.8], [38.2, 59.8]),
        (
            Column,
            0,
            both,
            ErrorAmount::Standard,
            [36.6, 47.4],
            [55.6, 66.4],
        ),
        (
            Column,
            0,
            ErrorSides::Plus,
            fixed.clone(),
            [42., 52.],
            [61., 71.],
        ),
        (
            Column,
            0,
            ErrorSides::Minus,
            fixed.clone(),
            [32., 42.],
            [51., 61.],
        ),
        (Column, 2, both, fifth.clone(), [-9.6, -14.4], [6.4, 9.6]),
        (Column, 2, both, one, [-28.85, 19.35], [-28.85, 19.35]),
    ] {
        let layout = chart(kind, &[column], Stacking::None, sides, amount.clone())?;
        let ends = bars(&layout, 0);
        assert_eq!(ends.len(), 4);
        for (ours, excel) in [(ends[0], first), (ends[3], last)] {
            for (a, b) in ours.iter().zip(excel) {
                assert!(
                    (a - b).abs() < 0.01,
                    "{amount:?}: {ours:?}, Excel {excel:?}"
                );
            }
        }
    }
    let stacked = chart(Column, &[0, 1], Stacking::Stacked, both, fifth.clone())?;
    let upper = bars(&stacked, 1);
    assert!((upper[0][0] - 66.8).abs() < 0.01 && (upper[0][1] - 79.2).abs() < 0.01);
    let shares = chart(Column, &[0, 1], Stacking::Percent, both, fixed)?;
    let upper = bars(&shares, 1);
    // Ten of 73 on either side of the whole.
    assert!((upper[0][0] - (1. - 10. / 73.)).abs() < 1e-9);
    assert!((upper[0][1] - (1. + 10. / 73.)).abs() < 1e-9);
    Ok(())
}

#[test]
fn the_axis_counts_the_ends_of_error_bars_as_excel_does() -> Result<()> {
    let both = ErrorSides::Both;
    let fixed = |value| amount(ErrorAmount::Fixed, value);
    let plain = Stacking::None;
    for (columns, stacking, sides, amount, ends) in [
        (&[0][..], plain, both, fixed(10.), [0., 80.]),
        (&[0], plain, ErrorSides::Minus, fixed(10.), [0., 70.]),
        (
            &[0],
            plain,
            both,
            amount(ErrorAmount::Deviations, 1.),
            [0., 70.],
        ),
        (
            &[0],
            plain,
            both,
            amount(ErrorAmount::Deviations, 2.),
            [0., 80.],
        ),
        (&[0], plain, both, fixed(60.), [-40., 140.]),
        (&[2], plain, both, fixed(10.), [-50., 40.]),
        (
            &[2],
            plain,
            both,
            amount(ErrorAmount::Percent, 20.),
            [-50., 30.],
        ),
        (
            &[2],
            plain,
            both,
            amount(ErrorAmount::Deviations, 1.),
            [-40., 30.],
        ),
        (&[0, 1], Stacking::Stacked, both, fixed(10.), [0., 140.]),
        (&[0, 1], Stacking::Percent, both, fixed(10.), [0., 1.2]),
    ] {
        let layout = chart(ChartKind::Column, columns, stacking, sides, amount.clone())?;
        let axes = layout.axes(false).unwrap();
        for (ours, excel) in [axes.y_min, axes.y_max].iter().zip(ends) {
            assert!(
                (ours - excel).abs() < 1e-9,
                "{amount:?} {stacking:?}: {ours}, Excel {excel}"
            );
        }
    }
    Ok(())
}

#[test]
fn caps_keep_their_length_and_nothing_leaves_the_plot_area() -> Result<()> {
    let (doc, id, _) = document(TABLE, ChartKind::Column, |chart, _| {
        // The sample in the legend belongs to the series too.
        chart.legend = None;
        chart.series[0].look.errors = vec![ErrorBars {
            across: false,
            sides: ErrorSides::Both,
            amount: amount(ErrorAmount::Fixed, 30.),
            capped: true,
            line: None,
        }];
        chart.primary.y.look.scale.maximum = Some(Scalar::new(70.).unwrap());
    });
    let layout = draw(&doc, id)?;
    let plot = layout.plot();
    let hit = Some(ChartHit {
        series: 0,
        point: None,
    });
    let mut caps = 0;
    for mark in layout.marks().iter().filter(|mark| mark.hit == hit) {
        let Shape::Stroke { points, .. } = &mark.shape else {
            panic!("{:?}", mark.shape);
        };
        assert!(
            points
                .iter()
                .all(|p| p.y > plot.top - 1e-6 && p.y < plot.bottom + 1e-6)
        );
        if points[0].y == points[1].y {
            caps += 1;
            assert!((points[1].x - points[0].x - 6.).abs() < 1e-9);
        }
    }
    // The values are 31, 28, 44 and 52, so two upper ends lie beyond 70.
    assert_eq!(caps, 6);
    Ok(())
}

/// Values, amounts above and amounts below of the second workbook for Excel 16.0.20625.
fn own(
    amounts: [[&str; 2]; 4],
    hidden: Option<u32>,
    stacking: Stacking,
    change: impl Fn(ObjectId, &mut ErrorBars),
) -> Result<ChartLayout> {
    let values = ["40", "50", "30", "60"];
    let names = ["K1", "K2", "K3", "K4"];
    let cells = std::array::from_fn(|i| [values[i], amounts[i][0], amounts[i][1], names[i]]);
    let (doc, id, source) = document(cells, ChartKind::Column, |chart, source| {
        let series = &mut chart.series[0];
        series.values = Some(range(source, 0));
        series.stacking = stacking;
        let side = |column| Some(ErrorSource::Cells(range(source, column)));
        let mut bars = ErrorBars {
            across: false,
            sides: ErrorSides::Both,
            amount: ErrorAmount::Own {
                plus: side(1),
                minus: side(2),
            },
            capped: true,
            line: None,
        };
        change(source, &mut bars);
        series.look.errors = vec![bars];
    });
    if let Some(row) = hidden {
        let state = doc.snapshot()?;
        let Object::Table(mut cells) = state.model().object(source)?.clone() else {
            unreachable!()
        };
        cells
            .grid_mut()
            .rows
            .set_hidden(row..row + 1, true)
            .unwrap();
        doc.edit(state.version(), |tx| {
            tx.replace(source, Object::Table(cells))
        })?;
    }
    draw(&doc, id)
}

#[test]
fn amounts_from_cells_meet_the_points_as_in_excel() -> Result<()> {
    let plain = [["5", "2"], ["10", "4"], ["15", "6"], ["20", "8"]];
    let holes = [["6", "6"], ["", ""], ["text", "text"], ["9", "9"]];
    let signs = [["-5", "-5"], ["8", "8"], ["-3", "-3"], ["4", "4"]];
    let keep = |_: ObjectId, _: &mut ErrorBars| {};
    let shorter = |rows: u32| {
        move |_: ObjectId, bars: &mut ErrorBars| {
            for range in bars.ranges_mut() {
                range.first_row = u32::from(rows == 1);
                range.row_count = rows;
            }
        }
    };
    let list = |_: ObjectId, bars: &mut ErrorBars| {
        let numbers = [1., 2., 3., 4.].map(|n| Some(Scalar::new(n).unwrap()));
        bars.amount = ErrorAmount::Own {
            plus: Some(ErrorSource::List(numbers.to_vec())),
            minus: None,
        };
    };
    let none = Stacking::None;
    let wanted: [(&str, ChartLayout, &[[f64; 2]]); 7] = [
        (
            "both",
            own(plain, None, none, keep)?,
            &[[38., 45.], [46., 60.], [24., 45.], [52., 80.]],
        ),
        // A text is zero, which leaves only the line that closes an end.
        (
            "holes",
            own(holes, None, none, keep)?,
            &[[34., 46.], [51., 69.]],
        ),
        (
            "signs",
            own(signs, None, none, keep)?,
            &[[45., 35.], [42., 58.], [33., 27.], [56., 64.]],
        ),
        (
            "short",
            own(plain, None, none, shorter(2))?,
            &[[38., 45.], [46., 60.]],
        ),
        (
            "single",
            own(plain, None, none, shorter(1))?,
            &[[36., 50.], [46., 60.], [26., 40.], [56., 70.]],
        ),
        (
            "hidden",
            own(plain, Some(1), none, keep)?,
            &[[38., 45.], [24., 45.], [52., 80.]],
        ),
        (
            "list",
            own(plain, None, none, list)?,
            &[[40., 41.], [50., 52.], [30., 33.], [60., 64.]],
        ),
    ];
    for (name, layout, excel) in &wanted {
        let ends = bars(layout, 0);
        assert_eq!(ends.len(), excel.len(), "{name}: {ends:?}");
        for (ours, excel) in ends.iter().zip(*excel) {
            let near = ours.iter().zip(excel).all(|(a, b)| (a - b).abs() < 0.01);
            assert!(near, "{name}: {ours:?}, Excel {excel:?}");
        }
    }
    let axes = wanted[0].1.axes(false).unwrap();
    assert_eq!((axes.y_min, axes.y_max), (0., 90.));
    Ok(())
}

// Two series of Excel 16.0.20625: the longest bar of the whole ends at 137.5 percent.
#[test]
fn an_axis_of_shares_ends_at_the_first_step_beyond_its_error_bars() -> Result<()> {
    let cells = [
        ["40", "20", "5", "2"],
        ["50", "30", "10", "4"],
        ["30", "10", "15", "6"],
        ["60", "15", "20", "8"],
    ];
    let (doc, id, _) = document(cells, ChartKind::Column, |chart, source| {
        let mut first = chart.series[0].clone();
        first.values = Some(range(source, 0));
        first.categories = None;
        first.stacking = Stacking::Percent;
        let mut second = first.clone();
        second.values = Some(range(source, 1));
        let side = |column| Some(ErrorSource::Cells(range(source, column)));
        second.look.errors = vec![ErrorBars {
            across: false,
            sides: ErrorSides::Both,
            amount: ErrorAmount::Own {
                plus: side(2),
                minus: side(3),
            },
            capped: true,
            line: None,
        }];
        chart.series = vec![first, second];
    });
    let layout = draw(&doc, id)?;
    let axes = layout.axes(false).unwrap();
    assert!((axes.y_max - 1.4).abs() < 1e-9 && axes.y_min == 0.);
    let third = bars(&layout, 1)[2];
    assert!((third[0] - 0.85).abs() < 1e-9 && (third[1] - 1.375).abs() < 1e-9);
    Ok(())
}
