use eoc_model::{
    Axes, Axis, AxisLook, BarShape, Cell, CellAddress, CellRange, Chart, ChartKind, ChartLine,
    DataLabels, DataTable, Document, ErrorAmount, ErrorBars, ErrorSides, ErrorSource,
    LegendPosition, Model, ModelError, Object, ObjectId, Scalar, Series, Stacking, Table, TickMark,
    Trendline, View3d,
};

use super::*;
use crate::xml::parse;
use ChartKind::{Area, Bar, Column, Doughnut, Line, Pie, Scatter};
use Conformance::{Strict, Transitional};

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn fixture() -> Result<(Model, ObjectId)> {
    let mut table = Table::new(4, 3)?;
    for (row, values) in [
        ["", "7", "9"],
        ["1", "11.5", "4"],
        ["2", "", "5"],
        ["3", "16", "6"],
    ]
    .into_iter()
    .enumerate()
    {
        for (col, text) in values.into_iter().enumerate() {
            if !text.is_empty() {
                table.set(row as u32, col as u32, cell(text))?;
            }
        }
    }
    let mut model = Model::default();
    let source = model.insert(Object::Table(table))?;
    Ok((model, source))
}

fn range(table: ObjectId, first_column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column,
        row_count: 3,
        column_count: 1,
    }
}

fn series(source: ObjectId, kind: ChartKind) -> Series {
    let mut item = Series::new("7".into(), kind, range(source, 1));
    item.categories = Some(range(source, 0));
    item
}

fn axes(first: &str, second: &str) -> Axes {
    Axes {
        x: Axis {
            title: first.into(),
            hidden: true,
            reversed: false,
            ..Axis::default()
        },
        y: Axis {
            title: second.into(),
            hidden: false,
            reversed: true,
            ..Axis::default()
        },
    }
}

#[test]
fn the_table_of_values_roundtrips_with_its_borders_and_keys() -> Result<()> {
    for on in [true, false] {
        let (mut model, source) = fixture()?;
        let sheets = [(source, "1")];
        let mut chart = Chart::new("1".into(), vec![series(source, Column)]);
        chart.look.table = Some(DataTable {
            horizontal: on,
            vertical: !on,
            outline: on,
            keys: !on,
            ..DataTable::default()
        });
        let id = model.insert(Object::Chart(chart.clone()))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let xml = write_ooxml(&snapshot, id, &sheets, Transitional, None)?;
        assert_eq!(xml.matches("<c:dTable>").count(), 1);
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
    }
    Ok(())
}

#[test]
fn error_bars_roundtrip_and_may_lack_amounts_of_their_own() -> Result<()> {
    let ten = Scalar::new(10.)?;
    let bars = |across, sides, amount, capped| ErrorBars {
        across,
        sides,
        amount,
        capped,
        line: None,
    };
    for (kind, errors) in [
        (
            Column,
            vec![bars(false, ErrorSides::Both, ErrorAmount::Fixed(ten), true)],
        ),
        (
            Bar,
            vec![bars(
                false,
                ErrorSides::Plus,
                ErrorAmount::Percent(ten),
                false,
            )],
        ),
        (
            Line,
            vec![bars(false, ErrorSides::Minus, ErrorAmount::Standard, true)],
        ),
        (
            Scatter,
            vec![
                bars(true, ErrorSides::Both, ErrorAmount::Deviations(ten), true),
                bars(false, ErrorSides::Both, ErrorAmount::Fixed(ten), true),
            ],
        ),
    ] {
        let (mut model, source) = fixture()?;
        let sheets = [(source, "1")];
        let mut item = series(source, kind);
        item.look.errors = errors;
        let chart = Chart::new("1".into(), vec![item]);
        let id = model.insert(Object::Chart(chart.clone()))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let xml = write_ooxml(&snapshot, id, &sheets, Transitional, None)?;
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
        let first = xml.find("<c:errValType").ok_or(Error::InvalidXml)?;
        let end = first + xml[first..].find("/>").ok_or(Error::InvalidXml)?;
        let custom = format!(
            r#"{}<c:errValType val="cust"{}"#,
            &xml[..first],
            &xml[end..]
        );
        // Excel writes this form for a range with a blank cell.
        let mut bare = chart.clone();
        bare.series[0].look.errors[0].amount = ErrorAmount::Own {
            plus: None,
            minus: None,
        };
        assert_eq!(read_ooxml(&custom, &sheets)?, bare);
    }
    let (_, source) = fixture()?;
    let mut twice = series(source, Column);
    twice.look.errors = vec![bars(false, ErrorSides::Both, ErrorAmount::Standard, true); 2];
    let twice = Chart::new("1".into(), vec![twice]);
    assert_eq!(twice.validate(), Err(ModelError::InvalidChart));
    Ok(())
}

#[test]
fn amounts_from_cells_and_lists_roundtrip_and_follow_their_cells() -> Result<()> {
    let (mut model, source) = fixture()?;
    let sheets = [(source, "1")];
    let two = Scalar::new(2.)?;
    let own = |plus, minus| ErrorBars {
        across: false,
        sides: ErrorSides::Both,
        amount: ErrorAmount::Own { plus, minus },
        capped: true,
        line: None,
    };
    let cells = ErrorSource::Cells(range(source, 2));
    let list = ErrorSource::List(vec![Some(two), None, Some(two)]);
    let mut item = series(source, Column);
    item.look.errors = vec![own(Some(cells), Some(list))];
    let chart = Chart::new("1".into(), vec![item]);
    let id = model.insert(Object::Chart(chart.clone()))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let known = before.chart_data(id)?.series;
    for class in [Strict, Transitional] {
        let xml = write_ooxml(&before, id, &sheets, class, None)?;
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
        let plus = r#"<c:plus><c:numRef><c:f>&apos;1&apos;!$C$2:$C$4</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>4</c:v></c:pt>"#;
        let minus = r#"<c:minus><c:numLit><c:formatCode>General</c:formatCode><c:ptCount val="3"/><c:pt idx="0"><c:v>2</c:v></c:pt><c:pt idx="2"><c:v>2</c:v></c:pt></c:numLit></c:minus>"#;
        assert!(xml.contains(plus) && xml.contains(minus), "{xml}");

        // A changed amount reaches its stored point, and the list keeps the form of the file.
        let noted = xml.replace(minus, &minus.replace("General", "0.0"));
        assert_ne!(noted, xml);
        let mut data = known.clone();
        data[0].errors[0][0][0] = Some(8.);
        let target = Target {
            before: &sheets,
            sheets: &sheets,
            class,
            relation: None,
        };
        let pair = ((&chart, Some(&known[..])), (&chart, &data[..]));
        let patched = patch(&noted, pair.0, pair.1, &target)?;
        let value = |n| plus.replace("<c:v>4</c:v>", &format!("<c:v>{n}</c:v>"));
        assert_eq!(patched, noted.replace(plus, &value(8)));

        // Amounts from another workbook stay in the file and are named.
        let far = xml.replace("&apos;1&apos;!$C$2:$C$4", "[1]Far!$C$2:$C$4");
        assert_ne!(far, xml);
        let notes = Notes::default();
        let mut rest = chart.clone();
        rest.series[0].look.errors.clear();
        assert_eq!(read_bound(&far, &sheets, None, &notes)?, rest);
        assert!(!notes.visible().is_empty());
    }
    Ok(())
}

#[test]
fn bodies_their_view_and_the_names_of_their_rows_roundtrip() -> Result<()> {
    let view = View3d {
        elevation: -10,
        rotation: 340,
        height: Some(75),
        depth: 200,
        right_angled: true,
        gap_depth: Some(80),
        ..View3d::default()
    };
    for (kind, stacking, rows, shape) in [
        (Column, Stacking::None, false, BarShape::Box),
        (Column, Stacking::None, true, BarShape::Cylinder),
        (Column, Stacking::Percent, false, BarShape::ConeToMax),
        (Bar, Stacking::None, false, BarShape::Pyramid),
        (Bar, Stacking::Stacked, false, BarShape::Cone),
        (Bar, Stacking::Percent, false, BarShape::PyramidToMax),
    ] {
        let (mut model, source) = fixture()?;
        let sheets = [(source, "1")];
        let mut item = series(source, kind);
        item.stacking = stacking;
        item.look.solid = Some(shape);
        let mut chart = Chart::new("1".into(), vec![item]);
        chart.look.view = Some(View3d { rows, ..view });
        chart.look.rows_axis = rows.then(|| Axis {
            hidden: true,
            ..Axis::default()
        });
        let id = model.insert(Object::Chart(chart.clone()))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let xml = write_ooxml(&snapshot, id, &sheets, Transitional, None)?;
        let doc = parse(&xml)?;
        let count = |name| {
            let named = |n: &roxmltree::Node<'_, '_>| n.tag_name().name() == name;
            doc.descendants().filter(named).count()
        };
        assert_eq!((count("bar3DChart"), count("barChart")), (1, 0));
        // Each axis states its own identifier once, and the group names all of them.
        assert_eq!(count("axId"), if rows { 6 } else { 4 });
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
        let seen = xml.replace(r#"<c:rAngAx val="1"/>"#, r#"<c:rAngAx val="0"/>"#);
        assert_ne!(seen, xml);
        let mut free = chart.clone();
        free.look.view = free.look.view.map(|view| View3d {
            right_angled: false,
            perspective: 30,
            ..view
        });
        assert_eq!(read_ooxml(&seen, &sheets)?, free);
    }
    Ok(())
}

#[test]
fn a_pie_with_depth_roundtrips_and_a_flat_one_has_no_view() -> Result<()> {
    let (mut model, source) = fixture()?;
    let sheets = [(source, "1")];
    let mut chart = Chart::new("1".into(), vec![series(source, Pie)]);
    chart.look.view = Some(View3d {
        elevation: 45,
        rotation: 120,
        height: Some(60),
        ..View3d::default()
    });
    let id = model.insert(Object::Chart(chart.clone()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let xml = write_ooxml(&snapshot, id, &sheets, Transitional, None)?;
    assert_eq!(xml.matches("<c:pie3DChart>").count(), 1);
    assert!(!xml.contains("firstSliceAng") && !xml.contains("<c:pieChart>"));
    assert_eq!(read_ooxml(&xml, &sheets)?, chart);
    let flat = xml.replace("c:pie3DChart>", "c:pieChart>");
    assert!(read_ooxml(&flat, &sheets).is_err());
    Ok(())
}

#[test]
fn every_kind_roundtrips_in_both_namespaces_with_labels_and_legend() -> Result<()> {
    for (kind, plot) in [
        (Column, "barChart"),
        (Bar, "barChart"),
        (Line, "lineChart"),
        (Area, "areaChart"),
        (Scatter, "scatterChart"),
        (Pie, "pieChart"),
        (Doughnut, "doughnutChart"),
    ] {
        let (mut model, source) = fixture()?;
        let sheets = [(source, "1'2&3")];
        let mut item = series(source, kind);
        let circular = matches!(kind, Pie | Doughnut);
        item.labels = DataLabels {
            value: true,
            category: true,
            series: true,
            percent: circular,
        };
        item.name = "_x0041_<&>".into();
        let mut chart = Chart::new("0<&>\n1".into(), vec![item]);
        if !circular {
            chart.primary = axes("1", "2");
        }
        chart.legend = match kind {
            Column => Some(LegendPosition::Left),
            Bar => Some(LegendPosition::Top),
            Pie => Some(LegendPosition::Bottom),
            Area => None,
            _ => Some(LegendPosition::Right),
        };
        let id = model.insert(Object::Chart(chart.clone()))?;
        let snapshot = Document::new(model)?.snapshot()?;
        for class in [Strict, Transitional] {
            let xml = write_ooxml(&snapshot, id, &sheets, class, None)?;
            let doc = parse(&xml)?;
            let c = namespace(class);
            assert!(doc.root_element().has_tag_name((c, "chartSpace")));
            assert!(doc.descendants().any(|n| n.has_tag_name((c, plot))));
            assert!(
                !doc.descendants()
                    .any(|n| n.has_tag_name((c, "externalData")))
            );
            assert_eq!(read_ooxml(&xml, &sheets)?, chart);
            assert!(xml.contains("_x005F_x0041_&lt;&amp;&gt;"));
            assert!(
                doc.descendants()
                    .any(|n| n.has_tag_name((c, "f")) && n.text() == Some("'1''2&3'!$B$2:$B$4"))
            );
            if kind == Scatter {
                assert!(xml.contains("<c:xVal><c:numRef>"));
                assert!(xml.contains("<c:yVal><c:numRef>"));
                assert_eq!(xml.matches("<c:valAx>").count(), 2);
                assert!(!xml.contains("<c:catAx>"));
            } else if circular {
                assert!(!xml.contains("<c:axId"));
                assert!(xml.contains(r#"<c:showPercent val="1"/>"#));
            } else {
                let horizontal = if kind == Bar { "valAx" } else { "catAx" };
                assert!(xml.contains(&format!(r#"<c:{horizontal}><c:axId val="1"/>"#)));
            }
        }
    }
    Ok(())
}

#[test]
fn combination_preserves_interleaved_series_all_trends_and_secondary_axes() -> Result<()> {
    let (mut model, source) = fixture()?;
    let mut items = Vec::new();
    for (kind, trend) in [
        (Column, Trendline::Linear),
        (Line, Trendline::Exponential),
        (Area, Trendline::Logarithmic),
        (Column, Trendline::Power),
        (Scatter, Trendline::Polynomial(3)),
        (Line, Trendline::MovingAverage(2)),
    ] {
        let mut item = series(source, kind);
        item.name = items.len().to_string();
        item.secondary = kind == Scatter;
        item.trendline = Some(trend);
        if kind == Area {
            item.categories = None;
        }
        items.push(item);
    }
    let mut chart = Chart::new("1".into(), items);
    chart.primary = axes("1", "2");
    chart.secondary = axes("3", "4");
    let id = model.insert(Object::Chart(chart.clone()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let sheets = [(source, "Sheet1")];
    for class in [Strict, Transitional] {
        let xml = write_ooxml(&snapshot, id, &sheets, class, Some("rId1"))?;
        let doc = parse(&xml)?;
        let data = doc
            .descendants()
            .find(|n| n.has_tag_name((namespace(class), "externalData")))
            .unwrap();
        assert_eq!(data.attribute((class.rel(), "id")), Some("rId1"));
        assert_eq!(
            data.first_element_child().unwrap().attribute("val"),
            Some("0")
        );
        assert_eq!(xml.matches("<c:trendline>").count(), 6);
        assert_eq!(xml.matches("<c:barChart>").count(), 1);
        assert!(xml.contains(r#"<c:trendlineType val="poly"/><c:order val="3"/>"#));
        assert!(xml.contains(r#"<c:trendlineType val="movingAvg"/><c:period val="2"/>"#));
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
    }
    Ok(())
}

#[test]
fn changing_cells_refreshes_name_categories_and_sparse_numeric_cache_in_one_revision() -> Result<()>
{
    let (mut model, source) = fixture()?;
    let mut item = series(source, Column);
    item.name_cell = Some(CellAddress {
        table: source,
        row: 0,
        column: 1,
    });
    let chart = Chart::new(String::new(), vec![item]);
    let id = model.insert(Object::Chart(chart.clone()))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let Object::Table(mut updated) = before.model().object(source)?.clone() else {
        unreachable!()
    };
    updated.set(0, 1, cell("8"))?;
    updated.set(1, 0, cell("−1"))?;
    updated.set(3, 1, cell("24"))?;
    let after = doc.edit(before.version(), |tx| {
        tx.replace(source, Object::Table(updated))
    })?;
    let sheets = [(source, "Sheet1")];
    for (snapshot, name, category, number) in [(&before, "7", "1", "16"), (&after, "8", "−1", "24")]
    {
        let xml = write_ooxml(snapshot, id, &sheets, Strict, Some("rId1"))?;
        let tree = parse(&xml)?;
        for (tag, expected) in [
            ("tx", vec![("0", name)]),
            ("cat", vec![("0", category), ("1", "2"), ("2", "3")]),
            ("val", vec![("0", "11.5"), ("2", number)]),
        ] {
            let source = tree
                .descendants()
                .find(|n| n.has_tag_name((STRICT, tag)))
                .unwrap();
            let count = source
                .descendants()
                .find(|n| n.has_tag_name((STRICT, "ptCount")))
                .unwrap();
            assert_eq!(
                count.attribute("val"),
                Some(if tag == "tx" { "1" } else { "3" })
            );
            let points = source
                .descendants()
                .filter(|n| n.has_tag_name((STRICT, "pt")))
                .map(|n| {
                    (
                        n.attribute("idx").unwrap(),
                        n.first_element_child().unwrap().text().unwrap(),
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(points, expected);
        }
        let mut expected = chart.clone();
        expected.series[0].name = name.into();
        assert_eq!(read_ooxml(&xml, &sheets)?, expected);
    }
    Ok(())
}

#[test]
fn independent_column_part_resolves_crossed_axis_ids_and_inherited_labels() -> Result<()> {
    let (_, source) = fixture()?;
    let sheets = [(source, "Data")];
    let xml = format!(
        r#"<chartSpace xmlns="{TRANSITIONAL}"><chart><plotArea>
      <barChart><barDir val="col"/><grouping val="clustered"/>
        <ser><idx val="9"/><order val="0"/><tx><v>7</v></tx>
          <dLbls><showVal val="0"/><showSerName/></dLbls>
          <cat><strRef><f>Data!$A$2:$A$4</f></strRef></cat>
          <val><numRef><f>Data!$B$2:$B$4</f><numCache><formatCode>General</formatCode>
            <ptCount val="3"/><pt idx="2"><v>16</v></pt>
          </numCache></numRef></val>
        </ser>
        <dLbls><showVal/><showCatName val="true"/></dLbls><axId val="11"/><axId val="26"/>
      </barChart>
      <valAx><axId val="26"/><scaling/><axPos val="l"/><crossAx val="11"/></valAx>
      <catAx><axId val="11"/><scaling/><axPos val="b"/><crossAx val="26"/></catAx>
    </plotArea></chart></chartSpace>"#
    );
    let mut item = series(source, Column);
    item.labels.series = true;
    item.labels.category = true;
    item.look.color_index = Some(9);
    let mut expected = Chart::new(String::new(), vec![item]);
    expected.legend = None;
    // The meaning of the elements that are missing.
    expected.look.rounded = true;
    expected.look.title.automatic = true;
    for axis in [&mut expected.primary.x, &mut expected.primary.y] {
        axis.look.major_tick = TickMark::Cross;
        axis.look.minor_tick = TickMark::Cross;
    }
    assert_eq!(read_ooxml(&xml, &sheets)?, expected);
    Ok(())
}

#[test]
fn unsafe_references_corrupt_caches_and_uneditable_features_fail_closed() -> Result<()> {
    let (mut model, source) = fixture()?;
    let sheets = [(source, "Sheet1")];
    let mut item = series(source, Column);
    item.trendline = Some(Trendline::Linear);
    let chart = Chart::new(String::new(), vec![item]);
    let id = model.insert(Object::Chart(chart.clone()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let xml = write_ooxml(&snapshot, id, &sheets, Strict, Some("rId1"))?;
    for (from, to) in [
        ("$B$2:$B$4", "$B$2:$C$4"),
        ("$B$2:$B$4", "$B$2:$B$3"),
        ("Sheet1", "[1]Sheet1"),
        ("11.5", "NaN"),
        (r#"<c:pt idx="2"><c:v>16"#, r#"<c:pt idx="0"><c:v>16"#),
        (r#"<c:pt idx="2"><c:v>16"#, r#"<c:pt idx="3"><c:v>16"#),
        (r#"<c:crossAx val="2"/>"#, r#"<c:crossAx val="1"/>"#),
        (r#"<c:axPos val="l"/>"#, r#"<c:axPos val="t"/>"#),
        ("<c:catAx>", "<c:valAx>"),
        ("<c:scaling>", r#"<c:scaling><c:logBase val="10"/>"#),
        ("clustered", "piled"),
        ("clustered", "standard"),
        ("</c:ser>", "</c:ser><c:extLst/>"),
        ("</c:trendline>", r#"<c:intercept val="2"/></c:trendline>"#),
        (r#"<c:autoUpdate val="0"/>"#, "<c:autoUpdate/>"),
        ("r:id=", "id="),
        (Strict.rel(), Transitional.rel()),
        ("<c:ser>", r#"<c:ser xmlns:c="urn:1">"#),
    ] {
        let bad = xml.replacen(from, to, 1);
        assert_ne!(bad, xml);
        assert!(read_ooxml(&bad, &sheets).is_err(), "{from}");
    }
    assert_eq!(read_ooxml(&xml, &sheets)?, chart);
    // An option of a later version does not hide the chart.
    for (from, to) in [
        ("</c:ser>", "</c:ser><c:unknown/>"),
        ("<c:ser>", r#"<c:ser later="1">"#),
        ("<c:plotArea>", r#"<c:plotArea><u:x xmlns:u="urn:1"/>"#),
    ] {
        let later = xml.replacen(from, to, 1);
        assert_ne!(later, xml);
        assert_eq!(read_ooxml(&later, &sheets)?, chart, "{to}");
    }
    assert_eq!(
        write_ooxml(&snapshot, id, &sheets, Strict, Some("")),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn incompatible_axis_groups_and_unconfirmed_cells_produce_no_chart_part() -> Result<()> {
    let (mut model, source) = fixture()?;
    let sheets = [(source, "Sheet1")];
    let mixed = Chart::new(
        String::new(),
        vec![series(source, Bar), series(source, Line)],
    );
    let id = model.insert(Object::Chart(mixed))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    assert_eq!(
        write_ooxml(&before, id, &sheets, Strict, None),
        Err(Error::Unrepresentable)
    );
    let item = series(source, Line);
    let Object::Table(mut updated) = before.model().object(source)?.clone() else {
        unreachable!()
    };
    updated.set(1, 1, cell("=1+2"))?;
    let snapshot = doc.edit(before.version(), |tx| {
        tx.replace(id, Object::Chart(Chart::new(String::new(), vec![item])))?;
        tx.replace(source, Object::Table(updated))
    })?;
    let addr = CellAddress {
        table: source,
        row: 1,
        column: 1,
    };
    assert_eq!(
        write_ooxml(&snapshot, id, &sheets, Strict, None),
        Err(Error::Model(ModelError::UnconfirmedCell(addr)))
    );
    Ok(())
}

#[test]
fn office_display_settings_are_read_and_written_and_wrong_values_are_refused() -> Result<()> {
    for (kind, value_axis) in [(Column, "l"), (Bar, "b")] {
        let (mut model, source) = fixture()?;
        let sheets = [(source, "Sheet1")];
        let mut chart = Chart::new("AB".into(), vec![series(source, kind)]);
        chart.primary.x.title = "C".into();
        chart.look.language = Some("zh-CN".into());
        chart.look.gap_width = [Some(150), None];
        let values = if kind == Bar {
            &mut chart.primary.x
        } else {
            &mut chart.primary.y
        };
        values.look.major_grid = Some(Default::default());
        let id = model.insert(Object::Chart(chart.clone()))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let xml = write_ooxml(&snapshot, id, &sheets, Transitional, None)?;
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
        let position = format!(r#"<c:axPos val="{value_axis}"/>"#);
        let settings = format!("{position}<c:majorGridlines/>");
        assert_eq!(xml.matches(&settings).count(), 1);
        // The defaults of Office say what the plain markup says.
        let ticks = r#"<c:majorTickMark val="none"/>"#;
        let format = r#"<c:numFmt formatCode="General" sourceLinked="1"/>"#;
        let stated = xml.replace(ticks, &format!("{format}{ticks}"));
        assert_ne!(stated, xml);
        assert_eq!(read_ooxml(&stated, &sheets)?, chart);
        let values = move |chart: &mut Chart, change: fn(&mut AxisLook)| {
            change(if kind == Bar {
                &mut chart.primary.x.look
            } else {
                &mut chart.primary.y.look
            });
        };
        let line = ChartLine {
            width_emu: Some(9525),
            ..ChartLine::default()
        };
        type Change = (&'static str, &'static str, Box<dyn Fn(&mut Chart)>);
        let changes: [Change; 4] = [
            (
                "<c:majorGridlines/>",
                r#"<c:majorGridlines><c:spPr><a:ln w="9525"/></c:spPr></c:majorGridlines>"#,
                Box::new(move |chart| {
                    let axis = if kind == Bar {
                        &mut chart.primary.x
                    } else {
                        &mut chart.primary.y
                    };
                    axis.look.major_grid = Some(line.clone());
                }),
            ),
            (
                "<c:majorGridlines/>",
                "<c:majorGridlines/><c:minorGridlines/>",
                Box::new(move |chart| {
                    values(chart, |look| look.minor_grid = Some(Default::default()));
                }),
            ),
            (
                "<c:majorGridlines/>",
                "<c:majorGridlines><c:spPr/></c:majorGridlines>",
                Box::new(|_| ()),
            ),
            (
                r#"lang="zh-CN""#,
                r#"lang="zh-CN" b="1""#,
                Box::new(|chart| chart.look.title.text.bold = Some(true)),
            ),
        ];
        for (from, to, change) in changes {
            let mut expected = chart.clone();
            change(&mut expected);
            let other = stated.replacen(from, to, 1);
            assert_ne!(other, stated, "{from}");
            assert_eq!(read_ooxml(&other, &sheets)?, expected, "{to}");
        }
        for (from, to) in [
            (r#"val="nextTo""#, r#"val="above""#),
            (r#"<c:gapWidth val="150"/>"#, r#"<c:gapWidth val="501"/>"#),
            (r#"lang="zh-CN""#, r#"lang="zh-CN" b="2""#),
            (
                r#"<c:majorTickMark val="none"/>"#,
                r#"<c:majorTickMark val="up"/>"#,
            ),
            (
                "<c:majorGridlines/>",
                "<c:minorGridlines/><c:majorGridlines/>",
            ),
        ] {
            let bad = stated.replacen(from, to, 1);
            assert_ne!(bad, stated, "{from}");
            assert!(read_ooxml(&bad, &sheets).is_err(), "{to}");
        }
    }
    Ok(())
}

#[test]
fn category_levels_keep_their_groups_when_a_row_is_hidden() -> Result<()> {
    let mut table = Table::new(5, 3)?;
    for (row, [outer, inner, value]) in [
        ["North", "a", "1"],
        ["", "b", "2"],
        ["South", "a", "3"],
        ["", "b", "4"],
        ["", "c", "5"],
    ]
    .into_iter()
    .enumerate()
    {
        for (column, text) in [outer, inner, value].into_iter().enumerate() {
            if !text.is_empty() {
                table.set(row as u32, column as u32, cell(text))?;
            }
        }
    }
    table.grid_mut().rows.set_hidden(2..3, true)?;
    let mut model = Model::default();
    let source = model.insert(Object::Table(table))?;
    let area = |first_column, column_count| CellRange {
        table: source,
        first_row: 0,
        first_column,
        row_count: 5,
        column_count,
    };
    let mut item = Series::new("x".into(), Column, area(2, 1));
    item.categories = Some(area(0, 2));
    let mut chart = Chart::new(String::new(), vec![item.clone(), item]);
    chart.look.title.automatic = true;
    chart.primary.x.look.flat_levels = true;
    let id = model.insert(Object::Chart(chart.clone()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let data = snapshot.chart_data(id)?;
    let row = &data.series[0];
    // The hidden row held the label of its group. Excel 16.0.20625 then names the group before it.
    assert_eq!(row.outer_labels(4).collect::<Vec<_>>(), ["North"]);
    assert_eq!(row.shown_spans(&row.outer[0]), [(0..4, "North")]);
    let sheets = [(source, "Sheet1")];
    for class in [Strict, Transitional] {
        let xml = write_ooxml(&snapshot, id, &sheets, class, None)?;
        assert!(xml.replace("&apos;", "'").contains(
            r#"<c:cat><c:multiLvlStrRef><c:f>Sheet1!$A$1:$B$5</c:f><c:multiLvlStrCache><c:ptCount val="4"/><c:lvl><c:pt idx="0"><c:v>a</c:v></c:pt><c:pt idx="1"><c:v>b</c:v></c:pt><c:pt idx="2"><c:v>b</c:v></c:pt><c:pt idx="3"><c:v>c</c:v></c:pt></c:lvl><c:lvl><c:pt idx="0"><c:v>North</c:v></c:pt></c:lvl>"#
        ));
        // An empty title element stays automatic with several series as well.
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
    }
    Ok(())
}

#[test]
fn places_of_points_with_a_text_are_stored_as_text_and_a_missing_error_stays() -> Result<()> {
    let (mut model, source) = fixture()?;
    let sheets = [(source, "1")];
    let Object::Table(table) = model.object(source)? else {
        unreachable!()
    };
    let mut table = table.clone();
    table.set(2, 0, cell("text"))?;
    model.replace(source, Object::Table(table))?;
    let chart = Chart::new("1".into(), vec![series(source, Scatter)]);
    let id = model.insert(Object::Chart(chart.clone()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let data = snapshot.chart_data(id)?.series;
    for class in [Strict, Transitional] {
        let xml = write_ooxml(&snapshot, id, &sheets, class, None)?;
        assert_eq!(xml.matches("<c:xVal><c:strRef>").count(), 1);
        assert!(xml.contains("<c:v>text</c:v>"));
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
        // The second value is blank here, and Excel would have written an error there.
        let point = r#"<c:pt idx="2"><c:v>16</c:v></c:pt>"#;
        let stored = xml.replace(
            point,
            &format!(r#"<c:pt idx="1"><c:v>#N/A</c:v></c:pt>{point}"#),
        );
        assert_ne!(stored, xml);
        let target = Target {
            before: &sheets,
            sheets: &sheets,
            class,
            relation: None,
        };
        let mut titled = chart.clone();
        titled.title = "2".into();
        let pair = ((&chart, Some(&data[..])), (&titled, &data[..]));
        let patched = patch(&stored, pair.0, pair.1, &target)?;
        assert_eq!(patched.replace("<a:t>2</a:t>", "<a:t>1</a:t>"), stored);
    }
    Ok(())
}

#[test]
fn scattered_points_without_places_roundtrip() -> Result<()> {
    let (mut model, source) = fixture()?;
    let sheets = [(source, "1")];
    let mut item = series(source, Scatter);
    item.categories = None;
    let chart = Chart::new("1".into(), vec![item]);
    let id = model.insert(Object::Chart(chart.clone()))?;
    let snapshot = Document::new(model)?.snapshot()?;
    for class in [Strict, Transitional] {
        let xml = write_ooxml(&snapshot, id, &sheets, class, None)?;
        assert!(!xml.contains("<c:xVal>") && xml.contains("<c:yVal>"));
        assert_eq!(read_ooxml(&xml, &sheets)?, chart);
    }
    Ok(())
}
