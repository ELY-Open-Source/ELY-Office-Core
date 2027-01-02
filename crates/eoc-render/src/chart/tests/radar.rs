//! Measured in Excel 16.0.20625.
use super::*;
use eoc_model::{Blanks, ChartColor, ChartFill, ChartLine};

const PT: f64 = 4. / 3.;
/// Largest value, letters of the values, height of the chart, step and end of the scale.
const STEPS: &str = include_str!("../../../../../tests/fixtures/charts/radar_steps.tsv");

fn small(chart: &mut Chart) {
    chart.title.clear();
    chart.legend = None;
    for axis in [&mut chart.primary.x, &mut chart.primary.y] {
        axis.look.text.size_hundredths_pt = Some(900);
    }
    chart.primary.y.look.major_grid = Some(ChartLine::default());
}

fn web(kind: ChartKind, setup: impl FnOnce(&mut Chart)) -> Result<ChartLayout> {
    let (doc, id, _) = document(VALUES, kind, |chart, _| {
        small(chart);
        setup(chart);
    });
    draw(&doc, id)
}

fn ticks(layout: &ChartLayout, x: bool) -> Vec<&ChartLabel> {
    let kind = LabelKind::Tick {
        secondary: false,
        x,
    };
    layout.labels().iter().filter(|l| l.kind == kind).collect()
}

fn strokes(layout: &ChartLayout, series: bool) -> Vec<(&[Point], bool)> {
    let marks = layout.marks().iter().filter(|m| m.hit.is_some() == series);
    marks
        .filter_map(|mark| match &mark.shape {
            Shape::Stroke { points, closed, .. } => Some((&points[..], *closed)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_web_fills_the_height_but_for_its_names() -> Result<()> {
    let layout = web(ChartKind::Radar, |_| {})?;
    let radius = (0.5 * 312. - 5.71 - 1.5383 * 9.) * PT;
    let plot = layout.plot();
    assert!((0.5 * (plot.bottom - plot.top) - radius).abs() < 0.2);
    assert!((plot.center().x - 340.).abs() < 1e-6 && (plot.center().y - 208.).abs() < 1e-6);
    // The scale ends at the largest value, and every step has a ring.
    let values = ticks(&layout, false);
    let texts: Vec<_> = values.iter().map(|label| label.text.as_str()).collect();
    assert_eq!(texts, ["0", "1", "2", "3", "4", "5", "6", "7", "8"]);
    for (step, label) in values.iter().enumerate() {
        let ring = 208. - radius * step as f64 / 8.;
        assert!((label.bounds.center().y - ring).abs() < 0.5);
        assert!((340. - label.bounds.right - 9.07 * PT).abs() < 1.);
    }
    let (rings, spokes): (Vec<_>, Vec<_>) = strokes(&layout, false)
        .into_iter()
        .partition(|(_, closed)| *closed);
    assert_eq!((rings.len(), spokes.len()), (8, 4));
    assert!(rings.iter().all(|(points, _)| points.len() == 4));
    // Names stand above, beside, below and beside their corners.
    let names = ticks(&layout, true);
    let places: Vec<_> = names.iter().map(|label| label.bounds).collect();
    assert!(places[0].bottom < plot.top && places[2].top > plot.bottom);
    assert!((places[1].left - plot.right - 4.36 * PT).abs() < 1.);
    assert!((plot.left - places[3].right - 4.36 * PT).abs() < 1.);
    // 2, 5, 3 and 8 of 8 upwards, to the right, downwards and to the left.
    let at: Vec<_> = layout.points().iter().map(|p| p.anchor).collect();
    for (p, (dx, dy)) in at.iter().zip([(0., -2.), (5., 0.), (0., 3.), (-8., 0.)]) {
        assert!((p.x - 340. - dx / 8. * radius).abs() < 1e-6);
        assert!((p.y - 208. - dy / 8. * radius).abs() < 1e-6);
    }
    let hidden = web(ChartKind::Radar, |chart| chart.primary.x.hidden = true)?;
    let wide = 0.5 * (hidden.plot().bottom - hidden.plot().top);
    assert!((wide - (0.5 * 312. - 11.) * PT).abs() < 1e-6);
    Ok(())
}

#[test]
fn the_steps_of_a_web_are_those_of_excel() -> Result<()> {
    let (mut all, mut same) = (0, 0);
    for line in STEPS.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').collect();
        let [largest, letters, height, step, end] = fields[..] else {
            panic!("{line}")
        };
        let values = [["", "4", "", "a"], ["", "5", "", "b"], ["", "6", "", "c"]];
        let values = [values[0], values[1], values[2], ["", largest, "", "d"]];
        let (doc, id, _) = document(values, ChartKind::Radar, |chart, _| {
            small(chart);
            let size = letters.parse::<u32>().unwrap() * 100;
            chart.primary.y.look.text.size_hundredths_pt = Some(size);
        });
        let high = (height.parse::<f64>().unwrap() * PT).round() as u32;
        let layout = layout(
            &doc.snapshot()?,
            id,
            &mut fonts(),
            &TextStyle::default(),
            560,
            high,
        )?;
        let labels = ticks(&layout, false);
        let number = |at: usize| labels[at].text.parse::<f64>().unwrap();
        let own = (number(1), number(labels.len() - 1));
        all += 1;
        same += usize::from(own == (step.parse().unwrap(), end.parse().unwrap()));
    }
    assert_eq!(all, 648);
    // The others lie within nine points of a height where Excel changes the step.
    assert!(same >= 620, "{same} of {all}");
    Ok(())
}

#[test]
fn a_line_returns_to_its_first_point_and_a_gap_opens_it() -> Result<()> {
    let whole = web(ChartKind::Radar, |_| {})?;
    let [(points, true)] = strokes(&whole, true)[..] else {
        panic!()
    };
    assert_eq!(points.len(), 4);
    let mut values = VALUES;
    values[1][1] = "";
    let gap = |kind, blanks| -> Result<ChartLayout> {
        let (doc, id, _) = document(values, kind, |chart, _| {
            small(chart);
            chart.look.blanks = blanks;
        });
        draw(&doc, id)
    };
    let open = gap(ChartKind::Radar, Blanks::Gap)?;
    let [(points, false)] = strokes(&open, true)[..] else {
        panic!()
    };
    assert_eq!(points.len(), 3);
    let joined = gap(ChartKind::Radar, Blanks::Span)?;
    let [(points, true)] = strokes(&joined, true)[..] else {
        panic!()
    };
    assert_eq!(points.len(), 3);
    // A filled web goes through the middle instead.
    let filled = gap(ChartKind::FilledRadar, Blanks::Gap)?;
    let sheet = filled.marks().iter().find_map(|mark| match &mark.shape {
        Shape::Polygon(points) if mark.hit.is_some() => Some(points.clone()),
        _ => None,
    });
    let sheet = sheet.unwrap();
    assert_eq!(sheet.len(), 4);
    assert!((sheet[1].x - 340.).abs() < 1e-6 && (sheet[1].y - 208.).abs() < 1e-6);
    Ok(())
}

#[test]
fn the_line_of_the_values_is_drawn_along_every_ray_between_areas_and_lines() -> Result<()> {
    let green = [0, 128, 0, 255];
    let layout = web(ChartKind::FilledRadar, |chart| {
        let mut line = chart.series[0].clone();
        line.kind = ChartKind::Radar;
        chart.series.push(line);
        chart.primary.y.look.line = Some(ChartLine {
            fill: Some(ChartFill::Solid(ChartColor::rgb([0, 128, 0]))),
            ..ChartLine::default()
        });
    })?;
    let place = |found: &dyn Fn(&Mark) -> bool| layout.marks().iter().position(found).unwrap();
    let area = place(&|m| m.hit.is_some() && matches!(m.shape, Shape::Polygon(_)));
    let spoke = place(&|m| m.rgba == green);
    let line = place(&|m| m.hit.is_some() && matches!(m.shape, Shape::Stroke { .. }));
    assert!(area < spoke && spoke < line);
    let spokes = layout.marks().iter().filter(|m| m.rgba == green);
    assert_eq!(spokes.count(), 4);
    // Both kinds keep their points under the pointer.
    for p in layout.points() {
        let hit = layout.hit_test(p.anchor.x, p.anchor.y);
        assert_eq!(hit.and_then(|hit| hit.point), Some(p.point));
    }
    Ok(())
}

#[test]
fn labels_stand_beyond_their_points_and_long_names_take_two_lines() -> Result<()> {
    let layout = web(ChartKind::Radar, |chart| {
        chart.series[0].labels.value = true;
        chart.series[0].look.labels.text.size_hundredths_pt = Some(900);
    })?;
    for label in layout.labels() {
        let LabelKind::Data(hit) = label.kind else {
            continue;
        };
        let p = layout.points()[hit.point.unwrap()].anchor;
        let center = label.bounds.center();
        let distance = (center.x - p.x).hypot(center.y - p.y);
        assert!((distance - 21.55 * PT).abs() < 1., "{distance}");
    }
    let mut values = VALUES;
    values[0][3] = "A name that is so long that it needs more than one line";
    let (doc, id, _) = document(values, ChartKind::Radar, |chart, _| small(chart));
    let long = draw(&doc, id)?;
    assert!(ticks(&long, true)[0].text.contains('\n'));
    let lost = layout.plot().bottom - layout.plot().top - long.plot().bottom + long.plot().top;
    assert!(lost > 2. * 9. * PT && lost < 2. * 13. * PT, "{lost}");
    Ok(())
}
