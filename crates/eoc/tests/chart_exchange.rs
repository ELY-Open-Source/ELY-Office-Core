use std::io::{Cursor, Read, Write};
use std::num::NonZeroU64;

use eoc::model::{
    Axes, Axis, CalculatedValue::Number, Capability, Cell, CellAddress, CellRange, CellValue,
    Chart, ChartKind, DataLabels, Document, LegendPosition, ModelError, Object, ObjectId, Series,
    SeriesData, Snapshot, Table, Trendline,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    EditTarget, FileError,
    FileFormat::Xlsx,
    Input, Layout, OdfVersion, SaveTarget, SemanticAction, SemanticId, Session, chart,
};
use roxmltree::Node;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;

const REL: &str = "rId31";
const WORKSHEET: &str = "xl/worksheets/sheet1.xml";
const TITLE: &str = "X & Y < 8";
const NAME: &str = "B < 2";
const LINE: &str = "L & 2";

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn range(table: ObjectId, first_column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column,
        row_count: 4,
        column_count: 1,
    }
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.to_owned(),
        ..Cell::default()
    }
}

fn axes(x: &str, y: &str, primary: bool) -> Axes {
    Axes {
        x: Axis {
            title: x.into(),
            hidden: false,
            reversed: primary,
            ..Axis::default()
        },
        y: Axis {
            title: y.into(),
            hidden: primary,
            reversed: !primary,
            ..Axis::default()
        },
    }
}

fn mixed(table: ObjectId) -> Chart {
    let mut bars = Series::new(String::new(), ChartKind::Column, range(table, 1));
    bars.name_cell = Some(at(table, 0, 1));
    bars.categories = Some(range(table, 0));
    bars.labels = DataLabels {
        value: true,
        category: true,
        ..DataLabels::default()
    };
    let mut line = Series::new(LINE.into(), ChartKind::Line, range(table, 2));
    line.categories = bars.categories;
    line.trendline = Some(Trendline::Linear);
    let mut scatter = Series::new(String::new(), ChartKind::Scatter, range(table, 4));
    scatter.name_cell = Some(at(table, 0, 4));
    scatter.categories = Some(range(table, 3));
    scatter.secondary = true;
    scatter.labels.value = true;
    Chart {
        title: TITLE.into(),
        series: vec![bars, line, scatter],
        primary: axes("A", "B", true),
        secondary: axes("D", "E", false),
        legend: Some(LegendPosition::Bottom),
        look: Default::default(),
    }
}

fn grid(snapshot: &Snapshot, sheet: ObjectId) -> Result<Table> {
    let Object::Table(table) = snapshot.model().object(sheet)? else {
        panic!()
    };
    Ok(table.clone())
}

fn graph(snapshot: &Snapshot, id: ObjectId) -> Result<&Chart> {
    let Object::Chart(chart) = snapshot.model().object(id)? else {
        panic!()
    };
    Ok(chart)
}

fn create(session: &mut Session<'_>, class: Conformance) -> Result<(Snapshot, ObjectId)> {
    let key = session.create(Xlsx(class))?;
    let document = session.document(key)?;
    let blank = document.snapshot()?;
    let sheet = blank.model().order()[0];
    let mut table = grid(&blank, sheet)?;
    for (row, columns) in [
        ["", NAME, "", "", "E1"],
        ["Q1", "6", "2", "0", "7"],
        ["", "", "3", "-2.5", ""],
        ["Q3", "0", "4", "", "4"],
        ["Q4", "-3", "5", "8", "-1"],
    ]
    .into_iter()
    .enumerate()
    {
        for (col, value) in columns.into_iter().enumerate() {
            if !value.is_empty() {
                table.set(row as u32, col as u32, cell(value))?;
            }
        }
    }
    let initial = document.edit(blank.version(), |tx| {
        tx.replace(sheet, Object::Table(table))?;
        tx.insert(Object::Chart(mixed(sheet)))?;
        Ok(())
    })?;
    let id = initial.model().order()[1];
    Ok((initial, id))
}

fn expected() -> Vec<SeriesData> {
    let categories = Some(vec![
        Some("Q1".into()),
        None,
        Some("Q3".into()),
        Some("Q4".into()),
    ]);
    vec![
        SeriesData {
            name: NAME.into(),
            values: vec![Some(6.), None, Some(0.), Some(-3.)],
            categories: categories.clone(),
            outer: Vec::new(),
            category_numbers: None,
            value_format: None,
            category_format: None,
            hidden: Vec::new(),
            errors: Vec::new(),
        },
        SeriesData {
            name: LINE.into(),
            values: vec![Some(2.), Some(3.), Some(4.), Some(5.)],
            categories,
            outer: Vec::new(),
            category_numbers: None,
            value_format: None,
            category_format: None,
            hidden: Vec::new(),
            errors: Vec::new(),
        },
        SeriesData {
            name: "E1".into(),
            values: vec![Some(7.), None, Some(4.), Some(-1.)],
            categories: Some(vec![
                Some("0".into()),
                Some("-2.5".into()),
                None,
                Some("8".into()),
            ]),
            outer: Vec::new(),
            category_numbers: Some(vec![Some(0.), Some(-2.5), None, Some(8.)]),
            value_format: None,
            category_format: None,
            hidden: Vec::new(),
            errors: Vec::new(),
        },
    ]
}

fn check_snapshot(
    snapshot: &Snapshot,
    id: ObjectId,
    chart: &Chart,
    series: &[SeriesData],
) -> Result<()> {
    assert_eq!(graph(snapshot, id)?, chart);
    let data = snapshot.chart_data(id)?;
    assert_eq!(data.version, snapshot.version());
    assert_eq!(data.series, series);
    Ok(())
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Node<'a, 'i> {
    let mut children = node.children().filter(|n| n.tag_name().name() == name);
    let first = children.next().unwrap();
    assert!(children.next().is_none());
    first
}

fn check_points(xml: &str, plot: &str, field: &str, points: &[(u32, &str)]) {
    let doc = roxmltree::Document::parse(xml).unwrap();
    let group = doc
        .descendants()
        .find(|n| n.tag_name().name() == plot)
        .unwrap();
    let data = child(child(group, "ser"), field);
    let cache = data
        .descendants()
        .find(|n| matches!(n.tag_name().name(), "strCache" | "numCache"))
        .unwrap();
    assert_eq!(child(cache, "ptCount").attribute("val"), Some("4"));
    let actual = cache
        .children()
        .filter(|n| n.tag_name().name() == "pt")
        .map(|point| {
            let index = point.attribute("idx").unwrap().parse::<u32>().unwrap();
            (index, child(point, "v").text().unwrap())
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, points);
}

fn verify_initial_xml(xml: &str) {
    check_points(xml, "barChart", "cat", &[(0, "Q1"), (2, "Q3"), (3, "Q4")]);
    check_points(xml, "barChart", "val", &[(0, "6"), (2, "0"), (3, "-3")]);
    check_points(
        xml,
        "scatterChart",
        "xVal",
        &[(0, "0"), (1, "-2.5"), (3, "8")],
    );
    check_points(
        xml,
        "scatterChart",
        "yVal",
        &[(0, "7"), (2, "4"), (3, "-1")],
    );
}

fn normalized(sheet: ObjectId) -> Chart {
    let mut chart = mixed(sheet);
    chart.series[0].name = NAME.into();
    chart.series[2].name = "E1".into();
    chart
}

fn move_scatter(document: &Document, id: ObjectId) -> Result<Snapshot> {
    let before = document.snapshot()?;
    let sheet = before.model().order()[0];
    let mut table = grid(&before, sheet)?;
    table.set(0, 1, cell("B2"))?;
    table.set(2, 0, cell("Q2"))?;
    for (row, value) in [(0, "F1"), (1, "9"), (2, "-7"), (4, "0")] {
        table.set(row, 5, cell(value))?;
    }
    let mut chart = graph(&before, id)?.clone();
    chart.series[2].name_cell = Some(at(sheet, 0, 5));
    chart.series[2].values = Some(range(sheet, 5));
    document
        .edit(before.version(), |tx| {
            tx.replace(sheet, Object::Table(table))?;
            tx.replace(id, Object::Chart(chart))
        })
        .map_err(FileError::from)
}

#[test]
fn embedded_combo_rebinds_edited_ranges_and_rejects_foreign_or_closed_snapshots() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let (initial, id) = create(&mut session, class)?;
        let sheet = initial.model().order()[0];
        check_snapshot(&initial, id, &mixed(sheet), &expected())?;
        let (xml, book) = session.encode_embedded_chart(&initial, id, REL)?;
        verify_initial_xml(&xml);
        let mut peer = Session::default();
        let (key, loaded) = peer.open_embedded_chart(&xml, &book, REL)?;
        assert_eq!(peer.input(key)?, Input::Document(Xlsx(class)));
        assert_eq!(
            peer.encode_embedded_chart(&initial, id, REL),
            Err(FileError::Model(ModelError::WrongDocument))
        );
        let first = peer.document(key)?.snapshot()?;
        assert_eq!(
            peer.prepare_save(&first, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
        let local = first.model().order()[0];
        assert_ne!(local, sheet);
        assert_ne!(loaded, id);
        check_snapshot(&first, loaded, &normalized(local), &expected())?;
        let current = move_scatter(peer.document(key)?, loaded)?;
        let (updated, workbook) = peer.encode_embedded_chart(&current, loaded, REL)?;
        check_points(
            &updated,
            "scatterChart",
            "yVal",
            &[(0, "9"), (1, "-7"), (3, "0")],
        );
        check_points(
            &updated,
            "lineChart",
            "cat",
            &[(0, "Q1"), (1, "Q2"), (2, "Q3"), (3, "Q4")],
        );
        let (next, chart) = session.open_embedded_chart(&updated, &workbook, REL)?;
        let final_state = session.document(next)?.snapshot()?;
        let rebound = final_state.model().order()[0];
        let mut wanted = normalized(rebound);
        wanted.series[0].name = "B2".into();
        wanted.series[2].name = "F1".into();
        wanted.series[2].name_cell = Some(at(rebound, 0, 5));
        wanted.series[2].values = Some(range(rebound, 5));
        let mut data = expected();
        data[0].name = "B2".into();
        for column in &mut data[..2] {
            column.categories.as_mut().unwrap()[1] = Some("Q2".into());
        }
        data[2].name = "F1".into();
        data[2].values = vec![Some(9.), Some(-7.), None, Some(0.)];
        check_snapshot(&final_state, chart, &wanted, &data)?;
        assert_eq!(current.chart_data(loaded)?.series, data);
        check_snapshot(&first, loaded, &normalized(local), &expected())?;
        let raw = std::str::from_utf8(session.part(next, WORKSHEET)?).unwrap();
        let tree = roxmltree::Document::parse(raw).unwrap();
        for address in ["D2", "D3", "D5", "F2", "F3", "F5"] {
            let cell = tree
                .descendants()
                .find(|n| n.attribute("r") == Some(address))
                .unwrap();
            assert_eq!(cell.attribute("t").unwrap_or("n"), "n");
            assert!(child(cell, "v").text().is_some());
        }
        peer.close(key)?;
        assert_eq!(
            peer.encode_embedded_chart(&current, loaded, REL),
            Err(FileError::Model(ModelError::WrongDocument))
        );
    }
    Ok(())
}

// Install a real formula in the generated workbook, keeping the chart part unchanged.
fn formula_book(bytes: &[u8], cached: bool) -> Result<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(bytes))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut file = source.by_index(index)?;
        if file.name()? != WORKSHEET {
            out.raw_copy_file(file)?;
            continue;
        }
        let mut xml = String::new();
        file.read_to_string(&mut xml)?;
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let b2 = doc
            .descendants()
            .find(|n| n.attribute("r") == Some("B2"))
            .unwrap();
        let value = child(b2, "v").range();
        let replacement = if cached {
            "<f>2*4</f><v>6</v>"
        } else {
            "<f>2*4</f>"
        };
        xml.replace_range(value, replacement);
        out.start_file(
            WORKSHEET,
            SimpleFileOptions::default().compression_method(file.compression()),
        )?;
        out.write_all(xml.as_bytes())?;
    }
    Ok(out.finish()?.into_inner())
}

fn verify_unconfirmed(
    session: &Session<'_>,
    snapshot: &Snapshot,
    chart: ObjectId,
    addr: CellAddress,
) {
    let error = ModelError::UnconfirmedCell(addr);
    assert_eq!(snapshot.chart_data(chart), Err(error));
    assert_eq!(
        session.encode_embedded_chart(snapshot, chart, REL),
        Err(FileError::Model(error))
    );
}

fn confirm(document: &Document, snapshot: &Snapshot, addr: CellAddress) -> Result<Snapshot> {
    let round = document.begin_calculation(snapshot.version())?;
    Ok(document.publish_calculation(round, [(addr, Number(8.))])?)
}

fn check_embedded_source(
    session: &Session<'_>,
    snapshot: &Snapshot,
    formula: CellAddress,
    expected: Option<eoc::CellValue>,
) -> Result<()> {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(5_334_000).unwrap(),
        content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
    };
    let mut view = session.attach_view(snapshot.version().document, layout)?;
    let viewport = eoc::render::Viewport::new(320, 240, 1., 1.).unwrap();
    let frame = session.frame(&mut view, viewport, &[]).unwrap();
    let tree = session.semantics(&view, &frame, &[]).unwrap();
    assert_eq!(tree.frame.version, snapshot.version());
    let cell = tree
        .nodes
        .iter()
        .find(|node| node.id == SemanticId::Target(EditTarget::Cell(formula)))
        .unwrap();
    assert_eq!(cell.value, expected);
    assert!(!cell.actions.contains(&SemanticAction::ReplaceText));
    Ok(())
}

#[test]
fn embedded_formula_requires_confirmation_even_with_a_cached_value_or_prior_result() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let (initial, id) = create(&mut session, class)?;
        let (xml, book) = session.encode_embedded_chart(&initial, id, REL)?;
        for cached in [false, true] {
            let source = formula_book(&book, cached)?;
            let (key, chart) = session.open_embedded_chart(&xml, &source, REL)?;
            let document = session.document(key)?;
            let before = document.snapshot()?;
            let sheet = before.model().order()[0];
            let formula = at(sheet, 1, 1);
            assert_eq!(grid(&before, sheet)?.formula(1, 1), Some("=2*4"));
            assert_eq!(
                before.model().cell_capability(formula)?,
                Capability::Preserve
            );
            assert_eq!(
                before.model().cell_capability(at(sheet, 1, 0))?,
                Capability::Editable
            );
            assert_eq!(
                before.model().formula_cache(formula),
                cached.then_some(&Number(6.))
            );
            verify_unconfirmed(&session, &before, chart, formula);
            check_embedded_source(
                &session,
                &before,
                formula,
                cached.then_some(eoc::CellValue::Cached(Number(6.))),
            )?;
            let calculated = confirm(document, &before, formula)?;
            assert_eq!(calculated.confirmed_result(formula), Some(&Number(8.)));
            check_embedded_source(
                &session,
                &calculated,
                formula,
                Some(eoc::CellValue::Calculated(Number(8.))),
            )?;
            let mut data = expected();
            data[0].values[0] = Some(8.);
            check_snapshot(&calculated, chart, &normalized(sheet), &data)?;
            let mut direct = grid(&calculated, sheet)?;
            direct.set(1, 1, cell("10"))?;
            let denied = document.edit(calculated.version(), |tx| {
                tx.replace(sheet, Object::Table(direct))
            });
            assert!(matches!(
                denied,
                Err(ModelError::Restricted {
                    reason: eoc::model::DiagnosticKind::UnsupportedObject,
                    ..
                })
            ));
            let mut rewritten = grid(&calculated, sheet)?;
            let same_display = rewritten.cell(1, 1).unwrap().clone();
            rewritten.set_typed(1, 1, same_display, CellValue::Formula("=2*5".into()))?;
            for denied in [
                document.edit(calculated.version(), |tx| {
                    tx.replace(sheet, Object::Table(rewritten))
                }),
                document.edit(calculated.version(), |tx| {
                    tx.replace_utf8(EditTarget::Cell(formula), &[(0..0, "7")])
                }),
            ] {
                assert!(matches!(
                    denied,
                    Err(ModelError::Restricted {
                        reason: eoc::model::DiagnosticKind::UnsupportedObject,
                        ..
                    })
                ));
            }
            let unchanged = document.snapshot()?;
            assert_eq!(unchanged.version(), calculated.version());
            assert_eq!(grid(&unchanged, sheet)?.formula(1, 1), Some("=2*4"));
            assert_eq!(unchanged.confirmed_result(formula), Some(&Number(8.)));
            let mut table = grid(&calculated, sheet)?;
            table.set(1, 0, cell("Q0"))?;
            let edited = document.edit(calculated.version(), |tx| {
                tx.replace(sheet, Object::Table(table))
            })?;
            assert_eq!(edited.result(formula), Some(&Number(8.)));
            assert_eq!(edited.confirmed_result(formula), None);
            verify_unconfirmed(&session, &edited, chart, formula);
            check_embedded_source(
                &session,
                &edited,
                formula,
                cached.then_some(eoc::CellValue::Cached(Number(6.))),
            )?;
            let current = confirm(document, &edited, formula)?;
            let (updated, workbook) = session.encode_embedded_chart(&current, chart, REL)?;
            check_points(
                &updated,
                "barChart",
                "val",
                &[(0, "8"), (2, "0"), (3, "-3")],
            );
            check_points(
                &updated,
                "lineChart",
                "cat",
                &[(0, "Q0"), (2, "Q3"), (3, "Q4")],
            );
            let (next, rebound) = session.open_embedded_chart(&updated, &workbook, REL)?;
            let raw = std::str::from_utf8(session.part(next, WORKSHEET)?).unwrap();
            let tree = roxmltree::Document::parse(raw).unwrap();
            let b2 = tree
                .descendants()
                .find(|n| n.attribute("r") == Some("B2"))
                .unwrap();
            assert_eq!(child(b2, "f").text(), Some("2*4"));
            assert_eq!(child(b2, "v").text(), Some("8"));
            let reopened = session.document(next)?;
            let fresh = reopened.snapshot()?;
            let target = at(fresh.model().order()[0], 1, 1);
            assert_eq!(fresh.model().cell_capability(target)?, Capability::Preserve);
            assert_eq!(fresh.model().formula_cache(target), Some(&Number(8.)));
            assert_eq!(fresh.result(target), None);
            verify_unconfirmed(&session, &fresh, rebound, target);
            check_embedded_source(
                &session,
                &fresh,
                target,
                Some(eoc::CellValue::Cached(Number(8.))),
            )?;
            let ready = confirm(reopened, &fresh, target)?;
            assert_eq!(
                ready.chart_data(rebound)?.series,
                current.chart_data(chart)?.series
            );
            assert_eq!(ready.calculated_cells().count(), 0);
        }
    }
    Ok(())
}

fn install(document: &Document, base: &Snapshot, id: ObjectId, chart: Chart) -> Result<Snapshot> {
    Ok(document.edit(base.version(), |tx| tx.replace(id, Object::Chart(chart)))?)
}

#[test]
fn only_referenced_formulas_are_protected_in_an_embedded_workbook() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let (mut state, id) = create(&mut session, class)?;
        let sheet = state.model().order()[0];
        let (_, book) = session.encode_embedded_chart(&state, id, REL)?;
        let source = formula_book(&book, true)?;
        let standalone = session.open_bytes(&source)?;
        let plain = session.document(standalone)?.snapshot()?;
        let formula = at(plain.model().order()[0], 1, 1);
        assert_eq!(
            plain.model().cell_capability(formula)?,
            Capability::Editable
        );
        for (name, categories) in [(true, false), (false, true), (false, false)] {
            let mut series = Series::new(String::new(), ChartKind::Column, range(sheet, 2));
            series.name_cell = name.then_some(at(sheet, 1, 1));
            series.categories = categories.then_some(range(sheet, 1));
            let item = Chart::new(TITLE.into(), vec![series]);
            state = install(
                session.document(state.version().document)?,
                &state,
                id,
                item,
            )?;
            let (xml, _) = session.encode_embedded_chart(&state, id, REL)?;
            let (key, chart) = session.open_embedded_chart(&xml, &source, REL)?;
            let doc = session.document(key)?;
            let loaded = doc.snapshot()?;
            let sheet = loaded.model().order()[0];
            let formula = at(sheet, 1, 1);
            if name || categories {
                assert_eq!(
                    loaded.model().cell_capability(formula)?,
                    Capability::Preserve
                );
                verify_unconfirmed(&session, &loaded, chart, formula);
                let ready = confirm(doc, &loaded, formula)?;
                let data = ready.chart_data(chart)?;
                if name {
                    assert_eq!(data.series[0].name, "8");
                } else {
                    assert_eq!(
                        data.series[0].categories.as_ref().unwrap()[0].as_deref(),
                        Some("8")
                    );
                }
            } else {
                assert_eq!(
                    loaded.model().cell_capability(formula)?,
                    Capability::Editable
                );
                let mut table = grid(&loaded, sheet)?;
                table.set_value(1, 1, CellValue::Formula("=2*5".into()))?;
                let edited = doc.edit(loaded.version(), |tx| {
                    tx.replace(sheet, Object::Table(table))
                })?;
                assert_eq!(grid(&edited, sheet)?.formula(1, 1), Some("=2*5"));
                assert_eq!(edited.model().formula_cache(formula), None);
                assert_eq!(
                    loaded.chart_data(chart)?.series,
                    edited.chart_data(chart)?.series
                );
                let (updated, data) = session.encode_embedded_chart(&edited, chart, REL)?;
                let (next, _) = session.open_embedded_chart(&updated, &data, REL)?;
                let reopened = session.document(next)?.snapshot()?;
                let source = reopened.model().order()[0];
                assert_eq!(grid(&reopened, source)?.formula(1, 1), Some("=2*5"));
                assert_eq!(reopened.model().formula_cache(at(source, 1, 1)), None);
            }
        }
    }
    Ok(())
}

#[test]
fn chart_sources_use_typed_numbers_and_confirm_uncached_formulas() -> Result<()> {
    let mut session = Session::default();
    let (initial, chart) = create(&mut session, Strict)?;
    let doc = session.document(initial.version().document)?;
    let sheet = initial.model().order()[0];
    let formula = at(sheet, 1, 1);
    let mut table = grid(&initial, sheet)?;
    table.set_typed(1, 0, cell("6.00"), CellValue::Number(6.))?;
    table.set_typed(1, 1, cell("6"), CellValue::Formula("=2*4".into()))?;
    table.set_typed(1, 2, cell("2,50"), CellValue::Number(2.5))?;
    table.set_typed(1, 3, cell("1,25"), CellValue::Number(1.25))?;
    let updated = doc.edit(initial.version(), |tx| {
        tx.replace(sheet, Object::Table(table))
    })?;
    assert_eq!(updated.model().formula_cache(formula), None);
    assert_eq!(
        updated.chart_data(chart),
        Err(ModelError::UnconfirmedCell(formula))
    );
    let ready = confirm(doc, &updated, formula)?;
    let data = ready.chart_data(chart)?;
    assert_eq!(data.series[0].values[0], Some(8.));
    assert_eq!(
        data.series[0].categories.as_ref().unwrap()[0].as_deref(),
        Some("6.00")
    );
    assert_eq!(data.series[1].values[0], Some(2.5));
    assert_eq!(
        data.series[2].categories.as_ref().unwrap()[0].as_deref(),
        Some("1.25")
    );
    let mut table = grid(&ready, sheet)?;
    table.set_typed(1, 1, cell("6"), CellValue::Formula("=2*5".into()))?;
    let changed = doc.edit(ready.version(), |tx| {
        tx.replace(sheet, Object::Table(table))
    })?;
    assert_eq!(changed.result(formula), None);
    assert_eq!(
        changed.chart_data(chart),
        Err(ModelError::UnconfirmedCell(formula))
    );
    assert_eq!(ready.chart_data(chart)?, data);
    Ok(())
}

fn verify_odf_data(xml: &str) {
    const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
    const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
    const CHART: &str = "urn:oasis:names:tc:opendocument:xmlns:chart:1.0";
    let tree = roxmltree::Document::parse(xml).unwrap();
    let domain = tree
        .descendants()
        .find(|n| n.has_tag_name((CHART, "domain")))
        .unwrap();
    assert_eq!(
        domain.attribute((TABLE, "cell-range-address")),
        Some("$'Q''2.3 & 4'.$D$2:.$D$5")
    );
    let rows = tree
        .descendants()
        .find(|n| n.has_tag_name((TABLE, "table-rows")))
        .unwrap();
    let expected = [
        ["Q1", "0", "6", "2", "7"],
        ["", "-2.5", "", "3", ""],
        ["Q3", "", "0", "4", "4"],
        ["Q4", "8", "-3", "5", "-1"],
    ];
    let mut data = rows.children().filter(Node::is_element);
    for values in expected {
        let row = data.next().unwrap();
        let mut cells = row.children().filter(Node::is_element);
        for (index, value) in values.into_iter().enumerate() {
            let cell = cells.next().unwrap();
            let kind = cell.attribute((OFFICE, "value-type"));
            if value.is_empty() {
                assert!(kind.is_none());
                assert!(!cell.has_attribute((OFFICE, "value")));
            } else if index == 0 {
                assert_eq!(kind, Some("string"));
                assert_eq!(child(cell, "p").text(), Some(value));
            } else {
                assert_eq!(kind, Some("float"));
                assert_eq!(cell.attribute((OFFICE, "value")), Some(value));
            }
        }
        assert!(cells.next().is_none());
    }
    assert!(data.next().is_none());
}

#[test]
fn standalone_parts_exchange_across_both_ooxml_namespaces_and_odf_versions() -> Result<()> {
    for (source, target) in [(Strict, Transitional), (Transitional, Strict)] {
        let mut session = Session::default();
        let (mut state, id) = create(&mut session, source)?;
        let document = session.document(state.version().document)?;
        let sheet = state.model().order()[0];
        let sheets = [(sheet, "Q'2.3 & 4")];
        let expected = expected();
        let wanted = normalized(sheet);
        let part = chart::write_ooxml(&state, id, &sheets, source, None)?;
        let imported = chart::read_ooxml(&part, &sheets)?;
        assert_eq!(imported, wanted);
        state = install(document, &state, id, imported)?;
        check_snapshot(&state, id, &wanted, &expected)?;
        for version in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let odf = chart::write_odf(&state, id, &sheets, version)?;
            verify_odf_data(&odf);
            let imported = chart::read_odf(&odf, &sheets)?;
            assert_eq!(imported, wanted);
            state = install(document, &state, id, imported)?;
            check_snapshot(&state, id, &wanted, &expected)?;
            let xml = chart::write_ooxml(&state, id, &sheets, target, None)?;
            verify_initial_xml(&xml);
            assert!(!xml.contains("externalData"));
            let parsed = roxmltree::Document::parse(&xml).unwrap();
            let original = roxmltree::Document::parse(&part).unwrap();
            assert_ne!(
                parsed.root_element().tag_name().namespace(),
                original.root_element().tag_name().namespace()
            );
            let imported = chart::read_ooxml(&xml, &sheets)?;
            assert_eq!(imported, wanted);
            state = install(document, &state, id, imported)?;
            check_snapshot(&state, id, &wanted, &expected)?;
            assert_eq!(chart::write_ooxml(&state, id, &sheets, source, None)?, part);
        }
    }
    Ok(())
}
