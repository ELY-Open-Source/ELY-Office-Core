use super::*;
use eoc_model::{
    BarShape, ChartColor, ChartFill, ChartLine, ColorSource, Scalar, Stacking, View3d,
};

/// Excel's usual view of a chart with depth.
const VIEW: View3d = View3d {
    elevation: 15,
    rotation: 20,
    height: None,
    depth: 100,
    right_angled: true,
    perspective: 30,
    gap_depth: Some(150),
    rows: false,
};
const BLUE: [u8; 3] = [21, 96, 130];

struct Case {
    kind: ChartKind,
    series: usize,
    stacking: Stacking,
    rows: bool,
    shape: BarShape,
}

const COLUMN: Case = Case {
    kind: ChartKind::Column,
    series: 3,
    stacking: Stacking::None,
    rows: false,
    shape: BarShape::Box,
};

fn solid(case: &Case) -> Result<ChartLayout> {
    seen(case, VIEW)
}

fn seen(case: &Case, view: View3d) -> Result<ChartLayout> {
    let (doc, id, _) = document(VALUES, case.kind, |chart, source| {
        chart.look.view = Some(View3d {
            rows: case.rows,
            ..view
        });
        chart.look.gap_width[0] = Some(150);
        let first = chart.series[0].clone();
        chart.series.resize(case.series, first);
        for (i, series) in chart.series.iter_mut().enumerate() {
            series.values = Some(range(source, i as u32 % 2));
            series.stacking = case.stacking;
            series.look.solid = Some(case.shape);
            series.look.shape.fill = Some(ChartFill::Solid(ChartColor {
                source: ColorSource::Rgb(BLUE),
                changes: Vec::new(),
            }));
        }
        let values = if case.kind == ChartKind::Bar {
            &mut chart.primary.x
        } else {
            &mut chart.primary.y
        };
        values.look.major_grid = Some(ChartLine::default());
    });
    draw(&doc, id)
}

/// The width and the height of the back, and the shift from the front, from the first grid line.
fn back(layout: &ChartLayout) -> [f64; 4] {
    let plot = layout.plot();
    let mut lines = layout.marks().iter().filter_map(|mark| match &mark.shape {
        Shape::Stroke { points, .. } if mark.hit.is_none() && points.len() == 3 => Some(points),
        _ => None,
    });
    let line = lines.next().unwrap();
    let (dx, dy) = (line[1].x - line[0].x, line[0].y - line[1].y);
    [plot.right - plot.left, plot.bottom - plot.top, dx, dy]
}

fn faces(layout: &ChartLayout, series: usize, point: usize) -> Vec<(&Vec<Point>, [u8; 4])> {
    let hit = Some(ChartHit {
        series,
        point: Some(point),
    });
    let own = layout.marks().iter().filter(|mark| mark.hit == hit);
    own.filter_map(|mark| match &mark.shape {
        Shape::Polygon(points) => Some((points, mark.rgba)),
        _ => None,
    })
    .collect()
}

fn width(points: &[Point]) -> f64 {
    let xs = points.iter().map(|p| p.x);
    xs.clone().fold(f64::MIN, f64::max) - xs.fold(f64::MAX, f64::min)
}

// Pixels of Excel 16.0.20625 in the seven chart files of tests/fixtures/charts/excel with boxes.
#[test]
fn the_back_of_the_box_is_shifted_as_far_as_in_excel() -> Result<()> {
    let stacked = Stacking::Stacked;
    for (kind, stacking, rows, [along, dx, dy]) in [
        (ChartKind::Column, Stacking::None, false, [985., 47., 35.]),
        (ChartKind::Column, stacked, false, [920., 78., 59.]),
        (
            ChartKind::Column,
            Stacking::Percent,
            false,
            [907., 77., 58.],
        ),
        (ChartKind::Column, Stacking::None, true, [825., 208., 158.]),
        (ChartKind::Bar, Stacking::None, false, [444., 21., 16.]),
        (ChartKind::Bar, stacked, false, [432., 37., 28.]),
        (ChartKind::Bar, Stacking::Percent, false, [433., 37., 28.]),
    ] {
        let layout = solid(&Case {
            kind,
            stacking,
            rows,
            ..COLUMN
        })?;
        let [wide, high, right, up] = back(&layout);
        let scale = along / if kind == ChartKind::Bar { high } else { wide };
        let near = |ours: f64, excel: f64| (ours * scale - excel).abs() < 1. + 0.015 * excel;
        assert!(near(right, dx), "{kind:?} {stacking:?}: {}", right * scale);
        assert!(near(up, dy), "{kind:?} {stacking:?}: {}", up * scale);
    }
    Ok(())
}

// 146081, 104862 and 0c3e52 are the front, the top and the side of the first series in Excel.
#[test]
fn a_box_shows_its_front_its_side_and_its_top_in_the_shades_of_excel() -> Result<()> {
    let layout = solid(&COLUMN)?;
    let faces = faces(&layout, 0, 0);
    assert_eq!(faces.len(), 3);
    let shades = [[20, 96, 129], [12, 62, 82], [16, 72, 98]];
    for ((_, rgba), shade) in faces.iter().zip(shades) {
        for (ours, excel) in rgba.iter().zip(shade) {
            assert!(ours.abs_diff(excel) <= 2, "{rgba:?} {shade:?}");
        }
    }
    let plot = layout.plot();
    let bar = (plot.right - plot.left) / 4. / 4.5;
    assert!((width(faces[0].0) - bar).abs() < 1e-6);
    // The side is as deep as the bar is wide.
    let side = width(faces[1].0);
    assert!((side - bar * 20_f64.to_radians().sin()).abs() < 1e-6);
    Ok(())
}

#[test]
fn rows_hide_the_series_behind_them_and_every_bar_is_hit_on_its_front() -> Result<()> {
    let layout = solid(&Case {
        rows: true,
        ..COLUMN
    })?;
    let order: Vec<_> = layout
        .marks()
        .iter()
        .filter(|mark| matches!(mark.shape, Shape::Polygon(_)))
        .filter_map(|mark| mark.hit)
        .map(|hit| hit.series)
        .collect();
    assert!(order.is_sorted_by(|a, b| a >= b));
    assert_eq!((order[0], order[order.len() - 1]), (2, 0));
    let front = layout.points().iter().filter(|p| p.series == 0);
    for p in front {
        let hit = layout.hit_test(p.position.x, p.position.y).unwrap();
        assert_eq!((hit.series, hit.point), (0, Some(p.point)));
    }
    let side = solid(&COLUMN)?;
    for p in side.points() {
        let hit = side.hit_test(p.position.x, p.position.y).unwrap();
        assert_eq!((hit.series, hit.point), (p.series, Some(p.point)));
    }
    Ok(())
}

#[test]
fn cones_and_pyramids_narrow_over_their_whole_stack() -> Result<()> {
    for shape in [BarShape::Cone, BarShape::Pyramid] {
        let layout = solid(&Case {
            series: 2,
            stacking: Stacking::Stacked,
            shape,
            ..COLUMN
        })?;
        // The first category has 1 and then 2, so a third of the stack is the first series.
        let plot = layout.plot();
        let bar = (plot.right - plot.left) / 4. / 2.5;
        let upper = faces(&layout, 1, 0);
        let ends = upper.iter().flat_map(|(points, _)| points.iter());
        let tip = ends.clone().map(|p| p.y).fold(f64::MAX, f64::min);
        let level: Vec<_> = ends
            .filter(|p| (p.y - tip).abs() < 1e-6)
            .map(|p| p.x)
            .collect();
        assert!(
            level.iter().all(|x| (x - level[0]).abs() < 1e-6),
            "{shape:?}"
        );
        if shape == BarShape::Pyramid {
            let base = upper[0].0;
            assert!((width(base) - bar * 2. / 3.).abs() < 1e-6);
        }
    }
    let single = solid(&Case {
        series: 1,
        shape: BarShape::ConeToMax,
        ..COLUMN
    })?;
    // 1 of at most 8 leaves seven eighths of the width at the end of the first cone.
    let first = faces(&single, 0, 0);
    let top = first.last().unwrap().0;
    let plot = single.plot();
    let bar = (plot.right - plot.left) / 4. / 2.5;
    let round = bar * 7. / 8. * 1_f64.hypot(20_f64.to_radians().sin());
    assert!((width(top) - round).abs() < bar * 0.01);
    single.paint()?;
    Ok(())
}

// The height of the back over the height of the room in Excel, for four categories.
#[test]
fn series_behind_each_other_make_the_box_lower_or_higher_as_in_excel() -> Result<()> {
    let flat = solid(&COLUMN)?;
    let proportion = |layout: &ChartLayout| {
        let [wide, high, ..] = back(layout);
        high / wide
    };
    let usual = proportion(&flat);
    for (series, factor) in [
        (1, 0.5),
        (2, 0.75),
        (3, 0.75),
        (4, 1.),
        (5, 1.),
        (6, 1.25),
        (8, 1.5),
    ] {
        let layout = solid(&Case {
            series,
            rows: true,
            ..COLUMN
        })?;
        let ours = proportion(&layout) / usual;
        assert!((ours - factor).abs() < 0.001, "{series}: {ours}");
    }
    let fixed = View3d {
        height: Some(50),
        ..VIEW
    };
    assert!((proportion(&seen(&COLUMN, fixed)?) - 0.5).abs() < 1e-9);
    Ok(())
}

#[test]
fn a_turned_box_has_its_values_at_the_back_and_one_from_below_no_categories() -> Result<()> {
    let ticks = |layout: &ChartLayout, across: bool| -> Vec<Rect> {
        let own = layout
            .labels()
            .iter()
            .filter(|label| matches!(label.kind, LabelKind::Tick { x, .. } if x == across));
        own.map(|label| label.bounds).collect()
    };
    let turned = seen(
        &COLUMN,
        View3d {
            rotation: 340,
            ..VIEW
        },
    )?;
    let [.., dx, dy] = back(&turned);
    assert!(dx < 0. && dy > 0.);
    let plot = turned.plot();
    let lowest = ticks(&turned, false)
        .iter()
        .map(|bounds| bounds.center().y)
        .fold(f64::MIN, f64::max);
    assert!((lowest - (plot.bottom - dy)).abs() < 1.);
    assert!(
        ticks(&turned, false)
            .iter()
            .all(|b| b.right < plot.left + dx)
    );
    assert_eq!(ticks(&turned, true).len(), 4);
    let below = seen(
        &COLUMN,
        View3d {
            elevation: -20,
            ..VIEW
        },
    )?;
    assert!(ticks(&below, true).is_empty());
    assert!(!ticks(&below, false).is_empty());
    Ok(())
}

// The axes that Excel 16.0.20625 gives flat and deep columns of the same two values.
#[test]
fn an_axis_of_bars_with_depth_ends_at_the_first_step_that_holds_all_values() -> Result<()> {
    for (values, flat, deep) in [
        (["10", "153"], [0., 180.], [0., 160.]),
        (["10", "61"], [0., 70.], [0., 70.]),
        (["-10", "96"], [-20., 120.], [-20., 100.]),
        (["-38", "50"], [-50., 60.], [-40., 50.]),
        (["-96", "10"], [-120., 20.], [-100., 20.]),
        (["90", "100"], [84., 102.], [84., 100.]),
        (["95", "100"], [92., 101.], [92., 100.]),
        (["84", "100"], [75., 105.], [75., 100.]),
        (["0", "7.9"], [0., 9.], [0., 8.]),
    ] {
        let [a, b] = values;
        let table = [a, b, a, b].map(|value| ["", value, "", ""]);
        for (view, excel) in [(None, flat), (Some(VIEW), deep)] {
            let (doc, id, _) = document(table, ChartKind::Column, |chart, _| {
                chart.series[0].categories = None;
                chart.series[0].look.solid = view.map(|_| BarShape::Box);
                chart.look.view = view;
                chart.legend = None;
                chart.title.clear();
            });
            let axes = draw(&doc, id)?.axes(false).unwrap();
            let ours = [axes.y_min, axes.y_max];
            for (a, b) in ours.iter().zip(excel) {
                assert!(
                    (a - b).abs() < 1e-9,
                    "{values:?} {view:?}: {ours:?}, Excel {excel:?}"
                );
            }
        }
    }
    Ok(())
}

// Excel shows all eight labels of chart-column-3d.xlsx, 1.57 times their size apart.
#[test]
fn labels_at_both_ends_of_an_axis_need_one_gap_less_than_there_are_labels() -> Result<()> {
    let (doc, id, _) = document(VALUES, ChartKind::Column, |chart, _| {
        chart.legend = None;
        chart.title.clear();
        let scale = &mut chart.primary.y.look.scale;
        scale.minimum = Some(Scalar::new(0.).unwrap());
        scale.maximum = Some(Scalar::new(70.).unwrap());
        scale.major = Some(Scalar::new(10.).unwrap());
        // A stated size does not shrink with the chart.
        chart.primary.y.look.text.size_hundredths_pt = Some(1_200);
    });
    let style = TextStyle::default();
    let size = 12. * ink::PX_PER_PT;
    let mut close = 0;
    for height in (210..320).step_by(2) {
        let layout = layout(&doc.snapshot()?, id, &mut fonts(), &style, 480, height)?;
        let plot = layout.plot();
        let gap = (plot.bottom - plot.top) / 7.;
        if gap < 1.35 * size {
            continue;
        }
        let value = LabelKind::Tick {
            secondary: false,
            x: false,
        };
        let shown = layout.labels().iter().filter(|label| label.kind == value);
        assert_eq!(shown.count(), 8, "{height}: {gap} for {size}");
        close += usize::from(gap < 1.6 * size);
    }
    assert!(close > 0);
    Ok(())
}

/// Faces of bars by the share of light on them.
fn shades(layout: &ChartLayout) -> std::collections::BTreeSet<u8> {
    let polygons = layout.marks().iter();
    let own = polygons.filter(|mark| matches!(mark.shape, Shape::Polygon(_)));
    // Green holds no highlight that changes the rounded share.
    own.map(|mark| (f64::from(mark.rgba[1]) / f64::from(BLUE[1]) * 20.).round() as u8 * 5)
        .collect()
}

// Excel 16.0.20625 lights the front, the top, the seen side and what is turned away.
#[test]
fn light_comes_from_the_seen_side_in_perspective_and_from_the_right_without() -> Result<()> {
    for (right_angled, rotation, side) in [
        (true, 20, 65),
        (true, 340, 40),
        (false, 20, 65),
        (false, 200, 65),
        (false, 340, 65),
    ] {
        let view = View3d {
            right_angled,
            rotation,
            ..VIEW
        };
        let layout = seen(&COLUMN, view)?;
        let found = shades(&layout);
        assert!(
            found.contains(&side),
            "{right_angled} {rotation}: {found:?}"
        );
        assert!(!found.contains(&(105 - side)), "{rotation}: {found:?}");
        layout.paint()?;
    }
    Ok(())
}

#[test]
fn nearer_bars_hide_farther_ones_from_every_side_in_perspective() -> Result<()> {
    for rotation in [20, 110, 200, 290] {
        for rows in [false, true] {
            let case = Case { rows, ..COLUMN };
            let view = View3d {
                right_angled: false,
                rotation,
                ..VIEW
            };
            let layout = seen(&case, view)?;
            // The place of each bar on the floor, seen along the line of sight.
            let angle = f64::from(rotation).to_radians();
            let away = |hit: ChartHit| {
                let point = hit.point.unwrap() as f64;
                let series = hit.series as f64;
                let (x, back) = if rows {
                    (point, series)
                } else {
                    (point + series * 0.3, 0.)
                };
                back * angle.cos() - x * angle.sin()
            };
            let order: Vec<_> = layout
                .marks()
                .iter()
                .filter(|mark| matches!(mark.shape, Shape::Polygon(_)))
                .filter_map(|mark| mark.hit)
                .collect();
            for pair in order.windows(2) {
                let same_row = !rows || pair[0].series == pair[1].series;
                assert!(
                    !same_row || away(pair[0]) >= away(pair[1]) - 1e-9,
                    "{rotation} {rows}: {pair:?}"
                );
            }
            let plot = layout.plot();
            let middle = plot.center();
            let shown = layout.labels().iter().filter_map(|label| match label.kind {
                LabelKind::Tick { x: false, .. } => Some(label.bounds.center().x),
                _ => None,
            });
            let left = !(90..270).contains(&rotation);
            assert!(shown.clone().count() > 2);
            assert!(shown.clone().all(|x| (x < middle.x) == left), "{rotation}");
        }
    }
    Ok(())
}

// Excel 16.0.20625 takes larger steps the shorter the edge is in the picture.
#[test]
fn a_steeper_view_leaves_fewer_values_on_the_upright_edge() -> Result<()> {
    let mut before = 100;
    for elevation in [15, 70, 85] {
        let view = View3d {
            right_angled: false,
            elevation,
            ..VIEW
        };
        let layout = seen(&COLUMN, view)?;
        let labels = layout.labels().iter().filter_map(|label| match label.kind {
            LabelKind::Tick { x: false, .. } => Some(label.bounds.center().y),
            _ => None,
        });
        let mut places: Vec<_> = labels.collect();
        places.sort_by(f64::total_cmp);
        assert!(
            !places.is_empty() && places.len() < before,
            "{elevation}: {places:?}"
        );
        let size = 0.8 * 16.;
        assert!(
            places.windows(2).all(|pair| pair[1] - pair[0] > 0.8 * size),
            "{elevation}"
        );
        before = places.len();
    }
    Ok(())
}
