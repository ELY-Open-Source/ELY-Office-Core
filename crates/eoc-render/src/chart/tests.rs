mod disc;
mod errors;
mod fit;
mod radar;
mod solid;
mod table;

use super::*;
use eoc_model::{
    CalculatedValue, Cell, CellAddress, CellRange, Crossing, DataLabels, Document, Format,
    LegendPosition, Model, Series, Style, Table, TickMark, Trendline,
};
use eoc_text::ChartWord;

const LATN: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
const VALUES: [[&str; 4]; 4] = [
    ["1", "2", "200", "x"],
    ["2", "5", "300", "y"],
    ["4", "3", "600", "z"],
    ["8", "8", "100", "n"],
];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into()).unwrap();
    fonts
}

fn table(values: [[&str; 4]; 4]) -> Object {
    let mut table = Table::new(4, 4).unwrap();
    for (row, cells) in values.iter().enumerate() {
        for (col, text) in cells.iter().enumerate() {
            table
                .set(
                    row as u32,
                    col as u32,
                    Cell {
                        text: text.to_string(),
                        ..Cell::default()
                    },
                )
                .unwrap();
        }
    }
    Object::Table(table)
}

fn range(table: ObjectId, first_column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column,
        row_count: 4,
        column_count: 1,
    }
}

fn document(
    values: [[&str; 4]; 4],
    kind: ChartKind,
    setup: impl FnOnce(&mut Chart, ObjectId),
) -> (Document, ObjectId, ObjectId) {
    let mut model = Model::default();
    let source = model.insert(table(values)).unwrap();
    let mut series = Series::new("a".into(), kind, range(source, 1));
    series.categories = Some(range(
        source,
        if kind == ChartKind::Scatter { 0 } else { 3 },
    ));
    let mut chart = Chart::new("x+y".into(), vec![series]);
    setup(&mut chart, source);
    let id = model.insert(Object::Chart(chart)).unwrap();
    (Document::new(model).unwrap(), id, source)
}

fn draw(doc: &Document, id: ObjectId) -> Result<ChartLayout> {
    layout(
        &doc.snapshot()?,
        id,
        &mut fonts(),
        &TextStyle::default(),
        680,
        416,
    )
}

fn pixel(image: &ImagePage, p: Point) -> [u8; 4] {
    image.rgba.as_chunks::<4>().0[p.y as usize * image.width as usize + p.x as usize]
}

#[test]
fn all_seven_kinds_paint_at_source_hits_and_distinguish_the_doughnut_hole() -> Result<()> {
    for kind in [
        ChartKind::Column,
        ChartKind::Bar,
        ChartKind::Line,
        ChartKind::Area,
        ChartKind::Scatter,
        ChartKind::Pie,
        ChartKind::Doughnut,
    ] {
        let (doc, id, _) = document(VALUES, kind, |_, _| {});
        let chart = draw(&doc, id)?;
        assert_eq!(chart.points().len(), 4);
        let image = chart.paint()?;
        assert_eq!(image.rgba.len(), 680 * 416 * 4);
        for (index, p) in chart.points().iter().enumerate() {
            assert_eq!(p.kind, kind);
            assert_eq!(
                chart.hit_test(p.position.x, p.position.y),
                Some(ChartHit {
                    series: 0,
                    point: Some(index)
                })
            );
            assert_eq!(pixel(&image, p.position), p.rgba);
        }
        let c = chart.plot().center();
        if circular(kind) {
            assert_eq!(chart.axes(false), None);
            assert_eq!(pixel(&image, c) == [255; 4], kind == ChartKind::Doughnut);
            assert_eq!(
                chart.hit_test(c.x, c.y).is_none(),
                kind == ChartKind::Doughnut
            );
        } else {
            assert_eq!(
                chart.axes(false).unwrap().horizontal,
                kind == ChartKind::Bar
            );
        }
        if kind == ChartKind::Scatter {
            let p = chart.points();
            let dx = p[1].anchor.x - p[0].anchor.x;
            assert!((p[3].anchor.x - p[2].anchor.x - dx * 4.).abs() < 1e-7);
        }
        assert_eq!(chart.hit_test(f64::NAN, 0.), None);
        assert_eq!(chart.hit_test(680., 0.), None);
    }
    Ok(())
}

#[test]
fn combination_uses_independent_axes_reversal_titles_legend_and_data_labels() -> Result<()> {
    for legend in [
        LegendPosition::Left,
        LegendPosition::Right,
        LegendPosition::Top,
        LegendPosition::Bottom,
        LegendPosition::TopRight,
    ] {
        let (doc, id, _) = document(VALUES, ChartKind::Column, |chart, source| {
            chart.legend = Some(legend);
            chart.primary.x.title = "x".into();
            chart.primary.y.title = "y".into();
            chart.primary.x.reversed = true;
            chart.secondary.y.reversed = true;
            chart.secondary.x.hidden = true;
            chart.secondary.y.title = "z".into();
            let mut line = Series::new("b".into(), ChartKind::Line, range(source, 2));
            line.secondary = true;
            line.name_cell = Some(CellAddress {
                table: source,
                row: 3,
                column: 3,
            });
            line.categories = Some(range(source, 3));
            line.labels = DataLabels {
                value: true,
                category: true,
                series: true,
                percent: false,
            };
            chart.series.push(line);
        });
        let c = draw(&doc, id)?;
        assert!(c.axes(false).unwrap().y_max < c.axes(true).unwrap().y_max);
        assert!(c.points()[0].anchor.x > c.points()[1].anchor.x);
        assert!(c.points()[4].anchor.y < c.points()[5].anchor.y);
        assert_eq!(c.data().series[1].name, "n");
        assert_eq!(
            c.labels()
                .iter()
                .filter(|l| matches!(l.kind, LabelKind::AxisTitle { .. }))
                .count(),
            3
        );
        assert!(c.labels().iter().any(|l| l.text == "n, z, 600"));
        assert!(
            c.labels()
                .iter()
                .any(|l| l.kind == LabelKind::Title && l.text == "x+y")
        );
        assert!(!c.labels().iter().any(|l| matches!(
            l.kind,
            LabelKind::Tick {
                secondary: true,
                x: true
            }
        )));
        let hit = ChartHit {
            series: 1,
            point: None,
        };
        let label = c
            .labels()
            .iter()
            .find(|l| l.kind == LabelKind::Legend(hit))
            .unwrap();
        let p = label.bounds.center();
        assert_eq!(c.hit_test(p.x, p.y), Some(hit));
        match legend {
            LegendPosition::Left => assert!(p.x < c.plot().left),
            LegendPosition::Right | LegendPosition::TopRight => assert!(p.x > c.plot().right),
            LegendPosition::Top => assert!(p.y < c.plot().top),
            LegendPosition::Bottom => assert!(p.y > c.plot().bottom),
        }
        let image = c.paint()?;
        assert!(image.rgba.as_chunks::<4>().0.contains(&label.rgba));
    }
    Ok(())
}

#[test]
fn gaps_are_not_connected_or_renumbered_and_negative_bars_cross_zero() -> Result<()> {
    let mut values = VALUES;
    values[1][1] = "";
    values[2][1] = "-3";
    for kind in [ChartKind::Line, ChartKind::Area, ChartKind::Bar] {
        let (doc, id, _) = document(values, kind, |_, _| {});
        let c = draw(&doc, id)?;
        assert_eq!(
            c.points().iter().map(|v| v.point).collect::<Vec<_>>(),
            [0, 2, 3]
        );
        let axes = c.axes(false).unwrap();
        let empty = axes.observation(c.plot(), Point { x: 2., y: -0.5 });
        assert_eq!(c.hit_test(empty.x, empty.y), None);
        if kind == ChartKind::Bar {
            let zero = axes.project(c.plot(), Point { x: 0., y: 3. });
            assert!(c.points()[1].position.x < zero.x);
            assert!(c.points()[0].position.x > zero.x);
        } else {
            let filled = axes.project(c.plot(), Point { x: 3.75, y: 3. });
            assert_eq!(
                c.hit_test(filled.x, filled.y).is_some(),
                kind == ChartKind::Area
            );
            if kind == ChartKind::Area {
                let image = c.paint()?;
                let pixel = pixel(&image, filled);
                assert!(pixel[0] < 255 && pixel[0] > palette(0)[0]);
            }
        }
    }
    Ok(())
}

#[test]
fn calculated_and_edited_ranges_rebuild_geometry_without_altering_the_old_snapshot() -> Result<()> {
    let (doc, id, source) = document(VALUES, ChartKind::Column, |_, _| {});
    let a = draw(&doc, id)?;
    let original = a.paint()?;
    let at = CellAddress {
        table: source,
        row: 0,
        column: 1,
    };
    let calculation = doc.begin_calculation(a.data().version)?;
    doc.publish_calculation(calculation, [(at, CalculatedValue::Number(7.))])?;
    let b = draw(&doc, id)?;
    assert_eq!(b.data().series[0].values[0], Some(7.));
    assert_ne!(a.data().version, b.data().version);
    assert!(b.points()[0].anchor.y < a.points()[0].anchor.y);
    assert_ne!(original, b.paint()?);
    let mut replacement = VALUES;
    replacement[0][1] = "3";
    doc.edit(b.data().version, |tx| {
        tx.replace(source, table(replacement))
    })?;
    let after = draw(&doc, id)?;
    assert_eq!(after.data().series[0].values[0], Some(3.));
    assert_eq!(a.data().series[0].values[0], Some(2.));
    assert_eq!(a.paint()?, original);
    Ok(())
}

#[test]
fn bar_axis_titles_ticks_and_reversal_use_physical_x_and_y_on_both_sides() -> Result<()> {
    let (doc, id, _) = document(VALUES, ChartKind::Bar, |chart, source| {
        chart.primary.x.title = "u".into();
        chart.primary.y.title = "v".into();
        chart.primary.x.reversed = true;
        // Reversal moves a crossing axis to the other side unless the crossing moves back.
        chart.primary.y.look.crossing = Crossing::Maximum;
        chart.secondary.x.look.crossing = Crossing::Origin;
        chart.secondary.x.title = "p".into();
        chart.secondary.y.title = "q".into();
        chart.secondary.y.reversed = true;
        let mut bar = Series::new("b".into(), ChartKind::Bar, range(source, 2));
        bar.secondary = true;
        bar.categories = Some(range(source, 3));
        chart.series.push(bar);
    });
    let c = draw(&doc, id)?;
    let plot = c.plot();
    assert!(c.points()[0].anchor.x > c.points()[1].anchor.x);
    assert!(c.points()[0].anchor.y > c.points()[1].anchor.y);
    assert!(c.points()[4].anchor.x < c.points()[5].anchor.x);
    assert!(c.points()[4].anchor.y < c.points()[5].anchor.y);
    for p in c.points() {
        assert_eq!(
            c.hit_test(p.position.x, p.position.y),
            Some(ChartHit {
                series: p.series,
                point: Some(p.point)
            })
        );
    }
    for (secondary, x, name) in [
        (false, true, "u"),
        (false, false, "v"),
        (true, true, "p"),
        (true, false, "q"),
    ] {
        let label = c
            .labels()
            .iter()
            .find(|l| l.kind == LabelKind::AxisTitle { secondary, x })
            .unwrap();
        assert_eq!(label.text, name);
        assert_eq!(label.vertical, !x);
        match (secondary, x) {
            (false, true) => assert!(label.bounds.top > plot.bottom),
            (false, false) => assert!(label.bounds.right < plot.left),
            (true, true) => assert!(label.bounds.bottom < plot.top),
            (true, false) => assert!(label.bounds.left > plot.right),
        }
        let mut ticks = c
            .labels()
            .iter()
            .filter(|l| l.kind == LabelKind::Tick { secondary, x });
        if x {
            assert!(ticks.all(|l| l.text.parse::<f64>().is_ok()));
        } else {
            assert_eq!(
                ticks.map(|l| l.text.as_str()).collect::<Vec<_>>(),
                ["x", "y", "z", "n"]
            );
        }
        let axes = c.axes(secondary).unwrap();
        assert!(axes.x_max >= if secondary { 600. } else { 8. });
        assert_eq!((axes.y_min, axes.y_max), (0.5, 4.5));
    }
    c.paint()?;
    Ok(())
}

#[test]
fn reversing_an_axis_moves_the_axis_that_crosses_it() -> Result<()> {
    for reversed in [false, true] {
        let (doc, id, _) = document(VALUES, ChartKind::Column, |chart, _| {
            chart.primary.x.reversed = reversed;
            chart.primary.y.title = "v".into();
        });
        let c = draw(&doc, id)?;
        let kind = LabelKind::AxisTitle {
            secondary: false,
            x: false,
        };
        let title = c.labels().iter().find(|l| l.kind == kind).unwrap();
        assert_eq!(title.bounds.left > c.plot().right, reversed);
        assert_eq!(title.bounds.right < c.plot().left, !reversed);
    }
    Ok(())
}

#[test]
fn regression_samples_recover_curves_and_use_actual_scatter_x_values() -> Result<()> {
    for kind in [
        Trendline::Linear,
        Trendline::Logarithmic,
        Trendline::Power,
        Trendline::Exponential,
        Trendline::Polynomial(2),
        Trendline::Polynomial(6),
    ] {
        let equation = |x: f64| match kind {
            Trendline::Linear => 1.5 * x + 3.,
            Trendline::Logarithmic => 3. * x.ln() + 5.,
            Trendline::Power => 2. * x.powf(1.5),
            Trendline::Exponential => 2. * (x * 0.13).exp(),
            Trendline::Polynomial(n) => x.powi(i32::from(n)) * 0.001 + x * 0.75 + 2.,
            Trendline::MovingAverage(_) => unreachable!(),
        };
        let raw = [1., 2., 4., 5., 6., 7., 8., 9.].map(|x| Some(Point { x, y: equation(x) }));
        let curve = trend::samples(kind, &raw)?;
        assert_eq!(curve.len(), 1);
        assert!(curve[0].len() > raw.len());
        for point in &curve[0] {
            assert!((point.y - equation(point.x)).abs() < 1e-8);
        }
    }
    let source = [1., 3., 7., 9.].map(|x| Some(Point { x, y: 2. * x }));
    let mean = trend::samples(Trendline::MovingAverage(2), &source)?;
    assert_eq!(
        mean[0],
        [
            Point { x: 3., y: 4. },
            Point { x: 7., y: 10. },
            Point { x: 9., y: 16. }
        ]
    );
    let (doc, id, _) = document(VALUES, ChartKind::Scatter, |c, _| {
        c.series[0].trendline = Some(Trendline::Linear)
    });
    let chart = draw(&doc, id)?;
    let segment = chart
        .marks
        .iter()
        .find_map(|m| match &m.shape {
            Shape::Trend(points) => Some(points),
            _ => None,
        })
        .unwrap();
    let hit = segment[28];
    assert_eq!(
        chart.hit_test(hit.x, hit.y),
        Some(ChartHit {
            series: 0,
            point: None
        })
    );
    let image = chart.paint()?;
    let (doc, id, _) = document(VALUES, ChartKind::Scatter, |_, _| {});
    assert_ne!(image, draw(&doc, id)?.paint()?);
    Ok(())
}

#[test]
fn doughnut_rings_have_separate_series_hits_and_proportions() -> Result<()> {
    let (doc, id, _) = document(VALUES, ChartKind::Doughnut, |chart, source| {
        chart.series[0].labels.percent = true;
        chart.series.push(Series::new(
            "b".into(),
            ChartKind::Doughnut,
            range(source, 2),
        ));
    });
    let c = draw(&doc, id)?;
    let center = c.plot().center();
    let distance = |p: Point| (p.x - center.x).hypot(p.y - center.y);
    assert!(distance(c.points()[0].position) < distance(c.points()[4].position));
    for p in c.points() {
        assert_eq!(
            c.hit_test(p.position.x, p.position.y),
            Some(ChartHit {
                series: p.series,
                point: Some(p.point)
            })
        );
    }
    assert!(c.labels().iter().any(|l| l.text == "11%"));
    assert_eq!(pixel(&c.paint()?, center), [255; 4]);
    Ok(())
}

#[test]
fn resolved_object_style_affects_label_outlines_and_color() -> Result<()> {
    let (doc, id, _) = document(VALUES, ChartKind::Column, |_, _| {});
    let first = draw(&doc, id)?;
    let rgb = [164, 39, 86];
    doc.edit(first.data().version, |tx| {
        let parent = tx.insert_style(Style {
            parent: None,
            format: Format {
                font_family: Some("EOC-Latn".into()),
                color_rgb: Some(rgb),
                ..Format::default()
            },
        })?;
        let child = tx.insert_style(Style {
            parent: Some(parent),
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        })?;
        tx.set_style(id, Some(child))
    })?;
    let c = draw(&doc, id)?;
    assert_eq!(c.font_issues().count(), 0);
    assert!(c.labels().iter().all(|l| l.rgba[..3] == rgb));
    let image = c.paint()?;
    assert!(image.rgba.as_chunks::<4>().0.contains(&[164, 39, 86, 255]));
    assert_ne!(image, first.paint()?);
    Ok(())
}

#[test]
fn unconfirmed_cells_and_bad_domains_are_errors_and_a_missing_glyph_is_reported() -> Result<()> {
    let mut values = VALUES;
    values[1][1] = "=1";
    let (doc, id, source) = document(values, ChartKind::Column, |_, _| {});
    let address = CellAddress {
        table: source,
        row: 1,
        column: 1,
    };
    assert_eq!(
        draw(&doc, id).unwrap_err(),
        RenderError::Model(ModelError::UnconfirmedCell(address))
    );
    // PowerPoint 16.0.20625 draws a box for a missing character and keeps the chart.
    let (doc, id, _) = document(VALUES, ChartKind::Column, |c, _| c.title = "一".into());
    let chart = draw(&doc, id)?;
    let missing: Vec<_> = chart
        .font_issues()
        .map(|(label, issue)| &label.text[issue.bytes.clone()])
        .collect();
    assert_eq!(missing, ["一"]);
    let title = chart.labels().iter().find(|l| l.text == "一").unwrap();
    assert!(title.bounds.left < title.bounds.right);
    chart.paint()?;
    let snapshot = doc.snapshot()?;
    assert_eq!(
        layout(
            &snapshot,
            id,
            &mut fonts(),
            &TextStyle::default(),
            u32::MAX,
            100
        )
        .unwrap_err(),
        RenderError::ResourceLimit
    );
    let mut values = VALUES;
    values[0][1] = "-1";
    let (doc, id, _) = document(values, ChartKind::Pie, |_, _| {});
    assert_eq!(draw(&doc, id).unwrap_err(), invalid());
    let (doc, id, _) = document(values, ChartKind::Scatter, |chart, _| {
        chart.series[0].trendline = Some(Trendline::Exponential);
    });
    assert_eq!(draw(&doc, id).unwrap_err(), invalid());
    let (doc, id, _) = document(VALUES, ChartKind::Column, |c, source| {
        c.series
            .push(Series::new("a".into(), ChartKind::Pie, range(source, 2)));
    });
    assert_eq!(
        draw(&doc, id).unwrap_err(),
        RenderError::UnsupportedObject(id)
    );
    Ok(())
}

#[test]
fn a_pie_draws_its_first_series_over_the_whole_plot() -> Result<()> {
    let (doc, one, _) = document(VALUES, ChartKind::Pie, |_, _| {});
    let alone = draw(&doc, one)?;
    let (doc, id, _) = document(VALUES, ChartKind::Pie, |chart, source| {
        chart
            .series
            .push(Series::new("a".into(), ChartKind::Pie, range(source, 2)));
    });
    let chart = draw(&doc, id)?;
    assert_eq!(chart.data().series.len(), 2);
    assert!(!chart.points().is_empty() && chart.points().iter().all(|p| p.series == 0));
    let sectors = |chart: &ChartLayout| {
        let marks = chart.marks().iter();
        marks
            .filter(|mark| matches!(mark.shape, Shape::Sector { .. }))
            .map(|mark| format!("{:?}", mark.shape))
            .collect::<Vec<_>>()
    };
    assert_eq!(sectors(&chart), sectors(&alone));
    Ok(())
}

// Titles of Excel 16.0.20625, which takes "Chart Title" from the language of its user.
#[test]
fn an_automatic_title_is_the_only_shown_series_or_the_word_of_the_host() -> Result<()> {
    for (kind, several) in [
        (ChartKind::Column, "Word"),
        (ChartKind::Scatter, "Word"),
        (ChartKind::Doughnut, "Word"),
        (ChartKind::Pie, "a"),
    ] {
        for (count, expected) in [(1, "a"), (2, several)] {
            let (doc, id, _) = document(VALUES, kind, |chart, source| {
                chart.title.clear();
                chart.look.title.automatic = true;
                if count == 2 {
                    let mut second = chart.series[0].clone();
                    second.name = "b".into();
                    second.values = Some(range(source, 2));
                    chart.series.push(second);
                }
            });
            let title = |word: &str| -> Result<Option<String>> {
                let mut fonts = fonts();
                fonts.set_chart_word(ChartWord::Title, word);
                let style = TextStyle::default();
                let chart = layout(&doc.snapshot()?, id, &mut fonts, &style, 680, 416)?;
                let mut labels = chart.labels().iter();
                let title = labels.find(|label| label.kind == LabelKind::Title);
                Ok(title.map(|label| label.text.clone()))
            };
            assert_eq!(
                title("Word")?.as_deref(),
                Some(expected),
                "{kind:?} {count}"
            );
            // No word is invented when the host gives none.
            let own = Some(expected).filter(|&text| text != "Word");
            assert_eq!(title("")?.as_deref(), own, "{kind:?} {count}");
        }
    }
    Ok(())
}

#[test]
fn empty_sources_have_no_synthetic_points_and_hidden_text_needs_no_font() -> Result<()> {
    for kind in [ChartKind::Line, ChartKind::Scatter, ChartKind::Doughnut] {
        let (doc, id, _) = document([[""; 4]; 4], kind, |chart, _| {
            chart.title.clear();
            chart.legend = None;
            chart.primary.x.hidden = true;
            chart.primary.y.hidden = true;
        });
        let c = layout(
            &doc.snapshot()?,
            id,
            &mut Fonts::default(),
            &TextStyle::default(),
            300,
            200,
        )?;
        assert!(c.points().is_empty() && c.labels().is_empty());
        assert!(c.data().series[0].values.iter().all(Option::is_none));
        assert_eq!(c.hit_test(150., 100.), None);
        assert!(c.paint()?.rgba.iter().all(|&component| component == 255));
    }
    Ok(())
}

#[test]
fn closely_spaced_scatter_ticks_and_gaps_in_moving_averages_are_distinct() -> Result<()> {
    let mut values = VALUES;
    for (row, x) in values
        .iter_mut()
        .zip(["1000000001", "1000000002", "1000000003", "1000000004"])
    {
        row[0] = x;
    }
    let (doc, id, _) = document(values, ChartKind::Scatter, |_, _| {});
    let c = draw(&doc, id)?;
    let ticks = c
        .labels()
        .iter()
        .filter(|l| {
            l.kind
                == LabelKind::Tick {
                    secondary: false,
                    x: true,
                }
        })
        .map(|l| l.text.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    assert!(ticks.len() >= 2 && ticks.windows(2).all(|w| w[0] < w[1]));
    let points =
        [Some(1.), Some(3.), None, Some(7.), Some(9.)].map(|x| x.map(|x| Point { x, y: x }));
    let mean = trend::samples(Trendline::MovingAverage(2), &points)?;
    assert_eq!(
        mean,
        [vec![Point { x: 3., y: 2. }], vec![Point { x: 9., y: 8. }]]
    );
    assert_eq!(
        trend::samples(Trendline::Polynomial(6), &points),
        Err(invalid())
    );
    Ok(())
}

#[test]
fn a_stored_gap_sets_the_width_of_bars_and_of_the_space_between_groups() -> Result<()> {
    let widths = |gap: Option<u16>, bars: usize| -> Result<Vec<Rect>> {
        let (doc, id, _) = document(VALUES, ChartKind::Column, |chart, source| {
            chart.look.gap_width[0] = gap;
            if bars == 2 {
                let second = Series::new("b".into(), ChartKind::Column, range(source, 0));
                chart.series.push(second);
            }
        });
        let layout = draw(&doc, id)?;
        let boxes = layout.marks().iter().filter_map(|mark| match mark.shape {
            Shape::Box(bounds) if mark.hit.is_some_and(|hit| hit.point.is_some()) => Some(bounds),
            _ => None,
        });
        let plot = layout.plot();
        let slot = (plot.right - plot.left) / 4.;
        Ok(boxes
            .map(|b| Rect {
                left: (b.left - plot.left) / slot,
                right: (b.right - plot.left) / slot,
                ..b
            })
            .collect())
    };
    // One bar and a gap of one and a half bars share each category.
    let single = widths(Some(150), 1)?;
    assert!((single[0].right - single[0].left - 0.4).abs() < 1e-6);
    assert!((single[0].left - 0.3).abs() < 1e-6);
    // Two bars touch, with half a bar on either side of them.
    let pair = widths(Some(100), 2)?;
    assert_eq!(pair.len(), 8);
    assert!((pair[0].right - pair[0].left - 1. / 3.).abs() < 1e-6);
    assert!((pair[0].left - 1. / 6.).abs() < 1e-6);
    assert!((pair[4].left - pair[0].right).abs() < 1e-6);
    let plain = widths(None, 1)?;
    assert!((plain[0].right - plain[0].left - 0.6992).abs() < 1e-6);
    Ok(())
}

// The pictures of Excel 16.0.20625 for two label columns with the region only on its first row.
#[test]
fn outer_levels_stand_below_their_points_between_dividers_or_in_the_label_itself() -> Result<()> {
    let mut values = VALUES;
    for (row, outer) in values.iter_mut().zip(["N", "", "S", ""]) {
        row[2] = outer;
    }
    for (kind, x) in [(ChartKind::Column, true), (ChartKind::Bar, false)] {
        for (flat, tick, dividers) in [
            (false, TickMark::None, 3),
            (false, TickMark::Outside, 8),
            (true, TickMark::Outside, 0),
        ] {
            let (doc, id, _) = document(values, kind, |chart, source| {
                chart.series[0].categories = Some(CellRange {
                    column_count: 2,
                    ..range(source, 2)
                });
                let axes = &mut chart.primary;
                let axis = if x { &mut axes.x } else { &mut axes.y };
                axis.look.flat_levels = flat;
                axis.look.major_tick = tick;
            });
            let chart = draw(&doc, id)?;
            let wanted = LabelKind::Tick {
                secondary: false,
                x,
            };
            let labels = chart.labels().iter().filter(|label| label.kind == wanted);
            let labels: Vec<_> = labels
                .map(|l| (l.text.as_str(), l.bounds.center()))
                .collect();
            let texts: Vec<_> = labels.iter().map(|(text, _)| *text).collect();
            let strokes = chart.marks().iter().filter(|mark| match &mark.shape {
                Shape::Stroke { points, .. } => points.len() == 2,
                _ => false,
            });
            assert_eq!(strokes.count(), dividers, "{kind:?} {flat} {tick:?}");
            if flat {
                assert_eq!(texts, ["x\nN", "y", "z\nS", "n"]);
                continue;
            }
            assert_eq!(texts, ["N", "S", "x", "y", "z", "n"]);
            let along = |p: Point| if x { p.x } else { p.y };
            let away = |p: Point| if x { p.y } else { -p.x };
            for (outer, [first, second]) in [(0, [2, 3]), (1, [4, 5])] {
                let middle = along(labels[first].1).midpoint(along(labels[second].1));
                assert!((along(labels[outer].1) - middle).abs() < 1e-6);
                assert!(away(labels[outer].1) > away(labels[first].1));
            }
        }
    }
    Ok(())
}

// Excel 16.0.20625 for three series, with the legend below the chart and on its right.
#[test]
fn groups_of_bars_and_legends_list_the_series_in_the_order_of_excel() -> Result<()> {
    use ChartKind::{Area, Bar, Column, Line};
    use eoc_model::Stacking::{None as Side, Percent, Stacked};
    let forth = ["a", "b", "c"];
    let back = ["c", "b", "a"];
    for (kind, stacking, reversed, below, right) in [
        (Bar, Side, false, back, back),
        (Bar, Side, true, forth, forth),
        (Bar, Stacked, false, forth, forth),
        (Bar, Percent, false, forth, forth),
        (Column, Side, false, forth, forth),
        (Column, Side, true, forth, forth),
        (Column, Stacked, false, forth, back),
        (Column, Percent, false, forth, back),
        (Line, Side, false, forth, forth),
        (Line, Stacked, false, forth, back),
        (Area, Stacked, false, forth, back),
    ] {
        for (position, excel) in [
            (LegendPosition::Bottom, below),
            (LegendPosition::Right, right),
        ] {
            let (doc, id, _) = document(VALUES, kind, |chart, source| {
                let first = chart.series[0].clone();
                let named = |(name, column): (&str, u32)| Series {
                    name: name.into(),
                    values: Some(range(source, column)),
                    stacking,
                    ..first.clone()
                };
                chart.series = [("a", 0), ("b", 1), ("c", 0)].map(named).into();
                chart.legend = Some(position);
                let axis = if kind == Bar {
                    &mut chart.primary.y
                } else {
                    &mut chart.primary.x
                };
                axis.reversed = reversed;
            });
            let layout = draw(&doc, id)?;
            let mut names: Vec<_> = layout
                .labels()
                .iter()
                .filter(|label| matches!(label.kind, LabelKind::Legend(_)))
                .map(|label| (label.bounds.center(), label.text.as_str()))
                .collect();
            names.sort_by(|(a, _), (b, _)| {
                if position == LegendPosition::Right {
                    a.y.total_cmp(&b.y)
                } else {
                    a.x.total_cmp(&b.x)
                }
            });
            let names: Vec<_> = names.into_iter().map(|(_, name)| name).collect();
            assert_eq!(
                names, excel,
                "{kind:?} {stacking:?} {reversed} {position:?}"
            );
            if stacking != Side || !matches!(kind, Bar | Column) {
                continue;
            }
            // From the left or from the top.
            let mut group: Vec<_> = layout.points().iter().filter(|p| p.point == 0).collect();
            group.sort_by(|a, b| {
                if kind == Bar {
                    a.position.y.total_cmp(&b.position.y)
                } else {
                    a.position.x.total_cmp(&b.position.x)
                }
            });
            let group: Vec<_> = group.iter().map(|p| forth[p.series]).collect();
            let seen = if (kind == Bar) != reversed {
                back
            } else {
                forth
            };
            assert_eq!(group, seen, "{kind:?} {reversed}");
        }
    }
    Ok(())
}

#[test]
fn latin_letters_take_the_body_font_of_the_theme_when_the_chart_names_none() -> Result<()> {
    const HANS: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf");
    let (doc, id, _) = document(VALUES, ChartKind::Column, |chart, _| {
        // Both fonts have this sign, and only its width tells them apart.
        chart.title = "\u{2014}".repeat(4);
    });
    let snapshot = doc.snapshot()?;
    let Object::Chart(chart) = snapshot.model().object(id)? else {
        panic!("a chart");
    };
    let minor = |name: &str, hans: &str| ChartTheme {
        theme: Theme {
            major: String::new(),
            minor: name.into(),
            colors: Default::default(),
        },
        scripts: SlideFonts {
            major: Default::default(),
            minor: [("Hans".to_owned(), hans.to_owned())].into(),
        },
    };
    let wide = |families: &[&str], theme: Option<&ChartTheme>| -> Result<f64> {
        let mut fonts = fonts();
        fonts.add_embedded(HANS.into()).unwrap();
        let style = TextStyle {
            families: families.iter().map(|name| (*name).to_owned()).collect(),
            ..TextStyle::default()
        };
        let form = ChartForm::Print;
        let shown = (chart, theme);
        let layout = layout_drawing(form, &snapshot, shown, &mut fonts, &style, [680, 416])?;
        let title = layout.labels().iter().find(|l| l.kind == LabelKind::Title);
        let bounds = title.unwrap().bounds;
        Ok(bounds.right - bounds.left)
    };
    let latin = wide(&["EOC-Latn"], None)?;
    let hans = wide(&["EOC-Hans"], None)?;
    assert!((latin - hans).abs() > 1.);
    let theme = minor("EOC-Latn", "EOC-Hans");
    for families in [&[][..], &["EOC-Hans"]] {
        assert!(
            (wide(families, Some(&theme))? - latin).abs() < 1e-9,
            "{families:?}"
        );
    }
    Ok(())
}

// Excel 16.0.20625 numbers the points of a scatter chart if one of their places is a text.
#[test]
fn a_text_among_the_places_of_points_counts_them_and_one_among_values_is_zero() -> Result<()> {
    let mut values = VALUES;
    values[2][0] = "text";
    values[1][1] = "text";
    let (doc, id, _) = document(values, ChartKind::Scatter, |_, _| {});
    let layout = draw(&doc, id)?;
    let axes = layout.axes(false).unwrap();
    let plot = layout.plot();
    let place = |p: &ChartPoint| {
        let x = (p.anchor.x - plot.left) / (plot.right - plot.left);
        let y = (plot.bottom - p.anchor.y) / (plot.bottom - plot.top);
        let at = [
            axes.x_min + x * (axes.x_max - axes.x_min),
            axes.y_min + y * (axes.y_max - axes.y_min),
        ];
        at.map(|v| (v * 1e6).round() / 1e6)
    };
    let found: Vec<_> = layout.points().iter().map(place).collect();
    assert_eq!(found, [[1., 2.], [2., 0.], [3., 3.], [4., 8.]]);
    Ok(())
}

// Excel 16.0.20625 lets both axes of scattered points cross at zero.
#[test]
fn the_upright_axis_of_scattered_points_stands_at_zero() -> Result<()> {
    let mut values = VALUES;
    for (row, x) in values.iter_mut().zip(["-4", "6", "15", "24"]) {
        row[0] = x;
    }
    let (doc, id, _) = document(values, ChartKind::Scatter, |chart, _| {
        chart.title.clear();
        chart.legend = None;
    });
    let layout = draw(&doc, id)?;
    let axes = layout.axes(false).unwrap();
    assert!(axes.x_min < 0.);
    let plot = layout.plot();
    let zero = plot.left - axes.x_min / (axes.x_max - axes.x_min) * (plot.right - plot.left);
    let labels = layout.labels().iter().filter_map(|label| match label.kind {
        LabelKind::Tick { x: false, .. } => Some(label.bounds),
        _ => None,
    });
    let labels: Vec<_> = labels.collect();
    assert!(labels.len() > 2);
    for bounds in labels {
        assert!(
            bounds.right < zero && bounds.left > zero - 40.,
            "{bounds:?} {zero}"
        );
    }
    Ok(())
}

// Excel 16.0.20625 numbers points that have no places.
#[test]
fn scattered_points_without_places_are_counted() -> Result<()> {
    let (doc, id, _) = document(VALUES, ChartKind::Scatter, |chart, _| {
        chart.series[0].categories = None;
    });
    let layout = draw(&doc, id)?;
    let axes = layout.axes(false).unwrap();
    let plot = layout.plot();
    let place = |p: &ChartPoint| {
        let x = (p.anchor.x - plot.left) / (plot.right - plot.left);
        ((axes.x_min + x * (axes.x_max - axes.x_min)) * 1e6).round() / 1e6
    };
    let found: Vec<_> = layout.points().iter().map(place).collect();
    assert_eq!(found, [1., 2., 3., 4.]);
    Ok(())
}

// Excel 16.0.20625 keeps 6.05 points beside a label and 4.5 above it, and the marker takes 5.
#[test]
fn data_labels_stand_where_excel_puts_them() -> Result<()> {
    use ChartKind::{Area, Bar, Column, Line, Scatter};
    use eoc_model::LabelPosition::{Above, Below, Center, InsideEnd, Left, OutsideEnd, Right};
    let pt = ink::PX_PER_PT;
    let places = |kind, position, size| -> Result<Vec<(ChartPoint, Rect)>> {
        let (doc, id, _) = document(VALUES, kind, |chart, _| {
            chart.title.clear();
            chart.legend = None;
            let series = &mut chart.series[0];
            series.labels.value = true;
            series.look.labels.position = position;
            series.look.marker.size = size;
        });
        let layout = draw(&doc, id)?;
        let found = layout.points().iter().map(|&p| {
            let hit = ChartHit {
                series: p.series,
                point: Some(p.point),
            };
            let mut labels = layout.labels().iter();
            let label = labels.find(|label| label.kind == LabelKind::Data(hit));
            (p, label.expect("every value has a label").bounds)
        });
        Ok(found.collect())
    };
    let near = |a: f64, b: f64| (a - b).abs() < 0.1;
    for (kind, position, size, points) in [
        (Line, None, None, 8.55),
        (Line, Some(Right), Some(12), 12.05),
        (Scatter, None, Some(2), 7.05),
        (Line, Some(Left), None, -8.55),
        (Bar, None, None, 6.05),
        (Bar, Some(InsideEnd), None, -6.05),
    ] {
        for (p, bounds) in places(kind, position, size)? {
            let side = if points > 0. {
                bounds.left
            } else {
                bounds.right
            };
            assert!(
                near(side - p.anchor.x, points * pt),
                "{kind:?} {position:?}"
            );
            assert!(near(bounds.center().y, p.anchor.y));
        }
    }
    // The line of the letters is as high in both directions.
    let apart = |kind, position| -> Result<f64> {
        let (p, bounds) = places(kind, position, None)?.remove(0);
        assert!(near(bounds.center().x, p.anchor.x), "{kind:?}");
        Ok(bounds.center().y - p.anchor.y)
    };
    let above = apart(Line, Some(Above))?;
    assert!(above < 0. && near(above, -apart(Line, Some(Below))?));
    assert!(near(apart(Column, None)?, above + 2.5 * pt));
    assert!(near(
        apart(Column, Some(OutsideEnd))?,
        -apart(Column, Some(InsideEnd))?
    ));
    assert!(near(apart(Line, Some(Center))?, 0.));
    // The value of an area stands in its middle.
    let (p, bounds) = places(Area, None, None)?.remove(3);
    let (doc, id, _) = document(VALUES, Area, |chart, _| {
        chart.title.clear();
        chart.legend = None;
    });
    let floor = draw(&doc, id)?.plot().bottom;
    assert!(near(bounds.center().y, p.anchor.y.midpoint(floor)));
    Ok(())
}

// Excel 16.0.20625: labels shrink a pie, and without a stated place they touch its rim from inside.
#[test]
fn pies_make_room_for_labels_and_keep_them_at_the_rim() -> Result<()> {
    use eoc_model::LabelPosition::{Center, InsideEnd, OutsideEnd};
    let pie = |shown, position| -> Result<(Point, f64, Vec<Rect>)> {
        let (doc, id, _) = document(VALUES, ChartKind::Pie, |chart, _| {
            chart.title.clear();
            chart.legend = None;
            chart.series[0].labels.value = shown;
            chart.series[0].look.labels.position = position;
        });
        let layout = draw(&doc, id)?;
        let mut sectors = layout.marks().iter().filter_map(|mark| match mark.shape {
            Shape::Sector { center, outer, .. } => Some((center, outer)),
            _ => None,
        });
        let (center, outer) = sectors.next().expect("a pie has slices");
        let labels = layout.labels().iter();
        let labels = labels.filter(|label| matches!(label.kind, LabelKind::Data(_)));
        Ok((center, outer, labels.map(|label| label.bounds).collect()))
    };
    let pt = ink::PX_PER_PT;
    let (_, free, none) = pie(false, None)?;
    assert!(none.is_empty());
    for (position, room) in [
        (None, 0.875 * free - 1.34 * pt),
        (Some(OutsideEnd), 0.875 * free - 1.34 * pt),
        (Some(InsideEnd), free),
        (Some(Center), free),
    ] {
        let (middle, radius, labels) = pie(true, position)?;
        assert!((radius - room).abs() < 1e-6, "{position:?}");
        assert_eq!(labels.len(), 4);
        for bounds in labels {
            let far = |x: f64, y: f64| (x - middle.x).hypot(y - middle.y);
            let corners = [bounds.left, bounds.right].map(|x| {
                let [top, bottom] = [bounds.top, bounds.bottom].map(|y| far(x, y));
                [top, bottom]
            });
            let corners = corners.as_flattened();
            let longest = corners.iter().copied().fold(0., f64::max);
            let nearest = corners.iter().copied().fold(f64::MAX, f64::min);
            match position {
                None => assert!(longest < radius && longest > radius - 14. * pt),
                Some(OutsideEnd) => assert!(nearest > radius && nearest < radius + 12. * pt),
                _ => assert!(longest < radius),
            }
        }
    }
    Ok(())
}
