use super::*;
use crate::chart::fit::{in_slice, sides};
use eoc_model::{LabelLook, PointLabel, PointLook};

/// Half the boxes of "Name 10" and "A longer name 1" in Calibri of nine points.
const SHORT: [f64; 2] = [19.5, 7.];
const LONG: [f64; 2] = [33., 7.];

// Middles of labels in Excel 16.0.20625, to the right of the middle of the pie and above it.
#[test]
fn labels_go_where_excel_puts_them_in_narrow_and_wide_slices() {
    for (half, angle, spread, place) in [
        (SHORT, 45., 50., [58.9, 53.2]),
        (SHORT, 45., 100., [59.6, 48.7]),
        (SHORT, 45., 330., [59.6, 48.7]),
        (SHORT, 20., 60., [29.6, 77.2]),
        (SHORT, 20., 130., [34.9, 66.7]),
        (SHORT, 20., 240., [37.1, 63.]),
        (SHORT, 70., 180., [73.9, 26.2]),
        (SHORT, 135., 100., [59.6, -49.5]),
        (SHORT, 180., 100., [-0.4, -86.3]),
        (LONG, 45., 50., [52.8, 41.2]),
        (LONG, 45., 130., [54.3, 30.]),
        (LONG, 20., 100., [32.6, 59.2]),
        (LONG, 90., 70., [65.6, -0.8]),
        (LONG, 180., 70., [-0.4, -84.]),
    ] {
        let angle_in = f64::to_radians(angle);
        let ([x, y], way) = in_slice(99.1, angle_in, sides(angle_in, spread / 360.), half);
        let apart = (x - place[0]).hypot(y - place[1]);
        assert!(
            way > 0. && apart < 3.,
            "{angle} {spread}: {x:.1}, {y:.1} is {apart:.1} away"
        );
    }
    let bare = |[wide, high]: [f64; 2]| [wide - 3., high - 1.5];
    for (half, angle, spread, fits) in [
        (SHORT, 45., 15., false),
        (SHORT, 90., 15., true),
        (SHORT, 180., 15., false),
        (SHORT, 180., 25., true),
        (LONG, 90., 15., false),
        (LONG, 90., 25., true),
        (LONG, 180., 35., false),
        (LONG, 180., 50., true),
    ] {
        let angle_in = f64::to_radians(angle);
        let sides = sides(angle_in, spread / 360.);
        let (_, way) = in_slice(100.1, angle_in, sides, bare(half));
        assert_eq!(way >= 0., fits, "{angle} {spread}: {way:.1}");
    }
}

fn labelled(kind: ChartKind, texts: &[&str], angle: Option<i32>) -> Result<Vec<(String, Rect)>> {
    let (doc, id, _) = document(VALUES, kind, |chart, _| {
        chart.title.clear();
        chart.legend = None;
        let look = &mut chart.series[0].look;
        let mut own_look = LabelLook::default();
        own_look.text.angle = angle;
        for (point, text) in texts.iter().enumerate() {
            let label = PointLabel {
                deleted: false,
                shown: DataLabels::default(),
                look: own_look.clone(),
                text: Some((*text).into()),
            };
            let own = PointLook {
                label: Some(label),
                ..Default::default()
            };
            look.points.insert(point as u32, own);
        }
    });
    let layout = draw(&doc, id)?;
    let labels = layout.labels().iter();
    let labels = labels.filter(|label| matches!(label.kind, LabelKind::Data(_)));
    Ok(labels.map(|l| (l.text.clone(), l.bounds)).collect())
}

// A box is at most a fifth as wide as the chart and half as high, in Excel 16.0.20625.
#[test]
fn long_labels_break_into_lines_and_are_cut_at_half_the_height() -> Result<()> {
    let [width, height] = [0.2 * 680., 0.5 * 416.];
    let words = "one two three four five six seven eight nine ten eleven twelve";
    let solid = "1234567890".repeat(4);
    let endless = "one two three ".repeat(40);
    let blocks = "12345678".repeat(60);
    for kind in [ChartKind::Column, ChartKind::Line, ChartKind::Pie] {
        let labels = labelled(kind, &[words, &solid, &endless, &blocks], None)?;
        let [words_in, solid_in, endless_in, blocks_in] = labels.as_slice() else {
            panic!("every point has a label");
        };
        for (text, bounds) in &labels {
            assert!(bounds.right - bounds.left <= width, "{kind:?} {text}");
            assert!(bounds.bottom - bounds.top <= height, "{kind:?} {text}");
        }
        assert!(words_in.0.contains('\n'));
        assert_eq!(words_in.0.replace('\n', " "), words);
        assert!(solid_in.0.contains('\n'));
        assert_eq!(solid_in.0.replace('\n', ""), solid);
        assert!(endless_in.0.ends_with(" \u{2026}"), "{}", endless_in.0);
        assert!(endless.starts_with(&endless_in.0.replace('\n', " ").replace(" \u{2026}", "")));
        let cut = blocks_in.0.replace('\n', "");
        let cut = cut.strip_suffix('\u{2026}').expect("cut off");
        assert!(blocks.starts_with(cut), "{cut}");
        let high = blocks_in.1.bottom - blocks_in.1.top;
        assert!(high > 0.8 * height, "{high} of {height}");
    }
    Ok(())
}

#[test]
fn an_upright_label_may_run_along_half_the_height() -> Result<()> {
    let text = "1234567890".repeat(8);
    let flat = &labelled(ChartKind::Column, &[&text], None)?[0];
    let upright = &labelled(ChartKind::Column, &[&text], Some(-5_400_000))?[0];
    let high = upright.1.bottom - upright.1.top;
    assert!(high > 0.2 * 680. && high <= 0.5 * 416., "{high}");
    assert!(upright.0.lines().count() < flat.0.lines().count());
    Ok(())
}

// Excel 16.0.20625 joins the parts of a label with a comma, but a name and its share stand on two lines.
#[test]
fn parts_of_a_label_are_joined_as_excel_does_when_the_file_names_no_separator() -> Result<()> {
    let first = |kind, shown: DataLabels| -> Result<String> {
        let (doc, id, _) = document(VALUES, kind, |chart, _| chart.series[0].labels = shown);
        let layout = draw(&doc, id)?;
        let mut labels = layout.labels().iter();
        let label = labels.find(|label| matches!(label.kind, LabelKind::Data(_)));
        Ok(label.expect("a label").text.clone())
    };
    let name = DataLabels {
        category: true,
        ..Default::default()
    };
    let share = DataLabels {
        percent: true,
        ..name
    };
    let value = DataLabels {
        value: true,
        ..name
    };
    assert_eq!(first(ChartKind::Column, value)?, "x, 2");
    assert_eq!(first(ChartKind::Pie, value)?, "x, 2");
    let text = first(ChartKind::Pie, share)?;
    assert!(text.starts_with("x\n") && text.ends_with('%'), "{text}");
    Ok(())
}

#[test]
fn a_label_of_a_single_slice_makes_room_around_the_pie() -> Result<()> {
    let radius = |texts: &[&str]| -> Result<f64> {
        let (doc, id, _) = document(VALUES, ChartKind::Pie, |chart, _| {
            for (point, text) in texts.iter().enumerate() {
                let label = PointLabel {
                    deleted: false,
                    shown: DataLabels::default(),
                    look: LabelLook::default(),
                    text: Some((*text).into()),
                };
                let own = PointLook {
                    label: Some(label),
                    ..Default::default()
                };
                chart.series[0].look.points.insert(point as u32, own);
            }
        });
        let layout = draw(&doc, id)?;
        let mut marks = layout.marks().iter();
        let outer = marks.find_map(|mark| match mark.shape {
            Shape::Sector { outer, .. } => Some(outer),
            _ => None,
        });
        Ok(outer.expect("a slice"))
    };
    let (free, taken) = (radius(&[])?, radius(&["x"])?);
    assert!((taken - (0.875 * free - 1.34 * ink::PX_PER_PT)).abs() < 1e-6);
    Ok(())
}
