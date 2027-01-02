use eoc_model::{
    Axis, BarShape, Cell, CellAddress, DataLabels, DataTable, Document, ErrorAmount, ErrorBars,
    ErrorSides, ErrorSource, LegendPosition, Model, ModelError, Object, ObjectId, Scalar, Series,
    Stacking, Table,
};

use super::*;
use crate::chart::Notes;
use crate::odf::{OFFICE, STYLE, TABLE, TEXT, XLINK};
use crate::sheet::region;
use crate::xml::parse;
use OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended};

const VERSIONS: [OdfVersion; 4] = [V1_2, V1_3, V1_4, V1_4Extended];
const SHEET: &str = "A'1.2 & 3";

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn sample() -> Result<(Model, ObjectId)> {
    let mut table = Table::new(5, 4)?;
    for (row, col, value) in [
        (0, 1, "B & <1>"),
        (1, 0, "1"),
        (2, 0, "0"),
        (3, 0, "4"),
        (1, 1, "3.5"),
        (3, 1, "0"),
        (1, 2, "4"),
        (2, 2, "-8"),
        (3, 2, "1"),
        (1, 3, "X"),
        (2, 3, "Y"),
        (3, 3, "Z"),
    ] {
        table.set(row, col, cell(value))?;
    }
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    Ok((model, id))
}

fn item(id: ObjectId, kind: ChartKind) -> Series {
    let mut item = Series::new("  A & <3>\t4\n".into(), kind, region(id, 1..4, 1..2));
    item.categories = Some(region(id, 1..4, 0..1));
    item.labels = DataLabels {
        value: true,
        category: true,
        percent: matches!(kind, ChartKind::Pie | ChartKind::Doughnut),
        series: false,
    };
    item
}

fn serialize(
    doc: &Document,
    source: ObjectId,
    chart: &Chart,
    version: OdfVersion,
) -> Result<String> {
    let snapshot = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.insert(Object::Chart(chart.clone()))?;
        Ok(())
    })?;
    let id = *snapshot.model().order().last().unwrap();
    doc.undo(snapshot.version())?;
    write_odf(&snapshot, id, &[(source, SHEET)], version)
}

fn five_rounds(
    doc: &Document,
    source: ObjectId,
    chart: &Chart,
    version: OdfVersion,
) -> Result<String> {
    let first = serialize(doc, source, chart, version)?;
    let mut xml = first.clone();
    for _ in 0..5 {
        let decoded = read_odf(&xml, &[(source, SHEET)])?;
        assert_eq!(&decoded, chart);
        xml = serialize(doc, source, &decoded, version)?;
        assert_eq!(xml, first);
    }
    Ok(first)
}

#[test]
fn all_classes_and_versions_round_trip_checked_sources_and_labels() -> Result<()> {
    let (model, sheet) = sample()?;
    let model = Document::new(model)?;
    for version in VERSIONS {
        for (kind, class) in [
            (ChartKind::Column, "chart:bar"),
            (ChartKind::Bar, "chart:bar"),
            (ChartKind::Line, "chart:line"),
            (ChartKind::Area, "chart:area"),
            (ChartKind::Scatter, "chart:scatter"),
            (ChartKind::Pie, "chart:circle"),
            (ChartKind::Doughnut, "chart:ring"),
            (ChartKind::Radar, "chart:radar"),
            (ChartKind::FilledRadar, "chart:filled-radar"),
        ] {
            let mut chart = Chart::new("A < B & C".into(), vec![item(sheet, kind)]);
            if !matches!(kind, ChartKind::Pie | ChartKind::Doughnut) {
                chart.primary.x = Axis {
                    title: "X".into(),
                    hidden: true,
                    reversed: false,
                    ..Axis::default()
                };
                chart.primary.y = Axis {
                    title: "Y".into(),
                    hidden: false,
                    reversed: true,
                    ..Axis::default()
                };
            }
            let xml = five_rounds(&model, sheet, &chart, version)?;
            let doc = parse(&xml)?;
            assert_eq!(
                doc.root_element().attribute((OFFICE, "version")),
                Some(version.as_str())
            );
            assert_eq!(xml.contains("xmlns:loext="), version == V1_4Extended);
            let series = doc
                .descendants()
                .find(|n| n.has_tag_name((CHART, "series")))
                .unwrap();
            assert_eq!(series.attribute((CHART, "class")), Some(class));
            assert_eq!(
                series.attribute((CHART, "values-cell-range-address")),
                Some("'A''1.2 & 3'.$B$2:.$B$4")
            );
            assert_eq!(series.attribute((CHART, "label-cell-address")), None);
            assert_eq!(
                single(series, CHART, "domain")?.is_some(),
                kind == ChartKind::Scatter
            );
            if matches!(kind, ChartKind::Bar | ChartKind::Column) {
                let x = doc
                    .descendants()
                    .find(|n| n.attribute((CHART, "dimension")) == Some("x"))
                    .unwrap();
                assert!(single(x, CHART, "categories")?.is_some());
                let p = required(required(x, CHART, "title")?, TEXT, "p")?;
                assert_eq!(
                    p.text(),
                    Some(if kind == ChartKind::Bar { "Y" } else { "X" })
                );
                let style = doc
                    .descendants()
                    .find(|n| n.attribute((STYLE, "name")) == Some("X"))
                    .unwrap();
                let props = required(style, STYLE, "chart-properties")?;
                assert_eq!(
                    props.attribute((CHART, "visible")),
                    Some(if kind == ChartKind::Bar {
                        "true"
                    } else {
                        "false"
                    })
                );
            }
        }
    }
    Ok(())
}

/// The series and the setting that a refusal names.
fn named(result: Result<String>) -> (Option<u32>, ChartDetail) {
    match result {
        Err(Error::Model(ModelError::FormatLoss {
            loss: eoc_model::FormatLoss::Chart(detail),
            place,
        })) => (place.series, detail),
        other => panic!("{other:?} names no setting"),
    }
}

#[test]
fn combinations_bind_each_axis_and_gate_new_regressions_by_version() -> Result<()> {
    let (model, sheet) = sample()?;
    let model = Document::new(model)?;
    for trend in [
        Trendline::Linear,
        Trendline::Exponential,
        Trendline::Logarithmic,
        Trendline::Power,
        Trendline::Polynomial(6),
        Trendline::MovingAverage(3),
    ] {
        let mut line = item(sheet, ChartKind::Line);
        line.name = "L".into();
        line.secondary = true;
        line.values = Some(region(sheet, 1..4, 2..3));
        line.categories = Some(region(sheet, 1..4, 3..4));
        line.trendline = Some(trend);
        let mut chart = Chart::new(String::new(), vec![item(sheet, ChartKind::Column), line]);
        chart.secondary.x.title = "X2".into();
        chart.secondary.x.hidden = true;
        chart.secondary.y.reversed = true;
        for (version, legend) in VERSIONS.into_iter().zip([
            None,
            Some(LegendPosition::Top),
            Some(LegendPosition::Left),
            Some(LegendPosition::Bottom),
        ]) {
            chart.legend = legend;
            chart.series[1].labels.series = version != V1_2;
            if version == V1_2
                && matches!(
                    trend,
                    Trendline::Polynomial(_) | Trendline::MovingAverage(_)
                )
            {
                assert_eq!(
                    named(serialize(&model, sheet, &chart, version)),
                    (Some(1), ChartDetail::Trendline)
                );
            } else {
                let xml = five_rounds(&model, sheet, &chart, version)?;
                assert!(xml.contains(r#"chart:attached-axis="secondary-y""#));
                assert_eq!(xml.contains("chart:data-label-series="), version != V1_2);
            }
        }
    }
    let mut chart = Chart::new(String::new(), vec![item(sheet, ChartKind::Area)]);
    chart.series[0].labels.series = true;
    assert_eq!(
        named(serialize(&model, sheet, &chart, V1_2)),
        (Some(0), ChartDetail::SeriesInLabels)
    );
    Ok(())
}

fn cache_values(xml: &str) -> Result<Vec<Vec<Option<String>>>> {
    let tree = parse(xml)?;
    let table = tree
        .descendants()
        .find(|n| n.has_tag_name((TABLE, "table")))
        .unwrap();
    let rows = required(table, TABLE, "table-rows")?;
    Ok(rows
        .children()
        .filter(Node::is_element)
        .map(|row| {
            row.children()
                .filter(Node::is_element)
                .map(|cell| cell.attribute((OFFICE, "value")).map(str::to_owned))
                .collect()
        })
        .collect())
}

#[test]
fn cell_names_and_numeric_cache_follow_snapshot_edits_and_undo() -> Result<()> {
    let (mut model, sheet) = sample()?;
    let mut first = item(sheet, ChartKind::Scatter);
    first.name_cell = Some(CellAddress {
        table: sheet,
        row: 0,
        column: 1,
    });
    let mut second = item(sheet, ChartKind::Scatter);
    second.values = Some(region(sheet, 1..4, 2..3));
    second.name = "C".into();
    let chart = Chart::new(String::new(), vec![first, second]);
    let id = model.insert(Object::Chart(chart))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let sheets = [(sheet, SHEET)];
    let Object::Table(grid) = initial.model().object(sheet)? else {
        panic!()
    };
    let mut modified = grid.clone();
    modified.set(0, 1, cell("B2"))?;
    modified.set(1, 1, cell("-1"))?;
    modified.set(2, 0, cell("2.25"))?;
    let changed = doc.edit(initial.version(), |tx| {
        tx.replace(sheet, Object::Table(modified))
    })?;
    let restored = doc.undo(changed.version())?;
    for version in VERSIONS {
        let first = write_odf(&initial, id, &sheets, version)?;
        let before = read_odf(&first, &sheets)?;
        assert_eq!(before.series[0].name, "B & <1>");
        assert_eq!(before.series[1].name, "C");
        assert_eq!(
            before.series[0].name_cell,
            Some(CellAddress {
                table: sheet,
                row: 0,
                column: 1
            })
        );
        let cache = cache_values(&first)?;
        assert_eq!(cache.len(), 3);
        assert_eq!(
            cache[0],
            [Some("1".into()), Some("3.5".into()), Some("4".into())]
        );
        assert_eq!(cache[1], [Some("0".into()), None, Some("-8".into())]);
        assert_eq!(
            cache[2],
            [Some("4".into()), Some("0".into()), Some("1".into())]
        );
        let updated = write_odf(&changed, id, &sheets, version)?;
        let after = read_odf(&updated, &sheets)?;
        assert_eq!(after.series[0].name, "B2");
        assert_eq!(after.series[0].name_cell, before.series[0].name_cell);
        let cache = cache_values(&updated)?;
        assert_eq!(cache[0][1].as_deref(), Some("-1"));
        assert_eq!(cache[1][0].as_deref(), Some("2.25"));
        assert_eq!(write_odf(&restored, id, &sheets, version)?, first);
        let start = first.find("<table:table ").unwrap();
        let end = first.find("</table:table>").unwrap() + "</table:table>".len();
        let absent = read_odf(&format!("{}{}", &first[..start], &first[end..]), &sheets)?;
        assert!(absent.series[0].name.is_empty());
        assert!(absent.series[1].name.is_empty());
        assert_eq!(absent.series[0].name_cell, before.series[0].name_cell);
    }
    Ok(())
}

#[test]
fn values_names_and_domains_cannot_publish_an_unconfirmed_formula() -> Result<()> {
    for (row, col) in [(0, 1), (1, 0), (3, 1)] {
        let (mut model, sheet) = sample()?;
        let mut series = item(sheet, ChartKind::Scatter);
        series.name_cell = Some(CellAddress {
            table: sheet,
            row: 0,
            column: 1,
        });
        let id = model.insert(Object::Chart(Chart::new(String::new(), vec![series])))?;
        let Object::Table(grid) = model.object(sheet)? else {
            panic!()
        };
        let mut table = grid.clone();
        table.set(row, col, cell("=1+1"))?;
        let doc = Document::new(model)?;
        let changed = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.replace(sheet, Object::Table(table))
        })?;
        let addr = CellAddress {
            table: sheet,
            row,
            column: col,
        };
        assert_eq!(
            write_odf(&changed, id, &[(sheet, SHEET)], V1_4),
            Err(Error::Model(ModelError::UnconfirmedCell(addr)))
        );
    }
    Ok(())
}

fn fixture() -> String {
    format!(
        r#"<o:document-content xmlns:o="{OFFICE}" xmlns:c="{CHART}" xmlns:s="{STYLE}" xmlns:t="{TABLE}" xmlns:p="{TEXT}" xmlns:x="{XLINK}" o:version="1.4">
 <o:automatic-styles>
  <s:style s:name="S" s:family="chart"><s:chart-properties c:data-label-text="true" c:regression-type="polynomial"/></s:style>
  <s:style s:name="S1" s:family="chart" s:parent-style-name="S"><s:chart-properties c:data-label-number="value"/></s:style>
  <s:style s:name="R" s:family="chart"><s:chart-properties c:regression-max-degree="4"/></s:style>
  <s:style s:name="L" s:family="chart"><s:chart-properties c:data-label-series="true"/></s:style>
 </o:automatic-styles>
 <o:body><o:chart><c:chart c:class="c:scatter" x:type="simple" x:href=".">
  <c:title><p:p>X<p:s p:c="2"/>Y</p:p></c:title>
  <c:plot-area>
   <c:axis c:dimension="x" c:name="X"/>
   <c:axis c:dimension="y" c:name="Y"/>
   <c:axis c:dimension="y" c:name="Y2"/>
   <c:series c:values-cell-range-address="local-table.B2:.B4" c:label-cell-address="local-table.C1" c:style-name="S1">
    <c:domain t:cell-range-address="local-table.A2:.A4"/>
    <c:regression-curve c:style-name="R"/>
    <c:data-point c:repeated="3"/>
    <c:data-label c:style-name="L"/>
   </c:series>
   <c:series c:values-cell-range-address="local-table.C2:.C4" c:label-cell-address="local-table.A1" c:attached-axis="Y2"/>
  </c:plot-area>
  <t:table t:name="local-table">
   <t:table-column t:number-columns-repeated="3"/>
   <t:table-row>
    <t:table-cell t:number-columns-repeated="2" o:value-type="string" o:string-value="A"/>
    <t:table-cell o:value-type="string"><p:p>C</p:p></t:table-cell>
   </t:table-row>
   <t:table-row t:number-rows-repeated="3">
    <t:table-cell t:number-columns-repeated="3" o:value-type="float" o:value="1"/>
   </t:table-row>
  </t:table>
 </c:chart></o:chart></o:body>
</o:document-content>"#
    )
}

#[test]
fn local_source_resolves_addresses_style_cascade_and_reused_domains() -> Result<()> {
    let (_, sheet) = sample()?;
    let xml = fixture();
    let chart = read_odf(&xml, &[(sheet, "local-table")])?;
    assert_eq!(chart.title, "X  Y");
    assert_eq!(chart.legend, None);
    assert_eq!(chart.series.len(), 2);
    let first = &chart.series[0];
    assert_eq!(first.kind, ChartKind::Scatter);
    assert_eq!(first.name, "C");
    assert_eq!(first.values, Some(region(sheet, 1..4, 1..2)));
    assert_eq!(first.categories, Some(region(sheet, 1..4, 0..1)));
    assert_eq!(
        first.name_cell,
        Some(CellAddress {
            table: sheet,
            row: 0,
            column: 2
        })
    );
    assert_eq!(first.trendline, Some(Trendline::Polynomial(4)));
    assert_eq!(
        first.labels,
        DataLabels {
            value: true,
            percent: false,
            series: true,
            category: true
        }
    );
    let second = &chart.series[1];
    assert_eq!(second.categories, first.categories);
    assert!(second.secondary);
    assert_eq!(second.name, "A");
    assert_eq!(second.trendline, None);
    assert_eq!(second.labels, DataLabels::default());
    Ok(())
}

#[test]
fn unknown_features_do_not_fall_back_to_another_series_or_external_sheet() -> Result<()> {
    let (_, sheet) = sample()?;
    let xml = fixture();
    let sheets = [(sheet, "local-table")];
    for (from, to) in [
        ("c:scatter", "c:bubble"),
        ("c:scatter", "p:scatter"),
        ("c:attached-axis=\"Y2\"", "c:attached-axis=\"Y3\""),
        ("x:href=\".\"", "x:href=\"https://example.invalid/1\""),
        (
            "x:href=\".\"",
            "x:href=\".\" xml:base=\"https://example.invalid/1\"",
        ),
        ("local-table.B2:.B4", "local-table.B2:.C4"),
        ("local-table.C1", "local-table.C1:.C2"),
        ("local-table.B2", "Sheet2.B2"),
        ("t:name=\"local-table\"", "t:name=\"Sheet2\""),
        (
            "<c:regression-curve c:style-name=\"R\"/>",
            "<c:regression-curve/><c:regression-curve/>",
        ),
        (
            "c:regression-max-degree=\"4\"",
            "c:regression-max-degree=\"7\"",
        ),
        ("c:regression-type=\"polynomial\"", "c:stacked=\"true\""),
        ("s:parent-style-name=\"S\"", "s:parent-style-name=\"S1\""),
        ("c:repeated=\"3\"", "c:repeated=\"0\""),
        ("c:repeated=\"3\"", "c:repeated=\"4\""),
        (
            "t:number-rows-repeated=\"3\"",
            "t:number-rows-repeated=\"1048576\"",
        ),
        (
            "t:number-columns-repeated=\"2\"",
            "t:number-columns-repeated=\"16384\"",
        ),
        (
            "<c:domain t:cell-range-address=\"local-table.A2:.A4\"/>",
            "",
        ),
        ("c:dimension=\"y\"", "c:dimension=\"w\""),
    ] {
        assert!(xml.contains(from));
        assert!(read_odf(&xml.replace(from, to), &sheets).is_err(), "{from}");
    }
    assert_eq!(read_odf("<x>", &sheets), Err(Error::InvalidXml));
    assert_eq!(read_odf(&xml, &[]), Err(Error::InvalidRange));
    Ok(())
}

#[test]
fn unknown_elements_and_settings_of_a_later_version_are_noted_and_the_rest_is_read() -> Result<()> {
    let (_, sheet) = sample()?;
    let xml = fixture();
    let sheets = [(sheet, "local-table")];
    let known = read_odf(&xml, &sheets)?;
    for (from, to, named) in [
        (
            "<c:plot-area>",
            "<c:plot-area><c:stock-range-line/>",
            "<c:stock-range-line/>",
        ),
        ("<c:plot-area>", "<c:footer/><c:plot-area>", "<c:footer/>"),
        (
            "<c:regression-curve c:style-name=\"R\"/>",
            "<c:regression-curve c:style-name=\"R\"><c:equation/></c:regression-curve>",
            "<c:equation/>",
        ),
    ] {
        assert!(xml.contains(from), "{from}");
        let changed = xml.replacen(from, to, 1);
        let notes = Notes::default();
        assert_eq!(read_noted(&changed, &sheets, &notes)?, known, "{named}");
        let places: Vec<_> = notes.visible().into_iter().map(|at| &changed[at]).collect();
        assert!(places.contains(&named), "{places:?}");
    }
    // The names of series in labels and polynomials came after ODF 1.2.
    let older = xml.replace("o:version=\"1.4\"", "o:version=\"1.2\"");
    assert_ne!(older, xml);
    let notes = Notes::default();
    assert_eq!(read_noted(&older, &sheets, &notes)?, known);
    assert!(!notes.visible().is_empty());
    // A series of another kind would be missing from the picture, so nothing is drawn.
    let foreign = xml.replacen(
        "<c:plot-area>",
        "<c:plot-area><e:series xmlns:e=\"urn:example\"/>",
        1,
    );
    assert_eq!(read_odf(&foreign, &sheets), Err(Error::Unsupported));
    Ok(())
}

#[test]
fn an_edit_keeps_unknown_elements_and_what_a_later_version_names() -> Result<()> {
    let strange = "<c:stock-range-line/>";
    let xml = fixture().replacen("<c:plot-area>", &format!("<c:plot-area>{strange}"), 1);
    let xml = xml.replace("o:version=\"1.4\"", "o:version=\"1.2\"");
    let (document, id) = local::open(&xml, None, &Notes::default())?;
    let start = document.snapshot()?;
    let Object::Chart(chart) = start.model().object(id)? else {
        panic!("a chart")
    };
    let mut chart = chart.clone();
    chart.title = "New".into();
    let state = document.edit(start.version(), |tx| {
        tx.replace(id, Object::Chart(chart.clone()))
    })?;
    let saved = local::write(&xml, &state, id)?;
    assert!(saved.contains(strange));
    let (again, id) = local::open(&saved, None, &Notes::default())?;
    let again = again.snapshot()?;
    assert!(matches!(again.model().object(id)?, Object::Chart(now) if now.title == "New"));
    Ok(())
}

#[test]
fn conflicting_plot_directions_and_categories_fail_before_serialization() -> Result<()> {
    let (model, sheet) = sample()?;
    let model = Document::new(model)?;
    let mut chart = Chart::new(
        String::new(),
        vec![item(sheet, ChartKind::Column), item(sheet, ChartKind::Bar)],
    );
    assert_eq!(
        named(serialize(&model, sheet, &chart, V1_4)),
        (Some(0), ChartDetail::MixedBars)
    );
    chart.series[1].kind = ChartKind::Line;
    chart.series[1].categories = None;
    assert_eq!(
        named(serialize(&model, sheet, &chart, V1_4)),
        (Some(1), ChartDetail::SeriesCategories)
    );
    chart.series[1].categories = Some(region(sheet, 1..4, 3..4));
    assert_eq!(
        named(serialize(&model, sheet, &chart, V1_4)),
        (Some(1), ChartDetail::SeriesCategories)
    );
    chart.series[1].secondary = true;
    five_rounds(&model, sheet, &chart, V1_4)?;
    Ok(())
}

fn bare(id: ObjectId, kind: ChartKind) -> Chart {
    let mut series = item(id, kind);
    series.labels = DataLabels::default();
    Chart::new("Depth".into(), vec![series.clone(), series])
}

#[test]
fn bars_with_depth_keep_their_bodies_and_the_names_of_their_rows() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    for version in VERSIONS {
        for (kind, stacking, rows, body, name) in [
            (
                ChartKind::Column,
                Stacking::None,
                false,
                BarShape::Box,
                "cuboid",
            ),
            (
                ChartKind::Column,
                Stacking::None,
                true,
                BarShape::Cylinder,
                "cylinder",
            ),
            (
                ChartKind::Column,
                Stacking::Stacked,
                false,
                BarShape::Cone,
                "cone",
            ),
            (
                ChartKind::Bar,
                Stacking::Percent,
                false,
                BarShape::Pyramid,
                "pyramid",
            ),
        ] {
            let mut chart = bare(sheet, kind);
            for series in &mut chart.series {
                series.stacking = stacking;
                series.look.solid = Some(body);
            }
            chart.look.view = Some(usual_view(rows));
            chart.look.rows_axis = rows.then(|| Axis {
                title: "Rows".into(),
                ..Axis::default()
            });
            let xml = five_rounds(&doc, sheet, &chart, version)?;
            assert!(xml.contains(r#"chart:three-dimensional="true""#));
            assert!(xml.contains(r#"chart:right-angled-axes="true""#));
            assert!(xml.contains(&format!(r#"chart:deep="{rows}""#)));
            assert_eq!(
                xml.matches(&format!(r#"chart:solid-type="{name}""#))
                    .count(),
                2
            );
            assert_eq!(xml.contains(r#"chart:dimension="z""#), rows);
            // A turned scene is not drawn, so its chart stays as it is in its file.
            let turned = xml.replace(
                r#"chart:right-angled-axes="true""#,
                r#"chart:right-angled-axes="false""#,
            );
            assert_eq!(
                read_odf(&turned, &[(sheet, SHEET)]),
                Err(Error::Unsupported)
            );
        }
    }
    Ok(())
}

#[test]
fn areas_that_hide_each_other_stand_in_the_file_from_front_to_back() -> Result<()> {
    use ChartKind::{Area, Line};
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    let both = [false; 4];
    let apart = [false, false, true, true];
    for (kinds, second, stacking, stored) in [
        ([Area; 4], both, Stacking::None, "DCBA"),
        ([Area; 4], both, Stacking::Percent, "DCBA"),
        ([Area; 4], both, Stacking::Stacked, "ABCD"),
        ([Area, Line, Area, Line], both, Stacking::None, "CBAD"),
        ([Line; 4], both, Stacking::None, "ABCD"),
        ([Area; 4], apart, Stacking::None, "BADC"),
    ] {
        let series = (0..4).map(|place| {
            let mut series = item(sheet, kinds[place]);
            let column = place as u32;
            series.name = format!("Series {place}");
            series.values = Some(region(sheet, 1..4, column..column + 1));
            series.secondary = second[place];
            series.stacking = stacking;
            series
        });
        let chart = Chart::new(String::new(), series.collect());
        let xml = five_rounds(&doc, sheet, &chart, V1_4)?;
        let order: String = xml
            .split("chart:values-cell-range-address=")
            .skip(1)
            .filter_map(|text| text.split_once(".$")?.1.chars().next())
            .collect();
        assert_eq!(order, stored, "{kinds:?} {stacking:?}");
    }
    Ok(())
}

#[test]
fn a_pie_with_depth_keeps_the_angle_of_its_first_slice() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    for rotation in [0, 45, 300] {
        let mut chart = bare(sheet, ChartKind::Pie);
        // ODF holds one series of a pie.
        chart.series.truncate(1);
        chart.look.view = Some(usual_disc(rotation));
        let xml = five_rounds(&doc, sheet, &chart, V1_4)?;
        assert!(xml.contains(r#"chart:three-dimensional="true""#));
        assert_eq!(xml.contains("chart:angle-offset"), rotation != 0);
        // The other angles have no place in the file.
        chart.look.view = chart.look.view.map(|view| eoc_model::View3d {
            elevation: 60,
            height: Some(200),
            ..view
        });
        let read = read_odf(&serialize(&doc, sheet, &chart, V1_4)?, &[(sheet, SHEET)])?;
        assert_eq!(read.look.view, Some(usual_disc(rotation)));
        assert_eq!(read.look.first_angle, 0);
    }
    Ok(())
}

#[test]
fn an_unknown_setting_is_noted_and_its_chart_is_read_without_it() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    let sheets = [(sheet, SHEET)];
    let chart = bare(sheet, ChartKind::Column);
    let xml = serialize(&doc, sheet, &chart, V1_4)?;
    let first = "<style:chart-properties ";
    assert!(xml.contains(first));
    for (setting, noted) in [
        (r#"chart:connect-bars="false" "#, false),
        (r#"chart:connect-bars="true" "#, true),
        (r#"chart:major-origin="0" "#, false),
        (r#"chart:setting-of-tomorrow="1" "#, true),
    ] {
        let changed = xml.replacen(first, &format!("{first}{setting}"), 1);
        let notes = Notes::default();
        assert_eq!(read_noted(&changed, &sheets, &notes)?, chart, "{setting}");
        assert_eq!(!notes.visible().is_empty(), noted, "{setting}");
    }
    // A part without a version is read by the newest one.
    let silent = xml.replace(r#" office:version="1.4""#, "");
    assert_ne!(silent, xml);
    assert_eq!(read_odf(&silent, &sheets)?, chart);
    Ok(())
}

#[test]
fn lights_and_a_camera_of_another_program_are_noted_as_missing() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    let mut chart = bare(sheet, ChartKind::Column);
    for series in &mut chart.series {
        series.look.solid = Some(BarShape::Box);
    }
    chart.look.view = Some(usual_view(false));
    let xml = serialize(&doc, sheet, &chart, V1_3)?;
    let sheets = [(sheet, SHEET)];
    let quiet = Notes::default();
    assert_eq!(read_noted(&xml, &sheets, &quiet)?, chart);
    assert!(quiet.visible().is_empty());
    let scene = xml.replace(
        r#"<chart:plot-area chart:style-name="P">"#,
        r#"<chart:plot-area xmlns:dr3d="urn:oasis:names:tc:opendocument:xmlns:dr3d:1.0" chart:style-name="P" dr3d:projection="parallel"><dr3d:light dr3d:direction="(0 0 1)"/>"#,
    );
    assert_ne!(scene, xml);
    let notes = Notes::default();
    assert_eq!(read_noted(&scene, &sheets, &notes)?, chart);
    assert!(!notes.visible().is_empty());
    Ok(())
}

fn bars(across: bool, sides: ErrorSides, amount: ErrorAmount) -> ErrorBars {
    ErrorBars {
        across,
        sides,
        amount,
        capped: true,
        line: None,
    }
}

#[test]
fn error_bars_of_every_kind_round_trip_as_indicators() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    let number = |value| Scalar::new(value).unwrap();
    for version in VERSIONS {
        for (kind, errors, words) in [
            (
                ChartKind::Column,
                vec![bars(
                    false,
                    ErrorSides::Both,
                    ErrorAmount::Fixed(number(2.5)),
                )],
                r#"chart:error-category="constant""#,
            ),
            (
                ChartKind::Bar,
                vec![bars(
                    false,
                    ErrorSides::Plus,
                    ErrorAmount::Percent(number(10.)),
                )],
                r#"chart:error-category="percentage""#,
            ),
            (
                ChartKind::Line,
                vec![bars(false, ErrorSides::Minus, ErrorAmount::Standard)],
                r#"chart:error-category="standard-error""#,
            ),
            (
                ChartKind::Scatter,
                vec![
                    bars(true, ErrorSides::Both, ErrorAmount::Deviations(number(1.))),
                    bars(false, ErrorSides::Both, ErrorAmount::Fixed(number(1.))),
                ],
                r#"chart:error-category="standard-deviation""#,
            ),
        ] {
            let mut chart = bare(sheet, kind);
            chart.series[0].look.errors = errors;
            let xml = five_rounds(&doc, sheet, &chart, version)?;
            assert!(xml.contains(words), "{words}");
            // Amounts in cells that the file does not name are missing, and it says so.
            let cells = xml.replace(words, r#"chart:error-category="cell-range""#);
            let notes = Notes::default();
            let mut rest = chart.clone();
            rest.series[0].look.errors.remove(0);
            assert_eq!(read_noted(&cells, &[(sheet, SHEET)], &notes)?, rest);
            assert!(!notes.visible().is_empty());
        }
    }
    Ok(())
}

#[test]
fn error_bars_keep_the_cells_of_their_amounts() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    let from = |column: u32| Some(ErrorSource::Cells(region(sheet, 1..4, column..column + 1)));
    for version in VERSIONS {
        for (sides, plus, minus) in [
            (ErrorSides::Both, from(1), from(2)),
            (ErrorSides::Plus, from(2), None),
            (ErrorSides::Minus, None, from(1)),
        ] {
            let names = [("upper", plus.is_some()), ("lower", minus.is_some())];
            let mut chart = bare(sheet, ChartKind::Column);
            let amount = ErrorAmount::Own { plus, minus };
            chart.series[0].look.errors = vec![bars(false, sides, amount)];
            let xml = five_rounds(&doc, sheet, &chart, version)?;
            for (name, shown) in names {
                assert_eq!(xml.contains(&format!("chart:error-{name}-range=")), shown);
            }
            let lost = xml.replace("-range=\"&apos;A", "-range=\"&apos;B");
            assert_ne!(lost, xml);
            let notes = Notes::default();
            chart.series[0].look.errors.clear();
            assert_eq!(read_noted(&lost, &[(sheet, SHEET)], &notes)?, chart);
            assert!(!notes.visible().is_empty());
        }
    }
    // The standard has no words for a list, and an empty side is not shown.
    let list = Some(ErrorSource::List(vec![Some(Scalar::new(2.)?)]));
    let mut chart = bare(sheet, ChartKind::Column);
    let own = |plus, minus| bars(false, ErrorSides::Both, ErrorAmount::Own { plus, minus });
    chart.series[0].look.errors = vec![own(from(1), list)];
    chart.series[1].look.errors = vec![own(from(1), None)];
    let read = read_odf(&serialize(&doc, sheet, &chart, V1_4)?, &[(sheet, SHEET)])?;
    assert!(read.series[0].look.errors.is_empty());
    let amount = ErrorAmount::Own {
        plus: from(1),
        minus: None,
    };
    assert_eq!(
        read.series[1].look.errors,
        [bars(false, ErrorSides::Plus, amount)]
    );
    Ok(())
}

#[test]
fn what_the_standard_has_no_words_for_is_left_out_and_the_rest_is_written() -> Result<()> {
    let (model, sheet) = sample()?;
    let doc = Document::new(model)?;
    let number = |value| Scalar::new(value).unwrap();
    let mut chart = bare(sheet, ChartKind::Column);
    chart.look.table = Some(DataTable::default());
    chart.series[0].look.errors = vec![ErrorBars {
        capped: false,
        ..bars(false, ErrorSides::Both, ErrorAmount::Standard)
    }];
    chart.series[1].look.errors = vec![bars(
        false,
        ErrorSides::Both,
        ErrorAmount::Deviations(number(2.)),
    )];
    let read = read_odf(&serialize(&doc, sheet, &chart, V1_4)?, &[(sheet, SHEET)])?;
    assert_eq!(read, plain(&chart, None));
    assert_eq!(read.look.table, None);
    assert!(read.series[0].look.errors[0].capped);
    assert!(read.series[1].look.errors.is_empty());
    let mut deep = bare(sheet, ChartKind::Column);
    for (series, body) in deep
        .series
        .iter_mut()
        .zip([BarShape::ConeToMax, BarShape::PyramidToMax])
    {
        series.look.solid = Some(body);
    }
    deep.look.view = Some(eoc_model::View3d {
        elevation: 40,
        depth: 300,
        ..usual_view(false)
    });
    let read = read_odf(&serialize(&doc, sheet, &deep, V1_4)?, &[(sheet, SHEET)])?;
    assert_eq!(read.look.view, Some(usual_view(false)));
    let bodies = read.series.iter().map(|series| series.look.solid);
    assert!(bodies.eq([Some(BarShape::Cone), Some(BarShape::Pyramid)]));
    Ok(())
}
