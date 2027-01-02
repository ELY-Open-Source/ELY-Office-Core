//! Slides with charts as Office writes them, and objects next to parts that stay opaque.
use super::*;
use eoc::export::show::{Error as ExportError, Options, Output};
use eoc::model::{
    CellRange, CellValue, Chart, ChartKind, DiagnosticKind, Drawing, DrawingStyle, Fill,
    ModelError, Object, Series, Shape, SlideRect, SlideSize, Table as Grid,
};
use eoc::text::Fonts;

const SLIDE: &str = "ppt/slides/slide1.xml";
const CHART: &str = "ppt/charts/chart1.xml";
const TITLE: &str = r#"<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:rPr lang="de-DE"/><a:t>AB</a:t></a:r></a:p></c:rich></c:tx><c:overlay val="0"/></c:title>"#;

fn frame(left_emu: i64) -> SlideRect {
    SlideRect {
        left_emu,
        top_emu: 720_000,
        width_emu: 3_600_000,
        height_emu: 1_800_000,
    }
}

fn deck() -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Pptx(Transitional))?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let page = start.model().slides()[0];
    let mut data = Grid::new(3, 2)?;
    for (row, (name, value)) in [("A", 4.), ("B", 8.), ("C", 6.)].into_iter().enumerate() {
        data.set_value(row as u32, 0, CellValue::Text(name.into()))?;
        data.set_value(row as u32, 1, CellValue::Number(value))?;
    }
    let state = document.edit(start.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 9_144_000,
            height_emu: 5_143_500,
        })?;
        let text = Drawing {
            left_emu: 360_000,
            top_emu: 3_600_000,
            width_emu: 1_800_000,
            height_emu: 720_000,
            shape: Shape::TextBox("AB".into()),
        };
        tx.insert_on_slide(page, text)?;
        let table = tx.insert(Object::Table(data))?;
        let column = |first_column| CellRange {
            table,
            first_row: 0,
            first_column,
            row_count: 3,
            column_count: 1,
        };
        let mut series = Series::new("AB".into(), ChartKind::Column, column(1));
        series.categories = Some(column(0));
        let chart = Chart::new("AB".into(), vec![series]);
        tx.insert_slide_structure(page, frame(3_600_000), Object::Chart(chart))?;
        Ok(())
    })?;
    let bytes = session.encode(&state, SaveTarget::NewFile)?;
    let own = part(&bytes, CHART)?;
    let title = &own[own.find("<c:title>").unwrap()..];
    let title = &title[..title.find("</c:title>").unwrap() + "</c:title>".len()];
    let office = own
        .replace(title, TITLE)
        .replace("<c:axId val=\"1\"/><c:axId val=\"2\"/></c:barChart>", "<c:gapWidth val=\"50\"/><c:axId val=\"1\"/><c:axId val=\"2\"/></c:barChart>")
        .replace("<c:axPos val=\"l\"/>", "<c:axPos val=\"l\"/><c:majorGridlines/><c:numFmt formatCode=\"General\" sourceLinked=\"1\"/>");
    assert_eq!(office.matches("tickLblPos").count(), 2);
    assert!(office.contains("gapWidth") && office.contains(TITLE));
    with_parts(&bytes, &[(CHART, office.as_bytes())])
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let latin: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(latin.into()).unwrap();
    fonts
}

fn text_box(snapshot: &Snapshot) -> (ObjectId, Drawing) {
    let model = snapshot.model();
    let mut found = model
        .order()
        .iter()
        .filter_map(|&id| match model.object(id) {
            Ok(Object::Drawing(d)) if matches!(d.shape, Shape::TextBox(_)) => Some((id, d.clone())),
            _ => None,
        });
    found.next().unwrap()
}

fn shifted(drawing: &Drawing) -> Drawing {
    Drawing {
        left_emu: drawing.left_emu + 360_000,
        ..drawing.clone()
    }
}

#[test]
fn an_office_chart_is_exported_edited_and_does_not_lock_the_slide() -> Result<()> {
    let bytes = deck()?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    assert_eq!(start.model().diagnostics().count(), 0);
    let mut fonts = fonts();
    let pages = start.model().slides().to_vec();
    let mut output = Output::new(&start, &pages, &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [255; 4], &mut || false).unwrap();
    let colored = image
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] != p[1])
        .count();
    assert!(colored > 5_000, "{colored}");
    assert!(output.pdf(&mut || false).unwrap().starts_with(b"%PDF-"));
    let (text, drawing) = text_box(&start);
    let moved = document.edit(start.version(), |tx| {
        tx.replace(text, Object::Drawing(shifted(&drawing)))
    })?;
    let saved = session.encode(&moved, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, CHART)?, part(&bytes, CHART)?);
    // Changing the chart rewrites its part, which keeps what Office shows differently.
    let model = moved.model();
    let chart = *model.order().last().unwrap();
    let Object::Chart(mut value) = model.object(chart)?.clone() else {
        panic!()
    };
    value.title = "BA".into();
    let renamed = document.edit(moved.version(), |tx| {
        tx.replace(chart, Object::Chart(value))
    })?;
    let saved = session.encode(&renamed, SaveTarget::NewFile)?;
    let xml = part(&saved, CHART)?;
    for kept in [
        r#"<a:rPr lang="de-DE"/><a:t>BA</a:t>"#,
        r#"<c:gapWidth val="50"/>"#,
        "<c:majorGridlines/>",
    ] {
        assert!(xml.contains(kept), "{kept}");
    }
    let mut reader = Session::default();
    let id = reader.open_bytes(&saved)?;
    let reopened = reader.document(id)?.snapshot()?;
    assert_eq!(text_box(&reopened).1, shifted(&drawing));
    Ok(())
}

#[test]
fn an_opaque_object_blocks_only_what_depends_on_it() -> Result<()> {
    let bytes = deck()?;
    let opaque = part(&bytes, CHART)?.replace("c:barChart>", "c:surface3DChart>");
    assert_eq!(opaque.matches("surface3DChart").count(), 2);
    let bytes = with_parts(&bytes, &[(CHART, opaque.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let mut fonts = fonts();
    let page = start.model().slides()[0];
    let refused = Output::new(&start, &[page], &mut fonts, &Options::default());
    assert!(matches!(refused.err(), Some(ExportError::UnsupportedSlide(p)) if p == page));
    let (text, drawing) = text_box(&start);
    let moved = document.edit(start.version(), |tx| {
        tx.replace(text, Object::Drawing(shifted(&drawing)))
    })?;
    let saved = session.encode(&moved, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, CHART)?, opaque);
    let mut reader = Session::default();
    let id = reader.open_bytes(&saved)?;
    let reopened = reader.document(id)?.snapshot()?;
    assert_eq!(text_box(&reopened).1, shifted(&drawing));
    let restricted = |result: std::result::Result<Snapshot, ModelError>| {
        matches!(
            result,
            Err(ModelError::Restricted {
                reason: DiagnosticKind::UnsupportedObject,
                ..
            })
        )
    };
    let style = DrawingStyle {
        fill: Some(Fill::Solid([1, 2, 3, 255])),
        ..DrawingStyle::default()
    };
    assert!(restricted(document.edit(moved.version(), |tx| {
        tx.set_drawing_style(text, style)
    })));
    assert!(restricted(
        document.edit(moved.version(), |tx| { tx.remove(text).map(drop) })
    ));
    // The member of a group that cannot be read has no known place on the slide.
    let slide = part(&bytes, SLIDE)?;
    let from = slide.find("<p:sp ").or(slide.find("<p:sp>")).unwrap();
    let end = "</p:graphicFrame>";
    let to = slide.find(end).unwrap() + end.len();
    let head = r#"<p:grpSp xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:nvGrpSpPr><p:cNvPr id="90" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="18000" cy="18000"/><a:chOff x="0" y="0"/><a:chExt cx="9000" cy="9000"/></a:xfrm></p:grpSpPr>"#;
    let grouped = format!(
        "{}{head}{}</p:grpSp>{}",
        &slide[..from],
        &slide[from..to],
        &slide[to..]
    );
    let bytes = with_parts(&bytes, &[(SLIDE, grouped.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let (text, drawing) = text_box(&start);
    assert!(restricted(document.edit(start.version(), |tx| {
        tx.replace(text, Object::Drawing(shifted(&drawing)))
    })));
    Ok(())
}

#[test]
fn a_pie_keeps_every_series_in_its_file() -> Result<()> {
    let bytes = deck()?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let charts = |state: &Snapshot| -> Vec<(ObjectId, Chart)> {
        let model = state.model();
        let found = model
            .order()
            .iter()
            .filter_map(|&id| match model.object(id) {
                Ok(Object::Chart(chart)) => Some((id, chart.clone())),
                _ => None,
            });
        found.collect()
    };
    let (chart, mut pie) = charts(&start).remove(0);
    pie.primary = Default::default();
    pie.look = Default::default();
    pie.series[0].kind = ChartKind::Pie;
    pie.series[0].look = Default::default();
    let mut second = pie.series[0].clone();
    second.name = "BC".into();
    pie.series.push(second);
    let state = document.edit(start.version(), |tx| tx.replace(chart, Object::Chart(pie)))?;
    let saved = session.encode(&state, SaveTarget::NewFile)?;
    let mut reader = Session::default();
    let id = reader.open_bytes(&saved)?;
    let reopened = reader.document(id)?.snapshot()?;
    let (_, pie) = charts(&reopened).remove(0);
    let names: Vec<_> = pie.series.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["AB", "BC"]);

    Ok(())
}

#[test]
fn an_automatic_title_stays_automatic_in_odp() -> Result<()> {
    for several in [false, true] {
        let mut session = Session::default();
        let id = session.open_bytes(&deck()?)?;
        let document = session.document(id)?;
        let start = document.snapshot()?;
        let chart = *start.model().order().last().unwrap();
        let Object::Chart(mut value) = start.model().object(chart)?.clone() else {
            panic!()
        };
        value.title.clear();
        value.look.title.automatic = true;
        if several {
            value.series.push(value.series[0].clone());
        }
        let state = document.edit(start.version(), |tx| {
            tx.replace(chart, Object::Chart(value))
        })?;
        let plan = session.plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_4Extended))?;
        let bytes = plan.encode_confirmed()?;
        let id = session.open_bytes(&bytes)?;
        let saved = session.document(id)?.snapshot()?;
        let model = saved.model();
        let found = model.order().iter().find_map(|&id| match model.object(id) {
            Ok(Object::Chart(chart)) => Some(chart.clone()),
            _ => None,
        });
        let found = found.expect("the chart is converted");
        assert!(found.look.title.automatic && found.title.is_empty());
    }
    Ok(())
}

/// Charts with depth, error bars and a table of values reach ODP with what its standard holds.
#[test]
fn charts_keep_in_odp_what_the_standard_holds_and_the_rest_is_named() -> Result<()> {
    use eoc::ChartDetail::{self, View};
    use eoc::ChartDetail::{BodyToMaximum, DataTable as Values, ErrorBars as Bars, OpenErrorBars};
    use eoc::model::{
        BarShape, DataTable, ErrorAmount, ErrorBars, ErrorSides, ErrorSource, Scalar, View3d,
    };
    let bars = |amount, capped| ErrorBars {
        across: false,
        sides: ErrorSides::Both,
        amount,
        capped,
        line: None,
    };
    let ten = Scalar::new(10.)?;
    let deep = |chart: &mut Chart, body| {
        chart.series[0].look.solid = Some(body);
        chart.look.view = Some(View3d {
            right_angled: true,
            elevation: 30,
            rotation: 40,
            ..View3d::default()
        });
    };
    type Change<'a> = &'a dyn Fn(&mut Chart);
    let changes: [(Change<'_>, &[ChartDetail]); 7] = [
        (&|_| {}, &[]),
        (
            &|chart| chart.series[0].look.errors = vec![bars(ErrorAmount::Percent(ten), true)],
            &[],
        ),
        (
            &|chart| {
                chart.series[0].look.errors = vec![bars(ErrorAmount::Standard, false)];
                chart.look.table = Some(DataTable::default());
            },
            &[Values, OpenErrorBars],
        ),
        (
            &|chart| chart.series[0].look.errors = vec![bars(ErrorAmount::Deviations(ten), true)],
            &[Bars],
        ),
        (
            &|chart| {
                let plus = Some(ErrorSource::List(vec![Some(ten)]));
                let own = ErrorAmount::Own { plus, minus: None };
                chart.series[0].look.errors = vec![bars(own, true)];
            },
            &[Bars],
        ),
        (&|chart| deep(chart, BarShape::Box), &[View]),
        (
            &|chart| deep(chart, BarShape::ConeToMax),
            &[View, BodyToMaximum],
        ),
    ];
    for (index, (change, lost)) in changes.into_iter().enumerate() {
        let mut session = Session::default();
        let id = session.open_bytes(&deck()?)?;
        let document = session.document(id)?;
        let start = document.snapshot()?;
        let chart = *start.model().order().last().unwrap();
        let Object::Chart(mut value) = start.model().object(chart)?.clone() else {
            panic!()
        };
        change(&mut value);
        let wanted = value.clone();
        let state = document.edit(start.version(), |tx| {
            tx.replace(chart, Object::Chart(value))
        })?;
        for version in [OdfVersion::V1_2, OdfVersion::V1_3, OdfVersion::V1_4] {
            let plan = session.plan_conversion(&state, FileFormat::Odp(version))?;
            let named: Vec<_> = plan
                .differences()
                .iter()
                .filter_map(|d| match d.subject {
                    eoc::ConversionSubject::ChartDetail { chart: own, detail } => {
                        assert_eq!(own, chart);
                        Some(detail)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(named, lost, "case {index}");
            let saved = plan.encode_confirmed()?;
            let mut reader = Session::default();
            let id = reader.open_bytes(&saved)?;
            let reopened = reader.document(id)?.snapshot()?;
            let model = reopened.model();
            let found = model.order().iter().find_map(|&id| match model.object(id) {
                Ok(Object::Chart(chart)) => Some(chart),
                _ => None,
            });
            let found = found.expect("the chart is read again");
            assert_eq!(found.look.view.is_some(), wanted.look.view.is_some());
            let amounts = |chart: &Chart| -> Vec<ErrorAmount> {
                let errors = chart.series[0].look.errors.iter();
                errors.map(|bars| bars.amount.clone()).collect()
            };
            // Without its theme a presentation would show other colors than before.
            let fill = &found.series[0].look.shape.fill;
            assert!(
                matches!(fill, Some(eoc::model::ChartFill::Solid(_))),
                "{fill:?}"
            );
            if lost.contains(&Bars) {
                assert!(amounts(found).is_empty());
            } else {
                assert_eq!(amounts(found), amounts(&wanted));
            }
        }
    }
    Ok(())
}

#[test]
fn typed_names_and_the_shown_pie_reach_odp_and_the_rest_is_a_named_loss() -> Result<()> {
    use eoc::ConversionSubject::{ChartDetail, HiddenSeries, SeriesNames};
    let disc = eoc::model::View3d {
        elevation: 30,
        rotation: 60,
        ..Default::default()
    };
    for (kind, view, kept, hidden) in [
        (ChartKind::Column, None, 2, 0),
        (ChartKind::Pie, None, 1, 1),
        (ChartKind::Pie, Some(disc), 1, 1),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(&deck()?)?;
        let document = session.document(id)?;
        let start = document.snapshot()?;
        let id = *start.model().order().last().unwrap();
        let Object::Chart(mut value) = start.model().object(id)?.clone() else {
            panic!()
        };
        if kind == ChartKind::Pie {
            value.primary = Default::default();
        }
        value.look = Default::default();
        value.look.view = view;
        value.series[0].kind = kind;
        value.series[0].look = Default::default();
        let mut second = value.series[0].clone();
        second.name = "BC".into();
        value.series.push(second);
        let state = document.edit(start.version(), |tx| tx.replace(id, Object::Chart(value)))?;
        let wanted = state.chart_data(id)?.series;
        let plan = session.plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_4Extended))?;
        let subjects = plan.differences().iter().map(|d| &d.subject);
        let lost = |subject| subjects.clone().filter(|&found| *found == subject).count();
        assert_eq!(lost(HiddenSeries(id)), hidden, "{kind:?}");
        assert_eq!(lost(SeriesNames(id)), 0);
        let angles = ChartDetail {
            chart: id,
            detail: eoc::ChartDetail::View,
        };
        assert_eq!(lost(angles), usize::from(view.is_some()));
        assert!(plan.encode().is_err());
        let bytes = plan.encode_confirmed()?;
        let mut reader = Session::default();
        let file = reader.open_bytes(&bytes)?;
        let shown = reader.document(file)?.snapshot()?;
        let id = *shown.model().order().last().unwrap();
        let data = shown.chart_data(id)?.series;
        assert_eq!(data.len(), kept, "{kind:?}");
        for (actual, expected) in data.iter().zip(&wanted) {
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.values, expected.values);
            assert_eq!(actual.categories, expected.categories);
        }
    }
    Ok(())
}

/// ODF has to name the places of points, which Excel counts when a chart names none.
#[test]
fn scattered_points_without_places_keep_their_numbers_in_odp() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&deck()?)?;
    let document = session.document(file)?;
    let start = document.snapshot()?;
    let id = *start.model().order().last().unwrap();
    let Object::Chart(mut value) = start.model().object(id)?.clone() else {
        panic!()
    };
    value.look = Default::default();
    value.primary = Default::default();
    value.series[0].kind = ChartKind::Scatter;
    value.series[0].categories = None;
    value.series[0].look = Default::default();
    let state = document.edit(start.version(), |tx| tx.replace(id, Object::Chart(value)))?;
    let wanted = state.chart_data(id)?.series.remove(0);
    let plan = session.plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_4))?;
    let bytes = plan.encode_confirmed()?;
    let mut reader = Session::default();
    let file = reader.open_bytes(&bytes)?;
    let shown = reader.document(file)?.snapshot()?;
    let id = *shown.model().order().last().unwrap();
    let data = shown.chart_data(id)?.series.remove(0);
    assert_eq!((data.name, data.values), (wanted.name, wanted.values));
    assert_eq!(
        data.category_numbers,
        Some(vec![Some(1.), Some(2.), Some(3.)])
    );
    Ok(())
}
