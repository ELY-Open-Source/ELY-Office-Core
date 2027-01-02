//! Charts pasted into an ODP. They arrive, and every setting that ODF cannot hold is named as lost.
use eoc::model::{
    CellRange, CellValue, Chart, ChartColor, ChartDetail, ChartFill, ChartKind, ChartLine,
    ChartLoss, DataTable, ErrorAmount, ErrorBars, ErrorSides, LineDash, MarkerSymbol, Object,
    ObjectId, Scalar, Series, SlideLossKind, SlideRect, SlideThemeMode, Snapshot, Stacking, Table,
    ThemeColor, Trendline,
};
use eoc::{
    Conformance::Transitional,
    FileError, FileFormat,
    OdfVersion::{self, V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session, SlidePasteTarget,
};

const FRAME: SlideRect = SlideRect {
    left_emu: 360_000,
    top_emu: 360_000,
    width_emu: 5_400_000,
    height_emu: 3_600_000,
};

fn cells(table: ObjectId, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column: columns.start,
        row_count: 3,
        column_count: columns.end - columns.start,
    }
}

fn series(table: ObjectId, kind: ChartKind, place: u32) -> Series {
    let values = cells(table, 2 + place..3 + place);
    let mut series = Series::new(format!("Series {}", place + 1), kind, values);
    series.categories = Some(cells(table, 1..2));
    series
}

fn scalar(value: f64) -> Option<Scalar> {
    Some(Scalar::new(value).unwrap())
}

/// A deck with one chart of three columns, after a change.
fn deck(
    session: &mut Session<'_>,
    change: impl FnOnce(&mut Chart),
) -> Result<(Snapshot, ObjectId), FileError> {
    let id = session.create(FileFormat::Pptx(Transitional))?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let mut table = Table::new(4, 5)?;
    for row in 1..4 {
        table.set_value(row, 0, CellValue::Text(format!("Part {}", row / 3)))?;
        table.set_value(row, 1, CellValue::Text(format!("Group {row}")))?;
        for column in 2..5 {
            table.set_value(row, column, CellValue::Number(f64::from(row * 10 + column)))?;
        }
    }
    let mut chart = None;
    let state = document.edit(start.version(), |tx| {
        let table = tx.insert(Object::Table(table))?;
        let all = (0..3).map(|place| series(table, ChartKind::Column, place));
        let mut new = Chart::new("Sales".into(), all.collect());
        change(&mut new);
        let page = start.model().slides()[0];
        chart = Some(tx.insert_slide_structure(page, FRAME, Object::Chart(new))?);
        Ok(())
    })?;
    Ok((state, chart.unwrap()))
}

fn chart(state: &Snapshot) -> (ObjectId, Chart) {
    let model = state.model();
    let found = model.order().iter().find_map(|&id| {
        let Ok(Object::Chart(chart)) = model.object(id) else {
            return None;
        };
        Some((id, chart.clone()))
    });
    found.expect("the chart has arrived")
}

fn values(state: &Snapshot, id: ObjectId) -> Vec<(String, Vec<Option<f64>>)> {
    let data = state.chart_data(id).unwrap();
    let rows = data.series.into_iter();
    rows.map(|row| (row.name, row.values)).collect()
}

/// The losses of the chart when its slide, or the chart alone, goes into a new ODP that is stored
/// and read again.
fn paste(
    session: &mut Session<'_>,
    source: &Snapshot,
    id: ObjectId,
    version: OdfVersion,
    alone: bool,
) -> Result<(Vec<SlideLossKind>, Snapshot), FileError> {
    let page = source.model().slides()[0];
    let host = session.create(FileFormat::Odp(version))?;
    let before = session.document(host)?.snapshot()?;
    let target = if alone {
        SlidePasteTarget::Objects {
            selection: source.model().select_objects(page, &[id])?,
            slide: before.model().slides()[0],
        }
    } else {
        SlidePasteTarget::Slides {
            slides: vec![page],
            at: 1,
        }
    };
    let theme = SlideThemeMode::UseDestination;
    let (_, seen) = session.preview_slide_paste(before.version(), source, &target, theme)?;
    let (pasted, report) = session.paste_slides(before.version(), source, &target, theme)?;
    assert_eq!(seen.losses, report.losses);
    let own = report.losses.into_iter().filter(|l| l.object == Some(id));
    let bytes = session.encode(&pasted, SaveTarget::NewFile)?;
    let saved = session.open_bytes(&bytes)?;
    let saved = session.document(saved)?.snapshot()?;
    assert_eq!(chart(&saved).1.title, chart(&pasted).1.title);
    Ok((own.map(|loss| loss.kind).collect(), saved))
}

fn lost(detail: ChartDetail, places: &[u32]) -> Vec<SlideLossKind> {
    let named = |series| SlideLossKind::Chart(ChartLoss { series, detail });
    if places.is_empty() {
        vec![named(None)]
    } else {
        places.iter().map(|&place| named(Some(place))).collect()
    }
}

#[test]
fn a_chart_that_odf_holds_loses_nothing() -> Result<(), FileError> {
    let mut session = Session::default();
    let (source, id) = deck(&mut session, |chart| {
        let theme = ChartColor::theme(ThemeColor::Accent2);
        chart.series[1].look.shape.fill = Some(ChartFill::Solid(theme));
        chart.title.clear();
        chart.look.title.automatic = true;
    })?;
    for version in [V1_2, V1_3, V1_4, V1_4Extended] {
        for alone in [false, true] {
            let (losses, saved) = paste(&mut session, &source, id, version, alone)?;
            assert_eq!(losses, [], "{version:?} {alone}");
            let (copy, arrived) = chart(&saved);
            assert!(arrived.look.title.automatic && arrived.title.is_empty());
            assert_eq!(values(&saved, copy), values(&source, id));
        }
    }
    Ok(())
}

#[test]
fn every_setting_that_odf_has_no_words_for_is_named_and_the_chart_arrives() -> Result<(), FileError>
{
    type Change = fn(&mut Chart);
    fn dashed(dash: LineDash) -> Option<ChartLine> {
        Some(ChartLine {
            dash: Some(dash),
            ..ChartLine::default()
        })
    }
    fn errors(amount: ErrorAmount, capped: bool) -> Vec<ErrorBars> {
        vec![ErrorBars {
            across: false,
            sides: ErrorSides::Both,
            amount,
            capped,
            line: None,
        }]
    }
    let cases: [(Change, ChartDetail, &[u32]); 22] = [
        (
            |c| c.look.table = Some(DataTable::default()),
            ChartDetail::DataTable,
            &[],
        ),
        (
            |c| {
                c.look.rounded = true;
                c.look.area.line = Some(ChartLine {
                    fill: Some(ChartFill::Solid(ChartColor::rgb([0; 3]))),
                    ..ChartLine::default()
                });
            },
            ChartDetail::RoundedCorners,
            &[],
        ),
        (|c| c.look.dates_1904 = true, ChartDetail::DateSystem, &[]),
        (
            |c| c.look.legend.overlay = true,
            ChartDetail::LegendOverlay,
            &[],
        ),
        (
            |c| c.look.legend.hidden = vec![1],
            ChartDetail::LegendEntries,
            &[],
        ),
        (
            |c| c.look.title.overlay = true,
            ChartDetail::TitleOverlay,
            &[],
        ),
        (
            |c| c.primary.y.look.scale.log_base = scalar(2.),
            ChartDetail::LogBase,
            &[],
        ),
        (
            |c| c.primary.y.look.scale.unit = scalar(1000.),
            ChartDetail::DisplayUnit,
            &[],
        ),
        (
            |c| c.primary.y.look.scale.minor = scalar(0.7),
            ChartDetail::MinorStep,
            &[],
        ),
        (
            |c| c.primary.x.look.label_step = Some(2),
            ChartDetail::LabelStep,
            &[],
        ),
        (
            |c| c.primary.x.look.tick_step = Some(2),
            ChartDetail::TickStep,
            &[],
        ),
        (
            |c| {
                let stops = [(0, [0; 3]), (100_000, [255; 3])];
                let stops = stops.map(|(at, color)| (at, ChartColor::rgb(color)));
                c.look.area.fill = Some(ChartFill::Linear {
                    angle: 0,
                    stops: stops.to_vec(),
                });
            },
            ChartDetail::Gradient,
            &[],
        ),
        (
            |c| c.look.text.latin = Some("One, Two".into()),
            ChartDetail::Font,
            &[],
        ),
        (
            |c| c.look.text.color = Some(ChartFill::None),
            ChartDetail::TextColor,
            &[],
        ),
        (
            |c| c.series[0].look.invert_negative = true,
            ChartDetail::InvertNegative,
            &[0],
        ),
        // Dashes are the one pattern that lines of a file keep, but a new chart cannot name it.
        (
            |c| {
                c.series[0].look.shape.line = dashed(LineDash::Dash);
                c.series[2].look.shape.line = dashed(LineDash::LongDash);
            },
            ChartDetail::Dash,
            &[0, 2],
        ),
        (
            |c| {
                let two = ErrorAmount::Deviations(Scalar::new(2.).unwrap());
                c.series[1].look.errors = errors(two, true);
            },
            ChartDetail::ErrorBars,
            &[1],
        ),
        (
            |c| {
                for series in &mut c.series[1..] {
                    series.look.errors = errors(ErrorAmount::Standard, false);
                }
            },
            ChartDetail::OpenErrorBars,
            &[1, 2],
        ),
        (
            |c| {
                for series in &mut c.series {
                    series.kind = ChartKind::Line;
                }
                c.series[2].look.marker.symbol = Some(MarkerSymbol::Square);
                let blue = ChartFill::Solid(ChartColor::rgb([0, 0, 255]));
                c.series[2].look.marker.shape.fill = Some(blue);
            },
            ChartDetail::MarkerColors,
            &[2],
        ),
        (
            |c| c.series[2].kind = ChartKind::Bar,
            ChartDetail::MixedBars,
            &[2],
        ),
        (
            |c| {
                for series in &mut c.series {
                    let all = series.categories.unwrap();
                    series.categories = Some(cells(all.table, 0..2));
                }
            },
            ChartDetail::CategoryLevels,
            &[0, 1, 2],
        ),
        (
            |c| {
                let all = c.series[1].categories.unwrap();
                c.series[1].categories = Some(cells(all.table, 0..1));
            },
            ChartDetail::SeriesCategories,
            &[1],
        ),
    ];
    let mut session = Session::default();
    for (change, detail, places) in cases {
        let (source, id) = deck(&mut session, change)?;
        for alone in [false, true] {
            let (losses, saved) = paste(&mut session, &source, id, V1_4, alone)?;
            assert_eq!(losses, lost(detail, places), "{detail:?} {alone}");
            let (copy, _) = chart(&saved);
            assert_eq!(values(&saved, copy), values(&source, id), "{detail:?}");
        }
    }
    Ok(())
}

#[test]
fn several_losses_are_all_named_and_older_versions_lose_more() -> Result<(), FileError> {
    let mut session = Session::default();
    let (source, id) = deck(&mut session, |chart| {
        chart.look.legend.overlay = true;
        chart.series[1].labels.series = true;
        chart.series[2].trendline = Some(Trendline::MovingAverage(2));
        chart.series[2].look.invert_negative = true;
    })?;
    for version in [V1_2, V1_3, V1_4, V1_4Extended] {
        let mut wanted = lost(ChartDetail::LegendOverlay, &[]);
        wanted.extend(lost(ChartDetail::InvertNegative, &[2]));
        if version == V1_2 {
            wanted.extend(lost(ChartDetail::SeriesInLabels, &[1]));
            wanted.extend(lost(ChartDetail::Trendline, &[2]));
        }
        let (losses, saved) = paste(&mut session, &source, id, version, false)?;
        assert_eq!(losses.len(), wanted.len(), "{version:?}: {losses:?}");
        assert!(wanted.iter().all(|one| losses.contains(one)), "{losses:?}");
        let shown = chart(&saved).1.series[2].trendline;
        assert_eq!(shown.is_none(), version == V1_2);
    }
    Ok(())
}

#[test]
fn a_pie_arrives_with_its_first_series_and_stacks_of_two_kinds_as_they_are() -> Result<(), FileError>
{
    let mut session = Session::default();
    let (source, id) = deck(&mut session, |chart| {
        for series in &mut chart.series {
            series.kind = ChartKind::Pie;
        }
    })?;
    let (losses, saved) = paste(&mut session, &source, id, V1_4, true)?;
    assert_eq!(losses, lost(ChartDetail::HiddenSeries, &[1, 2]));
    let (copy, _) = chart(&saved);
    assert_eq!(values(&saved, copy), values(&source, id)[..1]);

    let (source, id) = deck(&mut session, |chart| {
        for series in &mut chart.series[..2] {
            series.stacking = Stacking::Stacked;
        }
        chart.series[2].kind = ChartKind::Line;
    })?;
    let (losses, saved) = paste(&mut session, &source, id, V1_4, true)?;
    assert_eq!(losses, []);
    let (copy, arrived) = chart(&saved);
    let stacks: Vec<_> = arrived.series.iter().map(|s| s.stacking).collect();
    assert_eq!(
        stacks,
        [Stacking::Stacked, Stacking::Stacked, Stacking::None]
    );
    assert_eq!(values(&saved, copy), values(&source, id));
    Ok(())
}

/// What PowerPoint calls the kind of a series.
fn number(series: &Series) -> i32 {
    let own: [i32; 3] = match series.kind {
        ChartKind::Column => [51, 52, 53],
        ChartKind::Bar => [57, 58, 59],
        ChartKind::Line => [65, 66, 67],
        ChartKind::Area => [1, 76, 77],
        ChartKind::Scatter => [-4169; 3],
        ChartKind::Pie => [5; 3],
        ChartKind::Doughnut => [-4120; 3],
        ChartKind::Radar => [81; 3],
        ChartKind::FilledRadar => [82; 3],
    };
    own[series.stacking as usize]
}

/// `bench/office/odp_paste_check.ps1` lists what PowerPoint shows of them.
#[test]
#[ignore = "writes decks for a check with Microsoft Office"]
fn write_the_pasted_decks() -> Result<(), FileError> {
    use Stacking::{Percent, Stacked};
    type Change = fn(&mut Chart);
    let cases: [(&str, Change); 13] = [
        ("radar", |c| {
            c.series.iter_mut().for_each(|s| s.kind = ChartKind::Radar);
        }),
        ("radar-filled", |c| {
            c.series
                .iter_mut()
                .for_each(|s| s.kind = ChartKind::FilledRadar);
        }),
        ("columns", |_| ()),
        ("areas", |c| {
            c.series.iter_mut().for_each(|s| s.kind = ChartKind::Area);
        }),
        ("areas-stacked", |c| {
            for series in &mut c.series {
                (series.kind, series.stacking) = (ChartKind::Area, Stacked);
            }
        }),
        ("areas-percent", |c| {
            for series in &mut c.series {
                (series.kind, series.stacking) = (ChartKind::Area, Percent);
            }
        }),
        ("stack-and-line", |c| {
            c.series[..2].iter_mut().for_each(|s| s.stacking = Stacked);
            c.series[2].kind = ChartKind::Line;
        }),
        ("line-and-stack", |c| {
            c.series[1..].iter_mut().for_each(|s| s.stacking = Percent);
            c.series[0].kind = ChartKind::Line;
        }),
        ("stack-on-second-axis", |c| {
            c.series[1..].iter_mut().for_each(|s| {
                (s.stacking, s.secondary) = (Stacked, true);
            });
        }),
        ("mixed-bars", |c| c.series[2].kind = ChartKind::Bar),
        ("pie", |c| {
            c.series.iter_mut().for_each(|s| s.kind = ChartKind::Pie);
        }),
        ("levels", |c| {
            for series in &mut c.series {
                let all = series.categories.unwrap();
                series.categories = Some(cells(all.table, 0..2));
            }
        }),
        ("many-losses", |c| {
            c.look.legend.overlay = true;
            c.look.table = Some(DataTable::default());
            c.primary.y.look.scale.unit = scalar(10.);
            c.series[1].look.invert_negative = true;
        }),
    ];
    let folder = std::path::PathBuf::from(std::env::var_os("EOC_CHART_CASES").unwrap());
    let mut wanted = String::new();
    let mut session = Session::default();
    for (name, change) in cases {
        let (source, _) = deck(&mut session, change)?;
        let page = source.model().slides()[0];
        let host = session.create(FileFormat::Odp(V1_4))?;
        let before = session.document(host)?.snapshot()?;
        let target = SlidePasteTarget::Slides {
            slides: vec![page],
            at: 1,
        };
        let theme = SlideThemeMode::UseDestination;
        let (pasted, _) = session.paste_slides(before.version(), &source, &target, theme)?;
        let bytes = session.encode(&pasted, SaveTarget::NewFile)?;
        std::fs::write(folder.join(format!("{name}.odp")), &bytes).unwrap();
        let saved = session.open_bytes(&bytes)?;
        let saved = session.document(saved)?.snapshot()?;
        let (copy, chart) = chart(&saved);
        for (series, (title, row)) in chart.series.iter().zip(values(&saved, copy)) {
            let row = row.iter().map(|v| v.unwrap().to_string());
            let row = row.collect::<Vec<_>>().join(",");
            let axis = 1 + u32::from(series.secondary);
            wanted += &format!("{name}\t{title}\t{}\t{axis}\t{row}\n", number(series));
        }
    }
    std::fs::write(folder.join("wanted.txt"), wanted).unwrap();
    Ok(())
}
