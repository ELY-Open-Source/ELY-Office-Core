use super::*;
use eoc_model::{DataTable, Stacking};

const ALL: fn() -> DataTable = || DataTable {
    horizontal: true,
    vertical: true,
    outline: true,
    keys: true,
    ..DataTable::default()
};

fn chart(kind: ChartKind, stacking: Stacking, table: DataTable) -> Result<ChartLayout> {
    let (doc, id, _) = document(VALUES, kind, |chart, source| {
        let mut second = Series::new("b".into(), kind, range(source, 0));
        second.categories = chart.series[0].categories;
        chart.series.push(second);
        for series in &mut chart.series {
            series.stacking = stacking;
        }
        chart.legend = None;
        chart.title.clear();
        chart.look.table = Some(table);
    });
    draw(&doc, id)
}

/// The places of the level and of the upright lines of the table.
fn borders(layout: &ChartLayout) -> [Vec<f64>; 2] {
    let below = layout.plot().bottom + 1.;
    let mut found = [Vec::new(), Vec::new()];
    for mark in layout.marks().iter().filter(|mark| mark.hit.is_none()) {
        if let Shape::Stroke { points, .. } = &mark.shape
            && points.iter().any(|p| p.y > below)
        {
            let level = points[0].y == points[1].y;
            let at = if level { points[0].y } else { points[0].x };
            found[usize::from(!level)].push(at);
        }
    }
    for places in &mut found {
        places.sort_by(f64::total_cmp);
    }
    found
}

fn label(layout: &ChartLayout, text: &str) -> Rect {
    let mut own = layout.labels().iter().filter(|label| label.text == text);
    own.next().unwrap().bounds
}

#[test]
fn every_value_stands_below_its_category_and_beside_the_name_of_its_series() -> Result<()> {
    let layout = chart(ChartKind::Column, Stacking::None, ALL())?;
    let plot = layout.plot();
    let [rows, columns] = borders(&layout);
    // Below the categories, between the two rows and at the end.
    assert_eq!(rows.len(), 3);
    assert_eq!(columns.len(), 6);
    let slot = (plot.right - plot.left) / 4.;
    for (n, x) in columns[1..].iter().enumerate() {
        assert!((x - plot.left - n as f64 * slot).abs() < 1e-6);
    }
    // The table and its margin end five points above the frame.
    assert!((416. - rows[2] - 5. * ink::PX_PER_PT).abs() < 1e-6);
    for (text, column) in [("x", 0), ("y", 1), ("z", 2), ("n", 3)] {
        let bounds = label(&layout, text);
        assert!(bounds.top > plot.bottom && bounds.bottom < rows[0]);
        let middle = plot.left + (f64::from(column) + 0.5) * slot;
        assert!((bounds.center().x - middle).abs() < 1e-6, "{text}");
    }
    let data = |series, point| {
        let hit = ChartHit {
            series,
            point: Some(point),
        };
        let mut own = layout.labels().iter();
        own.find(|label| label.kind == LabelKind::Data(hit))
            .unwrap()
    };
    for (series, texts) in [(0, ["2", "5", "3", "8"]), (1, ["1", "2", "4", "8"])] {
        for (point, text) in texts.into_iter().enumerate() {
            let label = data(series, point);
            assert_eq!(label.text, text);
            let center = label.bounds.center();
            assert!((center.x - plot.left - (point as f64 + 0.5) * slot).abs() < 1e-6);
            assert!(rows[series] < center.y && center.y < rows[series + 1]);
        }
    }
    assert!(label(&layout, "b").right < plot.left);
    Ok(())
}

#[test]
fn borders_and_keys_can_be_left_out_one_by_one() -> Result<()> {
    let counts = |change: fn(&mut DataTable)| -> Result<[usize; 2]> {
        let mut table = ALL();
        change(&mut table);
        Ok(borders(&chart(ChartKind::Column, Stacking::None, table)?).map(|v| v.len()))
    };
    assert_eq!(counts(|table| table.horizontal = false)?, [2, 6]);
    assert_eq!(counts(|table| table.vertical = false)?, [3, 3]);
    assert_eq!(counts(|table| table.outline = false)?, [1, 3]);
    let with = chart(ChartKind::Column, Stacking::None, ALL())?;
    let without = chart(
        ChartKind::Column,
        Stacking::None,
        DataTable {
            keys: false,
            ..ALL()
        },
    )?;
    assert!(without.plot().left < with.plot().left);
    Ok(())
}

#[test]
fn stacks_and_groups_of_lying_bars_list_their_series_from_the_last_to_the_first() -> Result<()> {
    for (kind, stacking, reversed) in [
        (ChartKind::Column, Stacking::None, false),
        (ChartKind::Line, Stacking::None, false),
        (ChartKind::Column, Stacking::Stacked, true),
        (ChartKind::Bar, Stacking::None, true),
        (ChartKind::Bar, Stacking::Stacked, false),
        (ChartKind::Line, Stacking::Stacked, true),
    ] {
        let layout = chart(kind, stacking, ALL())?;
        let first = label(&layout, "a").center().y;
        let second = label(&layout, "b").center().y;
        assert_eq!(first > second, reversed, "{kind:?} {stacking:?}");
        layout.paint()?;
    }
    Ok(())
}
