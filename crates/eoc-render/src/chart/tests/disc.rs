use super::*;
use eoc_model::{ChartColor, ChartFill, ChartLine, ColorSource, View3d};

fn disc(setup: impl FnOnce(&mut Chart)) -> Result<ChartLayout> {
    let (doc, id, _) = document(VALUES, ChartKind::Pie, |chart, _| {
        chart.title.clear();
        chart.legend = None;
        chart.look.view = Some(View3d {
            elevation: 30,
            ..View3d::default()
        });
        setup(chart);
    });
    draw(&doc, id)
}

fn faces(layout: &ChartLayout, point: usize) -> Vec<[u8; 4]> {
    let hit = Some(ChartHit {
        series: 0,
        point: Some(point),
    });
    let own = layout.marks().iter().filter(|mark| mark.hit == hit);
    own.filter(|mark| matches!(mark.shape, Shape::Polygon(_)))
        .map(|mark| mark.rgba)
        .collect()
}

/// The left and the right end of all slices.
fn extent(layout: &ChartLayout) -> [f64; 2] {
    let mut ends = [f64::MAX, f64::MIN];
    for mark in layout.marks().iter().filter(|mark| mark.hit.is_some()) {
        if let Shape::Polygon(points) = &mark.shape {
            for p in points {
                ends = [ends[0].min(p.x), ends[1].max(p.x)];
            }
        }
    }
    ends
}

#[test]
fn a_pie_with_depth_is_hit_on_its_slices_and_shows_its_wall_only_in_front() -> Result<()> {
    let layout = disc(|_| {})?;
    assert_eq!(layout.points().len(), 4);
    for (index, p) in layout.points().iter().enumerate() {
        let hit = ChartHit {
            series: 0,
            point: Some(index),
        };
        assert_eq!(layout.hit_test(p.position.x, p.position.y), Some(hit));
    }
    // 2, 5, 3 and 8 of 18 start at the back: only the first slice has no wall in front.
    assert_eq!(faces(&layout, 0).len(), 1);
    assert!((1..4).all(|point| faces(&layout, point).len() > 10));
    // In a chart of this shape the width of the room holds the disc, but for a fortieth.
    let (plot, [left, right]) = (layout.plot(), extent(&layout));
    let filled = (right - left) / (plot.right - plot.left);
    assert!((filled - 0.975).abs() < 0.005, "{filled}");
    assert!((0.5 * (left + right) - plot.center().x).abs() < 1.);
    Ok(())
}

#[test]
fn a_pie_with_depth_turns_with_its_view_and_not_with_the_angle_of_a_flat_one() -> Result<()> {
    let first = |rotation, angle| -> Result<Point> {
        let layout = disc(|chart| {
            chart.look.view = chart.look.view.map(|view| View3d { rotation, ..view });
            chart.look.first_angle = angle;
        })?;
        Ok(layout.points()[0].position)
    };
    let (usual, turned) = (first(0, 0)?, first(180, 0)?);
    assert!(usual.x > 340. && turned.x < 340. && turned.y > usual.y);
    let same = first(0, 90)?;
    assert_eq!((same.x, same.y), (usual.x, usual.y));
    Ok(())
}

#[test]
fn slices_moved_out_show_their_sides_and_keep_the_size_of_the_whole() -> Result<()> {
    let whole = disc(|_| {})?;
    let apart = disc(|chart| chart.series[0].look.explosion = Some(50))?;
    // The third slice lies in front and hides both of its sides.
    for point in [0, 1, 3] {
        assert!(faces(&apart, point).len() > faces(&whole, point).len());
    }
    let extent = |layout| {
        let [left, right] = extent(layout);
        right - left
    };
    let (one, other) = (extent(&whole), extent(&apart));
    assert!(other <= one + 1. && other > 0.9 * one, "{one} {other}");
    Ok(())
}

#[test]
fn labels_and_lines_of_a_pie_with_depth_are_drawn() -> Result<()> {
    let layout = disc(|chart| {
        chart.series[0].labels.value = true;
        chart.series[0].look.shape.line = Some(ChartLine {
            fill: Some(ChartFill::Solid(ChartColor {
                source: ColorSource::Rgb([255; 3]),
                changes: Vec::new(),
            })),
            ..ChartLine::default()
        });
    })?;
    let labels = layout.labels().iter();
    let labels = labels.filter(|label| matches!(label.kind, LabelKind::Data(_)));
    let texts: Vec<_> = labels.map(|label| label.text.as_str()).collect();
    assert_eq!(texts, ["2", "5", "3", "8"]);
    let strokes = layout
        .marks()
        .iter()
        .filter(|mark| mark.hit.is_some() && matches!(mark.shape, Shape::Stroke { .. }));
    assert!(strokes.count() >= 7);
    Ok(())
}

// Slices of 40, 25, 20 and 15 percent, and the strongest part of the color of their sides in
// Excel 16.0.20625. The second slice hides both of its own.
#[test]
fn sides_of_moved_slices_have_the_shades_of_excel() -> Result<()> {
    let values = [
        ["1", "40", "200", "x"],
        ["2", "25", "300", "y"],
        ["4", "20", "600", "z"],
        ["8", "15", "100", "n"],
    ];
    let (doc, id, _) = document(values, ChartKind::Pie, |chart, _| {
        chart.look.view = Some(View3d {
            elevation: 30,
            ..View3d::default()
        });
        let look = &mut chart.series[0].look;
        look.explosion = Some(50);
        look.shape.fill = Some(ChartFill::Solid(ChartColor {
            source: ColorSource::Rgb([255, 0, 0]),
            changes: Vec::new(),
        }));
    });
    let layout = draw(&doc, id)?;
    for (point, shade) in [(0, 102), (2, 133), (3, 102)] {
        let hit = Some(ChartHit {
            series: 0,
            point: Some(point),
        });
        // The sides are drawn first, each with its four corners, and the last of them is in front.
        let own = layout.marks().iter().filter(|mark| mark.hit == hit);
        let faces = own.filter_map(|mark| match &mark.shape {
            Shape::Polygon(points) => Some((points.len(), mark.rgba[0])),
            _ => None,
        });
        let sides: Vec<_> = faces.take_while(|face| face.0 == 4).collect();
        let found = sides.iter().any(|side| side.1.abs_diff(shade) <= 1);
        assert!(found, "{point}: {sides:?}");
    }
    Ok(())
}
