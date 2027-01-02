//! The newer chart kinds as Excel 16.0.20625 stored them, from the file and back.
use std::io::{Cursor, Read, Write};

use eoc::model::{
    BinRule, CellAddress, CellValue, ChartColor, ChartFill, Comment, CommentTarget, ExtendedChart,
    ExtendedKind, ExtendedScale, GroupLabels, LegendPosition, ModelError, Object, ObjectId,
    Quartiles, Scalar, SheetGraphic, Snapshot, Table, Transaction,
};
use eoc::render::chart::{ChartLayout, LabelKind, extended_layout};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    workbook,
};
use eoc::text::{ChartWord, Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, ConversionSubject, DocumentApp, Package, Result};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const WATERFALL: &str = include_str!("../../../tests/fixtures/charts/excel-waterfall.xml");
const HISTOGRAM: &str = include_str!("../../../tests/fixtures/charts/excel-histogram.xml");
const PARETO: &str = include_str!("../../../tests/fixtures/charts/excel-pareto.xml");
const BOX: &str = include_str!("../../../tests/fixtures/charts/excel-box.xml");
const FUNNEL: &str = include_str!("../../../tests/fixtures/charts/excel-funnel.xml");
const TREEMAP: &str = include_str!("../../../tests/fixtures/charts/excel-treemap.xml");
const SUNBURST: &str = include_str!("../../../tests/fixtures/charts/excel-sunburst.xml");
const CHART: &str = "xl/charts/chartEx1.xml";
const DRAWING: &str = "xl/drawings/drawing1.xml";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

const STEPS: [(&str, f64); 6] = [
    ("Start", 100.),
    ("Sales", 50.),
    ("Costs", -30.),
    ("Tax", -20.),
    ("Other", 40.),
    ("End", 140.),
];

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn with_parts(bytes: &[u8], changes: &[(&str, String)]) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if changes.iter().all(|(path, _)| *path != name) {
            zip.raw_copy_file(file).unwrap();
        }
    }
    for (path, data) in changes {
        zip.start_file(*path, SimpleFileOptions::default()).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// The chart part on a worksheet, with the frame, the note and the hidden names of Excel.
/// The names and values of the chart, multiplied by `factor`.
fn fill(tx: &mut Transaction, table: ObjectId, factor: f64) -> std::result::Result<(), ModelError> {
    let mut set = |row, column, value| {
        let at = CellAddress { table, row, column };
        edit::set_value(tx, at, value)
    };
    set(0, 0, CellValue::Text("Step".into()))?;
    set(0, 1, CellValue::Text("Amount".into()))?;
    for (row, (name, value)) in (1..).zip(STEPS) {
        set(row, 0, CellValue::Text(name.into()))?;
        set(row, 1, CellValue::Number(value * factor))?;
    }
    Ok(())
}

fn book(chart: &str, names: [&str; 3]) -> Vec<u8> {
    let mut session = Session::default();
    let format = DocumentApp::Table.ooxml(Conformance::Transitional);
    let file = session.create(format).unwrap();
    let doc = session.document(file).unwrap();
    let state = doc.snapshot().unwrap();
    let id = state.model().order()[0];
    let state = doc.edit(state.version(), |tx| fill(tx, id, 1.)).unwrap();
    let bytes = session.encode(&state, SaveTarget::NewFile).unwrap();
    let sheet = &state.model().sheet(id).unwrap().name;
    charted(&bytes, sheet, chart, names)
}

/// Puts the chart on the first worksheet and its cells on `sheet`.
fn charted(bytes: &[u8], sheet: &str, chart: &str, names: [&str; 3]) -> Vec<u8> {
    let version = if chart.contains("_xlchart.v2.") { 2 } else { 1 };
    let defined: String = (names.iter().enumerate())
        .map(|(index, range)| {
            format!(r#"<definedName name="_xlchart.v{version}.{index}" hidden="1">{sheet}!{range}</definedName>"#)
        })
        .collect();
    let workbook = part(bytes, "xl/workbook.xml").replace(
        "</sheets>",
        &format!("</sheets><definedNames>{defined}</definedNames>"),
    );
    let cells = part(bytes, "xl/worksheets/sheet1.xml").replace(
        "</worksheet>",
        &format!(r#"<drawing xmlns:r="{REL}" r:id="rId1"/></worksheet>"#),
    );
    let types = part(bytes, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/><Override PartName="/xl/charts/chartEx1.xml" ContentType="application/vnd.ms-office.chartex+xml"/></Types>"#,
    );
    let links = |kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{kind}" Target="{target}"/></Relationships>"#
        )
    };
    let draw = "http://schemas.openxmlformats.org/drawingml/2006";
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="{draw}/spreadsheetDrawing" xmlns:a="{draw}/main"><xdr:twoCellAnchor><xdr:from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>13</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>22</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:cx1="http://schemas.microsoft.com/office/drawing/2015/9/8/chartex" Requires="cx1"><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/drawing/2014/chartex"><cx:chart xmlns:cx="http://schemas.microsoft.com/office/drawing/2014/chartex" xmlns:r="{REL}" r:id="rId1"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="0" name=""/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="3048000" y="254000"/><a:ext cx="6096000" cy="3657600"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1100"/><a:t>This chart isn't available in your version of Excel.</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
    );
    with_parts(
        bytes,
        &[
            ("xl/workbook.xml", workbook),
            ("xl/worksheets/sheet1.xml", cells),
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                links(&format!("{REL}/drawing"), "../drawings/drawing1.xml"),
            ),
            (DRAWING, drawing),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                links(
                    "http://schemas.microsoft.com/office/2014/relationships/chartEx",
                    "../charts/chartEx1.xml",
                ),
            ),
            (CHART, chart.to_owned()),
            ("[Content_Types].xml", types),
        ],
    )
}

fn waterfall() -> Vec<u8> {
    book(WATERFALL, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"])
}

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn sheet(state: &Snapshot) -> ObjectId {
    state.model().order()[0]
}

fn table(state: &Snapshot) -> &Table {
    workbook::table(state.model(), sheet(state)).unwrap()
}

fn chart(state: &Snapshot) -> ExtendedChart {
    let [drawing] = table(state).drawings() else {
        panic!("one drawing")
    };
    assert_eq!(drawing.name, "Chart 1");
    let SheetGraphic::Extended(chart) = &drawing.graphic else {
        panic!("{:?}", drawing.graphic)
    };
    chart.as_ref().clone()
}

/// The same chart over another worksheet, to compare charts of two documents.
fn on(mut chart: ExtendedChart, table: ObjectId) -> ExtendedChart {
    for series in &mut chart.series {
        let ranges = [
            &mut series.values,
            &mut series.categories,
            &mut series.name_cells,
        ];
        for range in ranges.into_iter().flatten() {
            range.table = table;
        }
    }
    chart
}

fn draw(state: &Snapshot) -> ChartLayout {
    drawn(
        state,
        &[
            (ChartWord::Title, "Name"),
            (ChartWord::Increase, "Up"),
            (ChartWord::Decrease, "Down"),
            (ChartWord::Total, "Sum"),
        ],
    )
}

fn drawn(state: &Snapshot, words: &[(ChartWord, &str)]) -> ChartLayout {
    let mut fonts = Fonts::default();
    for &(word, text) in words {
        fonts.set_chart_word(word, text);
    }
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let drawing = &table(state).drawings()[0];
    let layout = extended_layout(
        state,
        &chart(state),
        drawing.theme.as_deref(),
        &mut fonts,
        &style,
        640,
        384,
    )
    .unwrap();
    layout.paint().unwrap();
    layout
}

/// Every text of the chart.
fn labels(state: &Snapshot) -> Vec<String> {
    let layout = draw(state);
    let labels = layout.labels().iter().map(|label| label.text.clone());
    labels.collect()
}

fn texts(layout: &ChartLayout, wanted: impl Fn(LabelKind) -> bool) -> Vec<&str> {
    let labels = layout.labels().iter().filter(|label| wanted(label.kind));
    labels.map(|label| label.text.as_str()).collect()
}

/// Opens the file, changes the chart as the host does and saves it under a new name.
fn edited(
    bytes: &[u8],
    change: impl FnOnce(&mut ExtendedChart),
) -> Result<(Vec<u8>, ExtendedChart)> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let mut wanted = chart(&state);
    change(&mut wanted);
    let mut cells = table(&state).clone();
    let mut drawings = cells.drawings().to_vec();
    drawings[0].graphic = SheetGraphic::Extended(Box::new(wanted.clone()));
    cells.set_drawings(drawings).unwrap();
    let next = doc.edit(state.version(), |tx| {
        tx.replace(sheet(&state), Object::Table(cells))
    })?;
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    let undone = doc.undo(next.version())?;
    assert_eq!(chart(&undone), chart(&state));
    Ok((saved, wanted))
}

#[test]
fn excels_charts_are_read_drawn_and_hit() -> Result<()> {
    let state = open(&waterfall())?;
    let layout = draw(&state);
    let tick = |kind| matches!(kind, LabelKind::Tick { x: true, .. });
    assert_eq!(texts(&layout, tick), STEPS.map(|(name, _)| name));
    let data = |kind| matches!(kind, LabelKind::Data(_));
    assert_eq!(
        texts(&layout, data),
        ["100", "50", "-30", "-20", "40", "140"]
    );
    let legend = |kind| matches!(kind, LabelKind::Legend(_));
    assert_eq!(texts(&layout, legend), ["Up", "Down", "Sum"]);
    assert_eq!(layout.points().len(), 6);
    for (index, point) in layout.points().iter().enumerate() {
        let hit = layout.hit_test(point.position.x, point.position.y).unwrap();
        assert_eq!((hit.series, hit.point), (0, Some(index)));
    }

    let state = open(&book(HISTOGRAM, ["$B$1", "$B$2:$B$7", "$A$1"]))?;
    let layout = draw(&state);
    assert!(
        texts(&layout, tick)
            .iter()
            .all(|name| name.starts_with(['[', '(']))
    );

    let state = open(&book(PARETO, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"]))?;
    let layout = draw(&state);
    assert_eq!(texts(&layout, tick), ["End", "Start", "Sales", "Other"]);
    let share = |kind| {
        matches!(
            kind,
            LabelKind::Tick {
                secondary: true,
                ..
            }
        )
    };
    assert_eq!(texts(&layout, share).last(), Some(&"100%"));
    Ok(())
}

#[test]
fn a_chart_shows_only_the_words_that_the_host_gives() -> Result<()> {
    let state = open(&waterfall())?;
    let own = |kind| matches!(kind, LabelKind::Title | LabelKind::Legend(_));
    assert_eq!(texts(&draw(&state), own), ["Name", "Up", "Down", "Sum"]);
    let layout = drawn(&state, &[]);
    assert!(texts(&layout, own).is_empty());
    assert_eq!(layout.points().len(), 6);
    Ok(())
}

#[test]
fn changed_cells_move_the_bars_and_leave_the_chart_part_alone() -> Result<()> {
    let bytes = waterfall();
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let at = |row, column| CellAddress {
        table: sheet(&state),
        row,
        column,
    };
    let next = doc.edit(state.version(), |tx| {
        edit::set_value(tx, at(2, 1), CellValue::Number(80.))
    })?;
    let layout = draw(&next);
    let values: Vec<_> = texts(&layout, |kind| matches!(kind, LabelKind::Data(_)));
    assert_eq!(values[1], "80");
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    for path in [CHART, DRAWING] {
        assert_eq!(part(&saved, path), part(&bytes, path), "{path}");
    }

    // The part holds a copy of the name.
    let next = doc.edit(next.version(), |tx| {
        edit::set_value(tx, at(0, 1), CellValue::Text("Net & gross".into()))
    })?;
    let saved = part(&session.encode(&next, SaveTarget::NewFile)?, CHART);
    assert!(saved.contains(">Net &amp; gross<"), "{saved}");
    Ok(())
}

#[test]
fn a_chart_follows_inserted_rows_through_its_hidden_names() -> Result<()> {
    let bytes = waterfall();
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let next = doc.edit(state.version(), |tx| {
        edit::resize(
            tx,
            sheet(&state),
            edit::Axis::Rows,
            0,
            2,
            edit::Resize::Insert,
        )
    })?;
    let check = |state: &Snapshot| {
        let series = &chart(state).series[0];
        let first = [series.values, series.categories].map(|range| range.unwrap().first_row);
        assert_eq!(first, [3, 3]);
        assert_eq!(series.name_cells.unwrap().first_row, 2);
    };
    check(&next);
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, CHART), part(&bytes, CHART));
    assert!(part(&saved, "xl/workbook.xml").contains("$B$4:$B$9"));
    check(&open(&saved)?);
    Ok(())
}

#[test]
fn edited_settings_are_saved_and_the_rest_of_the_part_stays() -> Result<()> {
    let red = ChartFill::Solid(ChartColor::rgb([200, 30, 30]));
    let (saved, wanted) = edited(&waterfall(), |chart| {
        let title = chart.title.as_mut().unwrap();
        title.text = Some("Profit <2026>".into());
        title.font.bold = Some(true);
        chart.legend.as_mut().unwrap().docking.side = LegendPosition::Right;
        let series = &mut chart.series[0];
        series.kind = ExtendedKind::Waterfall {
            connected: false,
            totals: [0, 5].into(),
        };
        series.points.entry(2).or_default().fill = Some(red);
        series.values.as_mut().unwrap().row_count = 5;
        series.categories.as_mut().unwrap().row_count = 5;
        chart.axes[1].scale = ExtendedScale::Value {
            minimum: None,
            maximum: Some(Scalar::new(250.).unwrap()),
            major: Some(Scalar::new(50.).unwrap()),
            minor: None,
        };
    })?;
    let state = open(&saved)?;
    assert_eq!(chart(&state), on(wanted, sheet(&state)));
    let layout = draw(&state);
    assert_eq!(layout.points().len(), 5);
    assert_eq!(layout.points()[2].rgba, [200, 30, 30, 255]);
    let values = |kind| {
        matches!(
            kind,
            LabelKind::Tick {
                x: false,
                secondary: false
            }
        )
    };
    assert_eq!(
        texts(&layout, values),
        ["0", "50", "100", "150", "200", "250"]
    );
    let text = part(&saved, CHART);
    assert!(text.contains(r#"uniqueId="{00000000-B986-417F-97C1-B2BF7261FE9B}""#));
    assert!(part(&saved, DRAWING).contains("isn't available in your version"));

    let histogram = book(HISTOGRAM, ["$B$1", "$B$2:$B$7", "$A$1"]);
    let (saved, wanted) = edited(&histogram, |chart| {
        let ExtendedKind::Histogram(how) = &mut chart.series[0].kind else {
            panic!()
        };
        how.rule = BinRule::Count(3);
    })?;
    let state = open(&saved)?;
    assert_eq!(chart(&state), on(wanted, sheet(&state)));
    assert_eq!(draw(&state).points().len(), 3);
    Ok(())
}

#[test]
fn another_kind_of_the_same_cells_replaces_the_series() -> Result<()> {
    let pareto = chart(&open(&book(PARETO, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"]))?);
    let (saved, wanted) = edited(&waterfall(), |chart| {
        *chart = on(pareto, chart.series[0].values.unwrap().table);
    })?;
    let state = open(&saved)?;
    assert_eq!(chart(&state), on(wanted, sheet(&state)));
    assert_eq!(draw(&state).points().len(), 4);
    Ok(())
}

#[test]
fn a_kind_without_a_drawn_form_keeps_its_part_and_shows_the_note() -> Result<()> {
    let map = WATERFALL.replace(r#"layoutId="waterfall""#, r#"layoutId="regionMap""#);
    let bytes = book(&map, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"]);
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let [drawing] = table(&state).drawings() else {
        panic!()
    };
    assert!(matches!(drawing.graphic, SheetGraphic::Shapes { .. }));
    assert!(drawing.partial);
    let at = CellAddress {
        table: sheet(&state),
        row: 1,
        column: 1,
    };
    let next = doc.edit(state.version(), |tx| {
        edit::set_value(tx, at, CellValue::Number(1.))
    })?;
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    for path in [CHART, DRAWING] {
        assert_eq!(part(&saved, path), part(&bytes, path), "{path}");
    }
    Ok(())
}

#[test]
fn boxes_funnels_tiles_and_rings_are_drawn_hit_and_edited() -> Result<()> {
    let names = ["$A$2:$A$7", "$B$1", "$B$2:$B$7"];
    let data = |kind| matches!(kind, LabelKind::Data(_));

    // Every name has one value, so each box is a line with its mean.
    let bytes = book(BOX, names);
    let layout = draw(&open(&bytes)?);
    assert_eq!(layout.points().len(), 6);
    let (saved, wanted) = edited(&bytes, |chart| {
        let ExtendedKind::BoxWhisker(parts) = &mut chart.series[0].kind else {
            panic!()
        };
        parts.quartiles = Quartiles::Inclusive;
        parts.mean_line = true;
        chart.series[0].categories = None;
    })?;
    let state = open(&saved)?;
    assert_eq!(chart(&state), on(wanted, sheet(&state)));
    assert_eq!(draw(&state).points().len(), 1);

    // Negative values have neither a bar nor a label.
    let bytes = book(FUNNEL, names);
    let layout = draw(&open(&bytes)?);
    assert_eq!(layout.points().len(), 4);
    assert_eq!(texts(&layout, data), ["100", "50", "40", "140"]);
    let width = |index: usize| {
        let point = layout.points()[index].position;
        let inside = |x: &f64| {
            let hit = layout.hit_test(*x, point.y);
            hit.is_some_and(|hit| hit.point == Some(layout.points()[index].point))
        };
        (0..640).map(f64::from).filter(inside).count() as f64
    };
    assert!((width(1) / width(0) - 0.5).abs() < 0.01);

    for (source, kind) in [
        (TREEMAP, ExtendedKind::Treemap(GroupLabels::Overlapping)),
        (SUNBURST, ExtendedKind::Sunburst),
    ] {
        let bytes = book(source, names);
        let state = open(&bytes)?;
        assert_eq!(chart(&state).series[0].kind, kind);
        let layout = draw(&state);
        let order: Vec<_> = texts(&layout, data);
        assert_eq!(order, ["End", "Start", "Sales", "Other"]);
        for point in layout.points() {
            let hit = layout.hit_test(point.position.x, point.position.y).unwrap();
            assert_eq!(hit.point, Some(point.point));
        }
        let (saved, wanted) = edited(&bytes, |chart| {
            chart.series[0].kind = ExtendedKind::Treemap(GroupLabels::Banner);
            chart.series[0].values.as_mut().unwrap().row_count = 5;
            chart.series[0].categories.as_mut().unwrap().row_count = 5;
        })?;
        assert!(part(&saved, CHART).contains(r#"type="size""#));
        let state = open(&saved)?;
        assert_eq!(chart(&state), on(wanted, sheet(&state)));
        assert_eq!(draw(&state).points().len(), 3);
    }
    Ok(())
}

#[test]
fn looks_that_the_chart_leaves_open_come_from_its_style_part() -> Result<()> {
    let bytes = waterfall();
    let plain = draw(&open(&bytes)?);
    let office = "http://schemas.microsoft.com/office";
    let style = format!(
        r#"<cs:chartStyle xmlns:cs="{office}/drawing/2012/chartStyle" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" id="395"><cs:dataPoint><cs:spPr><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></cs:spPr></cs:dataPoint><cs:title><cs:fontRef idx="minor"><a:srgbClr val="FF0000"/></cs:fontRef><cs:defRPr sz="2800"/></cs:title></cs:chartStyle>"#
    );
    let types = part(&bytes, "[Content_Types].xml").replace(
        "</Types>",
        r#"<Override PartName="/xl/charts/style1.xml" ContentType="application/vnd.ms-office.chartstyle+xml"/></Types>"#,
    );
    let links = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{office}/2011/relationships/chartStyle" Target="style1.xml"/></Relationships>"#
    );
    let styled = with_parts(
        &bytes,
        &[
            ("[Content_Types].xml", types),
            ("xl/charts/style1.xml", style.clone()),
            ("xl/charts/_rels/chartEx1.xml.rels", links),
        ],
    );
    let title = |layout: &ChartLayout| {
        let mut labels = layout.labels().iter();
        let label = labels.find(|label| label.kind == LabelKind::Title).unwrap();
        (label.rgba, label.bounds.bottom - label.bounds.top)
    };
    let (rgba, height) = title(&draw(&open(&styled)?));
    assert_eq!(rgba, [255, 0, 0, 255]);
    assert!((height / title(&plain).1 - 2.).abs() < 0.01);
    let (saved, _) = edited(&styled, |chart| chart.legend = None)?;
    assert_eq!(part(&saved, "xl/charts/style1.xml"), style);
    Ok(())
}

#[test]
fn a_chart_on_a_renamed_sheet_shows_its_cells_and_no_file_gets_the_old_name() -> Result<()> {
    for source in [
        WATERFALL.to_owned(),
        WATERFALL.replace("_xlchart.v1.2", "Sheet1!$B$2:$B$7"),
    ] {
        let bytes = book(&source, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"]);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = sheet(&state);
        let next = doc.edit(state.version(), |tx| {
            workbook::rename_sheet(tx, id, "Profit & loss")
        })?;
        assert_eq!(labels(&next), labels(&state));
        let saved = session.encode(&next, SaveTarget::NewFile)?;
        assert_eq!(labels(&open(&saved)?), labels(&state));
        let back = doc.undo(next.version())?;
        let saved = session.encode(&back, SaveTarget::NewFile)?;
        assert_eq!(labels(&open(&saved)?), labels(&state));
    }
    Ok(())
}

/// The workbook in the other conformance class, and the parts that the plan names as lost.
fn converted(bytes: &[u8], class: Conformance) -> Result<(Vec<u8>, Vec<String>)> {
    let (package, document) = Package::open(bytes)?;
    let plan = package.plan_conversion(&document.snapshot()?, DocumentApp::Table.ooxml(class))?;
    let parts = plan
        .differences()
        .iter()
        .filter_map(|change| match &change.subject {
            ConversionSubject::Part(path) => Some(path.clone()),
            _ => None,
        });
    Ok((plan.encode_confirmed()?, parts.collect()))
}

#[test]
fn a_chart_moves_between_strict_and_transitional() -> Result<()> {
    let bytes = waterfall();
    let source = open(&bytes)?;
    let (strict, lost) = converted(&bytes, Conformance::Strict)?;
    assert!(
        !lost.iter().any(|path| path == CHART || path == DRAWING),
        "{lost:?}"
    );
    let drawing = part(&strict, DRAWING);
    assert!(drawing.contains("http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing"));
    assert!(!drawing.contains("drawingml/2006/"), "{drawing}");
    let (back, lost) = converted(&strict, Conformance::Transitional)?;
    assert!(
        !lost.iter().any(|path| path == CHART || path == DRAWING),
        "{lost:?}"
    );
    assert_eq!(part(&back, CHART), part(&bytes, CHART));
    for bytes in [&strict, &back] {
        let state = open(bytes)?;
        assert_eq!(chart(&state), on(chart(&source), sheet(&state)));
        assert_eq!(labels(&state), labels(&source));
    }
    Ok(())
}

#[test]
fn a_note_beside_a_chart_has_its_numbered_box_in_the_drawing_of_a_strict_sheet() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&waterfall())?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let note = Comment {
        target: CommentTarget::Cell(CellAddress {
            table: sheet(&state),
            row: 8,
            column: 0,
        }),
        author: "EOC".into(),
        created_unix_ms: 0,
        text: "A note".into(),
    };
    let next = doc.edit(state.version(), |tx| tx.insert_comment(note).map(drop))?;
    let bytes = session.encode(&next, SaveTarget::NewFile)?;
    assert_eq!(labels(&open(&bytes)?), labels(&state));
    let (strict, lost) = converted(&bytes, Conformance::Strict)?;
    assert!(
        !lost.iter().any(|path| path == CHART || path == DRAWING),
        "{lost:?}"
    );
    // Excel opens the file only when the note names its box.
    let note = |bytes: &[u8]| part(bytes, "xl/comments1.xml");
    assert!(
        note(&strict).contains(r#"shapeId="1025""#),
        "{}",
        note(&strict)
    );
    let drawing = part(&strict, DRAWING);
    assert_eq!(drawing.matches(r#"id="1025""#).count(), 1, "{drawing}");
    let sheet1 = part(&strict, "xl/worksheets/sheet1.xml");
    assert_eq!(sheet1.matches("<drawing ").count(), 1, "{sheet1}");
    let (back, _) = converted(&strict, Conformance::Transitional)?;
    assert!(!part(&back, DRAWING).contains(r#"id="1025""#));
    for bytes in [&strict, &back] {
        let state = open(bytes)?;
        assert_eq!(table(&state).drawings().len(), 1);
        assert_eq!(state.model().comments().count(), 1);
    }
    Ok(())
}

#[test]
fn a_drawing_that_needs_other_parts_stays_out_and_is_named() -> Result<()> {
    let bytes = waterfall();
    let slicer = part(&bytes, DRAWING).replace(
        "</xdr:wsDr>",
        r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="9" cy="9"/><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="9" name="Slicer"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/drawing/2010/slicer"/></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:absoluteAnchor></xdr:wsDr>"#,
    );
    let (strict, lost) = converted(
        &with_parts(&bytes, &[(DRAWING, slicer)]),
        Conformance::Strict,
    )?;
    for path in [CHART, DRAWING] {
        assert!(lost.iter().any(|part| part == path), "{path} {lost:?}");
    }
    assert!(table(&open(&strict)?).drawings().is_empty());
    Ok(())
}

#[test]
fn rows_stay_in_place_under_a_chart_that_cannot_follow_them() -> Result<()> {
    let map = WATERFALL.replace(r#"layoutId="waterfall""#, r#"layoutId="regionMap""#);
    for (source, free) in [
        (map.clone(), true),
        (map.replace("_xlchart.v1.2", "Sheet1!$B$2:$B$7"), false),
    ] {
        let bytes = book(&source, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"]);
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let id = sheet(&state);
        let moved = doc.edit(state.version(), |tx| {
            edit::resize(tx, id, edit::Axis::Rows, 0, 2, edit::Resize::Insert)
        });
        assert_eq!(moved.is_ok(), free);
    }
    Ok(())
}

#[test]
fn a_chart_of_a_sheet_that_loads_later_is_marked_until_it_is_completed() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let state = doc.edit(state.version(), |tx| {
        let first = tx.model().order()[0];
        let data = workbook::add_sheet(tx, "Data")?;
        fill(tx, first, 1.)?;
        fill(tx, data, 2.)
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let names = ["$A$2:$A$7", "$B$1", "$B$2:$B$7"];
    let bytes = charted(&bytes, "Data", WATERFALL, names);
    let whole = open(&bytes)?;
    assert_eq!(
        chart(&whole).series[0].values.unwrap().table,
        whole.model().order()[1]
    );

    let mut session = Session::default();
    let file = session.open_first_bytes(&bytes, 1)?;
    let start = session.document(file)?.snapshot()?;
    let waiting = &table(&start).drawings()[0];
    assert!(waiting.untracked && waiting.partial);
    assert!(!matches!(waiting.graphic, SheetGraphic::Extended(_)));
    while let Some(batch) = session.prepare_load(file, 1)? {
        session.publish_load(file, batch)?;
    }
    let loaded = session.document(file)?.snapshot()?;
    let complete = &table(&loaded).drawings()[0];
    assert!(!complete.untracked && !complete.partial);
    assert_eq!(labels(&loaded), labels(&whole));
    assert!(labels(&loaded).contains(&"280".to_owned()));
    Ok(())
}

/// The chart over cells of its own, with the ranges of its categories, name and values.
fn over(chart: &str, cells: &[(u32, u32, CellValue)], names: [&str; 3]) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let table = sheet(&state);
    let state = doc.edit(state.version(), |tx| {
        for (row, column, value) in cells {
            let at = CellAddress {
                table,
                row: *row,
                column: *column,
            };
            edit::set_value(tx, at, value.clone())?;
        }
        Ok(())
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let name = &state.model().sheet(table).unwrap().name;
    Ok(charted(&bytes, name, chart, names))
}

fn word(text: &str) -> CellValue {
    CellValue::Text(text.into())
}

fn ticks(state: &Snapshot) -> Vec<String> {
    let layout = draw(state);
    let names = texts(&layout, |kind| {
        matches!(kind, LabelKind::Tick { x: true, .. })
    });
    names.into_iter().map(str::to_owned).collect()
}

#[test]
fn a_series_is_named_by_all_filled_cells_of_its_range() -> Result<()> {
    let cells = [
        (0, 1, word("Sales")),
        (1, 1, CellValue::Number(40.)),
        (3, 1, word("net")),
        (4, 0, word("a")),
        (5, 0, word("b")),
        (6, 0, word("c")),
        (7, 0, word("d")),
        (4, 1, CellValue::Number(30.)),
        (5, 1, CellValue::Number(12.)),
        (6, 1, CellValue::Number(25.)),
        (7, 1, CellValue::Number(9.)),
    ];
    let bytes = over(WATERFALL, &cells, ["$A$5:$A$8", "$B$1:$B$4", "$B$5:$B$8"])?;
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let named = |state: &Snapshot| {
        state.extended_chart_data(&chart(state)).unwrap()[0]
            .name
            .clone()
    };
    assert_eq!(named(&state), "Sales 40 net");
    let next = doc.edit(state.version(), |tx| {
        let at = CellAddress {
            table: sheet(&state),
            row: 2,
            column: 1,
        };
        edit::set_value(tx, at, word("& more"))
    })?;
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    assert!(part(&saved, CHART).contains(":v>Sales 40 &amp; more net<"));
    assert_eq!(named(&open(&saved)?), "Sales 40 & more net");
    Ok(())
}

#[test]
fn several_columns_of_names_are_levels_and_each_kind_shows_its_own() -> Result<()> {
    let rows = [
        (Some("Fruit"), "Apple", 30.),
        (Some("Fruit"), "Pear", 12.),
        (Some("Bread"), "Rye", 25.),
        (None, "Oat", 6.),
    ];
    let mut cells = vec![(0, 2, word("Sales"))];
    for (row, (group, item, value)) in (1..).zip(rows) {
        cells.extend(group.map(|group| (row, 0, word(group))));
        cells.push((row, 1, word(item)));
        cells.push((row, 2, CellValue::Number(value)));
    }
    let names = ["$A$2:$B$5", "$C$1", "$C$2:$C$5"];
    for chart in [WATERFALL, BOX] {
        let state = open(&over(chart, &cells, names)?)?;
        assert_eq!(ticks(&state), ["Apple", "Pear", "Rye", "Oat"]);
    }
    let state = open(&over(PARETO, &cells, names)?)?;
    let data = state.extended_chart_data(&chart(&state)).unwrap();
    let groups = ["Fruit", "Fruit", "Bread"].map(|name| Some(name.to_owned()));
    let groups: Vec<_> = groups.into_iter().chain([None]).collect();
    assert_eq!(data[0].categories.as_deref(), Some(&groups[..]));
    Ok(())
}

#[test]
fn points_in_a_row_need_their_direction_in_the_file() -> Result<()> {
    let mut cells = vec![(1, 0, word("Sales"))];
    for (column, (name, value)) in (1..).zip(STEPS) {
        cells.push((0, column, word(name)));
        cells.push((1, column, CellValue::Number(value)));
    }
    let names = ["$B$1:$G$1", "$A$2", "$B$2:$G$2"];
    let across = WATERFALL.replace("<cx:f>_xlchart.v1.0", r#"<cx:f dir="row">_xlchart.v1.0"#);
    let across = across.replace("<cx:f>_xlchart.v1.2", r#"<cx:f dir="row">_xlchart.v1.2"#);
    assert_ne!(across, WATERFALL);
    let bytes = over(&across, &cells, names)?;
    let state = open(&bytes)?;
    assert!(chart(&state).series[0].across);
    assert_eq!(ticks(&state), STEPS.map(|(name, _)| name));
    // Without the names the data of the series is written anew.
    let (saved, _) = edited(&bytes, |chart| chart.series[0].categories = None)?;
    assert_eq!(part(&saved, CHART).matches(r#"dir="row""#).count(), 1);
    assert_eq!(draw(&open(&saved)?).points().len(), 6);

    // Without it Excel takes the cells as levels of one point.
    let state = open(&over(WATERFALL, &cells, names)?)?;
    assert!(matches!(
        table(&state).drawings()[0].graphic,
        SheetGraphic::Shapes { .. }
    ));
    Ok(())
}

#[test]
fn ranges_of_different_lengths_give_the_points_that_excel_shows() -> Result<()> {
    let cells: Vec<_> = [("a", 30.), ("b", 12.), ("a", 25.), ("d", 6.)]
        .into_iter()
        .zip(1..)
        .flat_map(|((name, value), row)| [(row, 0, word(name)), (row, 1, CellValue::Number(value))])
        .collect();
    let values = |chart_part, names| -> Result<_> {
        let state = open(&over(chart_part, &cells, names)?)?;
        let mut data = state.extended_chart_data(&chart(&state)).unwrap();
        Ok(data.swap_remove(0))
    };
    let short = ["$A$2:$A$5", "$B$1", "$B$2:$B$3"];
    assert_eq!(values(WATERFALL, short)?.values, [None; 4]);
    assert_eq!(values(FUNNEL, short)?.values, [None; 4]);
    assert_eq!(
        values(BOX, short)?.values,
        [Some(30.), Some(12.), None, None]
    );
    assert_eq!(values(PARETO, short)?.values, [Some(1.); 4]);
    let long = values(WATERFALL, ["$A$2:$A$3", "$B$1", "$B$2:$B$5"])?;
    assert_eq!(long.values, [30., 12., 25., 6.].map(Some));
    assert_eq!(long.categories.unwrap()[2..], [None, None]);
    // A name from more cells than points counts as a longer range.
    let named = values(WATERFALL, ["$A$2:$A$3", "$D$1:$D$3", "$B$2:$B$3"])?;
    assert_eq!(named.values, [None; 3]);
    Ok(())
}

/// The chart with labels that show name, category and value.
fn labelled(chart: &str) -> String {
    let start = chart.find("<cx:dataLabels").unwrap_or(chart.len());
    let end = chart.find("</cx:dataLabels>");
    let end = end.map_or(start, |end| end + "</cx:dataLabels>".len());
    let bare = format!("{}{}", &chart[..start], &chart[end..]);
    let shown = r#"<cx:dataLabels><cx:visibility seriesName="1" categoryName="1" value="1"/></cx:dataLabels><cx:dataId "#;
    bare.replacen("<cx:dataId ", shown, 1)
}

fn told(chart: &str, cells: &[(u32, u32, CellValue)], names: [&str; 3]) -> Result<Vec<String>> {
    let state = open(&over(&labelled(chart), cells, names)?)?;
    let layout = draw(&state);
    let texts = texts(&layout, |kind| matches!(kind, LabelKind::Data(_)));
    Ok(texts.into_iter().map(str::to_owned).collect())
}

#[test]
fn a_label_numbers_the_point_that_has_no_name() -> Result<()> {
    let cells = [
        (0, 1, word("S")),
        (1, 0, word("a")),
        (1, 1, CellValue::Number(30.)),
        (2, 1, CellValue::Number(12.)),
    ];
    let names = ["$A$2:$A$3", "$B$1", "$B$2:$B$3"];
    assert_eq!(told(WATERFALL, &cells, names)?, ["S, a, 30", "S, 2, 12"]);
    assert_eq!(told(FUNNEL, &cells, names)?, ["S, a, 30", "S, 2, 12"]);
    let boxes = told(BOX, &cells, names)?;
    assert!(boxes.contains(&"S, a, 30".to_owned()), "{boxes:?}");
    assert!(boxes.contains(&"S, 2, 12".to_owned()), "{boxes:?}");
    Ok(())
}

#[test]
fn digits_stored_as_text_count_as_zero() -> Result<()> {
    let cells = [
        (0, 1, word("S")),
        (1, 0, word("a")),
        (1, 1, CellValue::Number(30.)),
        (2, 0, word("b")),
        (2, 1, word("99")),
    ];
    let state = open(&over(
        WATERFALL,
        &cells,
        ["$A$2:$A$3", "$B$1", "$B$2:$B$3"],
    )?)?;
    let data = state.extended_chart_data(&chart(&state)).unwrap();
    assert_eq!(data[0].values, [Some(30.), Some(0.)]);
    Ok(())
}

#[test]
fn one_point_is_enough_for_a_chart() -> Result<()> {
    let cells = [
        (0, 1, word("S")),
        (1, 0, word("a")),
        (1, 1, CellValue::Number(30.)),
    ];
    let names = ["$A$2", "$B$1", "$B$2"];
    assert_eq!(told(PARETO, &cells, names)?, ["S, a, 30"]);
    // The axis of a box without spread ends at 1, and its labels stand at the edge.
    let boxes = told(BOX, &cells, names)?;
    assert!(!boxes.is_empty() && boxes.iter().all(|text| text == "S, a, 30"));
    Ok(())
}

#[test]
fn only_the_items_of_a_sunburst_show_their_values() -> Result<()> {
    let cells = [
        (0, 2, word("S")),
        (1, 0, word("g")),
        (1, 1, word("a")),
        (1, 2, CellValue::Number(30.)),
        (2, 0, word("g")),
        (2, 1, word("b")),
        (2, 2, CellValue::Number(12.)),
    ];
    let texts = told(SUNBURST, &cells, ["$A$2:$B$3", "$C$1", "$C$2:$C$3"])?;
    // A long text stands in several lines.
    let all = texts.concat().replace(' ', "");
    for item in ["S,a,30", "S,b,12", "S,g"] {
        assert!(all.contains(item), "{all}");
    }
    assert!(!all.contains("42"), "{all}");
    Ok(())
}

#[test]
fn an_empty_group_keeps_its_color_in_tiles_only() -> Result<()> {
    let values = [("a", 3.), ("b", 0.), ("c", 12.)];
    let mut cells = vec![(0, 1, word("S"))];
    for (row, (name, value)) in (1..).zip(values) {
        cells.push((row, 0, word(name)));
        cells.push((row, 1, CellValue::Number(value)));
    }
    let colors = |chart_part: &str| -> Result<Vec<_>> {
        let state = open(&over(
            chart_part,
            &cells,
            ["$A$2:$A$4", "$B$1", "$B$2:$B$4"],
        )?)?;
        let layout = draw(&state);
        let points = layout.points().iter();
        Ok(points.map(|point| (point.point, point.rgba)).collect())
    };
    let (tiles, rings) = (colors(TREEMAP)?, colors(SUNBURST)?);
    let of = |list: &[(usize, [u8; 4])], index| {
        let found = list.iter().find(|(point, _)| *point == index);
        found.unwrap().1
    };
    assert_eq!(of(&tiles, 0), of(&rings, 0));
    assert_ne!(of(&tiles, 2), of(&rings, 2));
    Ok(())
}

/// Measured with saved files in all seven kinds.
#[test]
fn logical_values_and_errors_are_plotted_as_in_excel() -> Result<()> {
    let formula = |source: &str| CellValue::Formula(source.into());
    let rows = [
        (CellValue::Boolean(true), CellValue::Boolean(true), Some(1.)),
        (formula("=NA()"), CellValue::Boolean(false), Some(0.)),
        (word("c"), formula("=NA()"), None),
        (word("d"), formula("=1/0"), Some(0.)),
        (word("e"), formula("=\"\""), Some(0.)),
        (word("f"), formula("=2+3"), Some(5.)),
    ];
    let mut cells = vec![(0, 1, word("S"))];
    for (row, (name, value, _)) in (1..).zip(&rows) {
        cells.push((row, 0, name.clone()));
        cells.push((row, 1, value.clone()));
    }
    let bytes = over(WATERFALL, &cells, ["$A$2:$A$7", "$B$1", "$B$2:$B$7"])?;
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let context = Context {
        now: 45_123.,
        seed: 1,
        cell_limit: 64,
    };
    let version = doc.snapshot()?.version();
    let report = Calculator::default()
        .calculate(doc, version, Command::Rebuild, context)
        .unwrap();
    let state = report.snapshot;
    let data = state.extended_chart_data(&chart(&state)).unwrap();
    assert_eq!(data[0].values, rows.map(|(_, _, value)| value));
    let names = data[0].categories.as_ref().unwrap();
    let names: Vec<_> = names.iter().map(|name| name.as_deref().unwrap()).collect();
    assert_eq!(names, ["TRUE", "#N/A", "c", "d", "e", "f"]);
    Ok(())
}
