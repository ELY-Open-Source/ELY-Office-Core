#[path = "support/plain.rs"]
mod plain;
use eoc_export::show::{Error, Mode, Options, Order, Output};
use eoc_io::{Conformance, FileFormat, OdfVersion, Package};
use eoc_model::{
    Alignment, BorderStyle, CalculatedValue, Cell, CellAddress, CellBorder, CellDirection,
    CellLayout, CellRange, CellValue, Chart, ChartKind, Document, Drawing, DrawingStyle,
    EMU_PER_LOGICAL_PX, Fill, Format, Model, ModelError, Object, ObjectId, Series, Shape, SlideId,
    SlideRect, SlideSize, Snapshot, Table, TableLayout, Trendline, VerticalAlign,
};
use eoc_render::{ImagePage, RenderError, chart};
use eoc_text::{Fonts, TextStyle};
use std::fmt::Write;

const RED: [u8; 3] = [203, 18, 47];
const BLUE: [u8; 3] = [14, 83, 216];
const GREEN: [u8; 3] = [17, 176, 83];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts
}

fn bytes(value: &str) -> String {
    let mut text = String::from("FEFF");
    for c in value.encode_utf16() {
        write!(text, "{c:04X}").unwrap();
    }
    text
}

fn pdf(output: &Output<'_>) -> String {
    let data = plain::plain(&output.pdf(&mut || false).unwrap());
    let text = String::from_utf8_lossy(&data);
    assert!(text.starts_with("%PDF-1.7"));
    assert!(text.contains("/ToUnicode") && text.contains("/ActualText"));
    assert!(!text.contains("/Subtype /Image"));
    text.into_owned()
}

fn pixel(image: &ImagePage, x: u32, y: u32) -> [u8; 4] {
    image.rgba.as_chunks::<4>().0[(image.width * y + x) as usize]
}

fn rgba([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

fn frame(x: i64, y: i64, w: u64, h: u64) -> SlideRect {
    SlideRect {
        left_emu: x * EMU_PER_LOGICAL_PX,
        top_emu: y * EMU_PER_LOGICAL_PX,
        width_emu: w * EMU_PER_LOGICAL_PX as u64,
        height_emu: h * EMU_PER_LOGICAL_PX as u64,
    }
}

fn begin(w: u64, h: u64) -> (Model, SlideId) {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    let size = frame(0, 0, w, h);
    model
        .set_slide_size(SlideSize {
            width_emu: size.width_emu,
            height_emu: size.height_emu,
        })
        .unwrap();
    (model, slide)
}

fn snap(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn data() -> Table {
    let mut table = Table::new(4, 3).unwrap();
    table
        .set_value(0, 1, CellValue::Text("ABC".into()))
        .unwrap();
    for (row, n) in [(1, 2.), (2, 6.), (3, 4.)] {
        table
            .set_value(row, 0, CellValue::Text(row.to_string()))
            .unwrap();
        table.set_value(row, 1, CellValue::Number(n)).unwrap();
    }
    table
        .set_value(3, 2, CellValue::Text("0007".into()))
        .unwrap();
    table
}

fn plot(table: ObjectId, kind: ChartKind) -> Chart {
    let range = |first_column| CellRange {
        table,
        first_row: 1,
        first_column,
        row_count: 3,
        column_count: 1,
    };
    let mut series = Series::new(String::new(), kind, range(1));
    series.name_cell = Some(CellAddress {
        table,
        row: 0,
        column: 1,
    });
    series.categories = Some(range(0));
    Chart::new("123".into(), vec![series])
}

fn grid() -> Table {
    let mut table = Table::new(2, 3).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                text: "EOC".into(),
                row_span: 2,
                column_span: 2,
                style: None,
            },
        )
        .unwrap();
    table
        .set(
            0,
            2,
            Cell {
                text: "形式".into(),
                ..Cell::default()
            },
        )
        .unwrap();
    let mut layout = TableLayout::default();
    layout.cells.insert(
        (0, 0),
        CellLayout {
            fill: Some(RED),
            vertical: VerticalAlign::Center,
            ..Default::default()
        },
    );
    layout.cells.insert(
        (1, 2),
        CellLayout {
            fill: Some(BLUE),
            ..Default::default()
        },
    );
    table.set_document_layout(layout).unwrap();
    table
}

#[test]
fn presentation_packages_reopen_with_merged_cells_chart_labels_and_no_data_table_or_notes() {
    for format in [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_3),
        FileFormat::Odp(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4Extended),
    ] {
        let (package, doc) = Package::create(format).unwrap();
        let first = doc.snapshot().unwrap();
        let page = first.model().slides()[0];
        let changed = doc
            .edit(first.version(), |tx| {
                tx.insert_slide_structure(page, frame(12, 12, 210, 120), Object::Table(grid()))?;
                let source = tx.insert(Object::Table(data()))?;
                tx.insert_slide_structure(
                    page,
                    frame(240, 12, 360, 240),
                    Object::Chart(plot(source, ChartKind::Column)),
                )?;
                tx.set_slide_notes(page, "初版往返校验文本".into())
            })
            .unwrap();
        let encoded = package.encode(&changed).unwrap();
        let (_, doc) = Package::open(&encoded).unwrap();
        let loaded = doc.snapshot().unwrap();
        let model = loaded.model();
        let page = model.slides()[0];
        let chart = *model
            .order()
            .iter()
            .find(|&&id| matches!(model.object(id), Ok(Object::Chart(_))))
            .unwrap();
        let Object::Chart(spec) = model.object(chart).unwrap() else {
            unreachable!()
        };
        let source = spec.series[0].values.unwrap().table;
        assert!(model.slide_frame(source).unwrap().is_none());
        let Object::Table(table) = model.object(source).unwrap() else {
            unreachable!()
        };
        assert_eq!(table.cell(3, 2).unwrap().text, "0007");
        assert_eq!(model.slide_notes(page).unwrap(), "初版往返校验文本");
        let mut fonts = fonts();
        let direct =
            chart::layout(&loaded, chart, &mut fonts, &TextStyle::default(), 360, 240).unwrap();
        let mut output = Output::new(&loaded, &[page], &mut fonts, &Options::default()).unwrap();
        let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
        assert_eq!(pixel(&image, 140, 122), rgba(RED));
        assert_eq!(pixel(&image, 204, 110), rgba(BLUE));
        for p in direct.points() {
            assert_eq!(
                pixel(&image, 240 + p.position.x as u32, 12 + p.position.y as u32),
                p.rgba
            );
        }
        let text = pdf(&output);
        for value in ["123", "ABC", "EOC", "形式"] {
            assert!(text.contains(&bytes(value)), "{format:?} {value}");
        }
        for private in ["0007", "初版往返校验文本"] {
            assert!(!text.contains(&bytes(private)));
        }
        assert_eq!(output.snapshot().version(), loaded.version());
    }
}

#[test]
fn all_chart_types_share_the_hit_geometry_text_and_scaled_vector_output() {
    for kind in [
        ChartKind::Column,
        ChartKind::Bar,
        ChartKind::Line,
        ChartKind::Area,
        ChartKind::Scatter,
        ChartKind::Pie,
        ChartKind::Doughnut,
    ] {
        let (mut model, page) = begin(420, 260);
        let source = model.insert(Object::Table(data())).unwrap();
        let mut spec = plot(source, kind);
        let round = matches!(kind, ChartKind::Pie | ChartKind::Doughnut);
        if !round {
            spec.primary.y.title = "EOC".into();
            spec.series[0].trendline = Some(Trendline::Linear);
        }
        let id = model
            .insert_slide_structure(page, frame(0, 0, 420, 260), Object::Chart(spec))
            .unwrap();
        let current = snap(model);
        let mut fonts = fonts();
        let layout =
            chart::layout(&current, id, &mut fonts, &TextStyle::default(), 420, 260).unwrap();
        assert_eq!(layout.data().version, current.version());
        assert_eq!(layout.points().len(), 3);
        assert!(layout.layout_bytes() > 0);
        assert!(!layout.marks().is_empty());
        let mut cancelled = 0;
        let interrupted = layout.paint_until(840, 520, || {
            cancelled += 1;
            if cancelled == 2 {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        });
        assert!(matches!(interrupted, Err(Error::Cancelled)));
        let original = layout.paint().unwrap();
        let mut output = Output::new(&current, &[page], &mut fonts, &Options::default()).unwrap();
        let actual = output.image(0, 96, [0; 4], &mut || false).unwrap();
        assert!(
            original.rgba.as_slice() == actual.rgba.as_slice(),
            "{kind:?}"
        );
        let larger = output.image(0, 192, [0; 4], &mut || false).unwrap();
        assert_eq!((larger.width, larger.height), (840, 520));
        let comparison = layout
            .paint_until(840, 520, || Ok::<_, RenderError>(()))
            .unwrap();
        assert!(
            larger.rgba.as_slice() == comparison.rgba.as_slice(),
            "{kind:?}"
        );
        let text = pdf(&output);
        assert!(text.contains(&bytes("123")));
        if round {
            assert!(text.contains(" c\n") && text.contains("h f*"));
            let c = layout.plot();
            assert_eq!(
                pixel(
                    &larger,
                    (c.left + c.right) as u32,
                    (c.top + c.bottom) as u32
                ) == [255; 4],
                kind == ChartKind::Doughnut
            );
        } else {
            assert!(text.contains("[6 3.5] 0 d"));
            assert!(text.contains(&bytes("EOC")));
        }
    }
}

fn solid(model: &mut Model, page: SlideId, rect: SlideRect, color: [u8; 3]) {
    let id = model
        .insert_on_slide(
            page,
            Drawing {
                left_emu: rect.left_emu,
                top_emu: rect.top_emu,
                width_emu: rect.width_emu,
                height_emu: rect.height_emu,
                shape: Shape::Rectangle,
            },
        )
        .unwrap();
    model
        .set_drawing_style(
            id,
            DrawingStyle {
                fill: Some(Fill::Solid(rgba(color))),
                ..DrawingStyle::default()
            },
        )
        .unwrap();
}

#[test]
fn structural_layers_stay_between_shapes_and_retain_cell_geometry_and_merged_edges() {
    let (mut model, page) = begin(660, 320);
    solid(&mut model, page, frame(0, 0, 660, 320), GREEN);
    let mut table = grid();
    for (col, w) in [(0, 40), (1, 80), (2, 120)] {
        table
            .grid_mut()
            .columns
            .set_size(col..col + 1, Some(w * EMU_PER_LOGICAL_PX as u64))
            .unwrap();
    }
    let mut layout = table.document_layout().unwrap().clone();
    let rule = CellBorder {
        width_eighth_pt: 24,
        style: BorderStyle::Single,
        color: [255; 3],
    };
    let cell = layout.cells.get_mut(&(0, 0)).unwrap();
    cell.borders[1] = Some(rule);
    cell.horizontal = Some(Alignment::Center);
    cell.format = Format {
        color_rgb: Some([255; 3]),
        ..Default::default()
    };
    let top = layout.cells.entry((0, 2)).or_default();
    top.direction = CellDirection::TopToBottom;
    top.borders[3] = Some(CellBorder {
        width_eighth_pt: 4,
        color: [0; 3],
        ..rule
    });
    table.set_document_layout(layout).unwrap();
    model
        .insert_slide_structure(page, frame(12, 12, 240, 120), Object::Table(table))
        .unwrap();
    solid(&mut model, page, frame(32, 24, 16, 12), BLUE);
    let source = model.insert(Object::Table(data())).unwrap();
    model
        .insert_slide_structure(
            page,
            frame(300, 12, 324, 240),
            Object::Chart(plot(source, ChartKind::Column)),
        )
        .unwrap();
    solid(&mut model, page, frame(304, 15, 16, 10), RED);
    let current = snap(model);
    let mut fonts = fonts();
    let mut output = Output::new(&current, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
    for (x, y, color) in [
        (7, 7, GREEN),
        (126, 122, RED),
        (134, 63, GREEN),
        (210, 117, BLUE),
        (40, 30, BLUE),
        (131, 32, [255; 3]),
        (131, 115, [255; 3]),
        (302, 14, [255; 3]),
        (310, 20, RED),
        (624, 70, GREEN),
    ] {
        assert_eq!(pixel(&image, x, y), rgba(color), "({x},{y})");
    }
    let doc = pdf(&output);
    assert!(doc.contains("0 1 -1 0"));
    let first = doc.find(&bytes("EOC")).unwrap();
    let second = doc.find(&bytes("123")).unwrap();
    assert!(first < second);
    assert!(doc[first..second].contains(" re\n"));
    assert!(doc[second..].contains(" re\n"));
    let options = Options {
        mode: Mode::Handouts {
            per_page: 2,
            order: Order::AcrossThenDown,
        },
        ..Options::default()
    };
    let mut out = Output::new(&current, &[page], &mut fonts, &options).unwrap();
    let image = out.image(0, 48, [0; 4], &mut || false).unwrap();
    for ink in [RED, BLUE, GREEN] {
        assert!(image.rgba.as_chunks::<4>().0.contains(&rgba(ink)));
    }
    let doc = pdf(&out);
    for value in ["EOC", "123", "形式"] {
        assert!(doc.contains(&bytes(value)));
    }
}

#[test]
fn a_cached_formula_cannot_enter_visible_cells_or_chart_labels_until_confirmed() {
    for chart in [false, true] {
        let (mut model, page) = begin(420, 260);
        let mut table = data();
        table
            .set_value(1, 1, CellValue::Formula("=2+2".into()))
            .unwrap();
        let bounds = frame(0, 0, 420, 260);
        let source = if chart {
            model.insert(Object::Table(table)).unwrap()
        } else {
            table.set_number_format(1, 1, Some("0.00".into())).unwrap();
            table.grid_mut().rows.set_hidden(3..4, true).unwrap();
            table
                .set_value(0, 0, CellValue::Text("形势".into()))
                .unwrap();
            let mut layout = TableLayout::default();
            layout.cells.entry((0, 0)).or_default().format.hidden = Some(true);
            table.set_document_layout(layout).unwrap();
            model
                .insert_slide_structure(page, bounds, Object::Table(table))
                .unwrap()
        };
        if chart {
            let mut spec = plot(source, ChartKind::Column);
            spec.series[0].labels.value = true;
            model
                .insert_slide_structure(page, bounds, Object::Chart(spec))
                .unwrap();
        }
        let at = CellAddress {
            table: source,
            row: 1,
            column: 1,
        };
        let range = CellRange {
            table: source,
            first_row: 1,
            first_column: 1,
            row_count: 1,
            column_count: 1,
        };
        model
            .record_formula_cache(range, Some(CalculatedValue::Number(9988.)))
            .unwrap();
        let document = Document::new(model).unwrap();
        let old = document.snapshot().unwrap();
        let mut fonts = fonts();
        let fail = Output::new(&old, &[page], &mut fonts, &Options::default())
            .err()
            .unwrap();
        assert!(matches!(fail,Error::Model(ModelError::UnconfirmedCell(c))
            |Error::Render(RenderError::Model(ModelError::UnconfirmedCell(c))) if c==at));
        let confirmed = document
            .publish_calculation(
                document.begin_calculation(old.version()).unwrap(),
                [(at, CalculatedValue::Number(4.))],
            )
            .unwrap();
        let output = Output::new(&confirmed, &[page], &mut fonts, &Options::default()).unwrap();
        let text = pdf(&output);
        assert!(text.contains(&bytes(if chart { "4" } else { "4.00" })));
        for private in ["=2+2", "9988", "0007", "形势"] {
            assert!(!text.contains(&bytes(private)));
        }
        assert_eq!(old.confirmed_result(at), None);
        assert_eq!(
            output.snapshot().confirmed_result(at),
            Some(&CalculatedValue::Number(4.))
        );
    }
}

#[test]
fn table_overflow_and_extreme_sparse_dimensions_fail_before_output() {
    for (n, limit) in [(1, false), (1_048_576, true)] {
        let (mut model, page) = begin(200, 100);
        let mut table = Table::new(n, 2).unwrap();
        table
            .set_value(0, 0, CellValue::Text("EOC".into()))
            .unwrap();
        let id = model
            .insert_slide_structure(page, frame(12, 12, 12, 3), Object::Table(table))
            .unwrap();
        let current = snap(model);
        let mut fonts = fonts();
        let err = Output::new(&current, &[page], &mut fonts, &Options::default())
            .err()
            .unwrap();
        assert_eq!(
            err,
            if limit {
                Error::Limit
            } else {
                Error::TextOverflow(id)
            }
        );
    }
}

#[test]
fn a_row_grows_with_text_of_the_usual_size_and_a_clear_fill_shows_the_ground() {
    let (mut model, page) = begin(200, 120);
    solid(&mut model, page, frame(0, 0, 200, 120), [255; 3]);
    let mut table = Table::new(1, 2).unwrap();
    table
        .set_value(0, 0, CellValue::Text("EOC".into()))
        .unwrap();
    let mut layout = TableLayout::default();
    for (column, fill, transparency) in [(0, [255, 0, 0], 0), (1, [21, 96, 130], 204)] {
        layout.cells.insert(
            (0, column),
            CellLayout {
                fill: Some(fill),
                transparency,
                ..Default::default()
            },
        );
    }
    table.set_document_layout(layout).unwrap();
    model
        .insert_slide_structure(page, frame(0, 0, 200, 10), Object::Table(table))
        .unwrap();
    let current = snap(model);
    let mut fonts = fonts();
    let mut output = Output::new(&current, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
    // A line of 18 pt with the margins of a cell needs 38 pixels, one of 12 pt only 29.
    assert_eq!(pixel(&image, 95, 34), [255, 0, 0, 255]);
    assert_eq!(pixel(&image, 95, 60), [255; 4]);
    // A fifth of accent 1 on white, as PowerPoint draws it.
    assert_eq!(pixel(&image, 150, 20), [208, 223, 230, 255]);
    assert!(pdf(&output).contains("/A51 gs"));
}

#[test]
fn the_outer_half_of_the_lines_around_a_table_lies_outside_its_frame() {
    let (mut model, page) = begin(200, 120);
    let mut table = Table::new(1, 1).unwrap();
    let mut layout = TableLayout::default();
    let rule = CellBorder {
        width_eighth_pt: 36,
        style: BorderStyle::Single,
        color: RED,
    };
    layout.cells.insert(
        (0, 0),
        CellLayout {
            borders: [Some(rule); 4],
            ..Default::default()
        },
    );
    table.set_document_layout(layout).unwrap();
    model
        .insert_slide_structure(page, frame(0, 20, 100, 60), Object::Table(table))
        .unwrap();
    let current = snap(model);
    let mut fonts = fonts();
    let mut output = Output::new(&current, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
    // Six pixels wide, three on each side. At the left the slide ends.
    for (x, y, ink) in [
        (50, 17, true),
        (50, 22, true),
        (50, 16, false),
        (50, 23, false),
        (102, 50, true),
        (103, 50, false),
        (50, 82, true),
        (50, 83, false),
        (0, 50, true),
        (3, 50, false),
    ] {
        assert_eq!(pixel(&image, x, y)[3] == 255, ink, "{x} {y}");
    }
}

#[test]
fn a_table_is_cut_off_at_the_edges_of_the_slide() {
    let (mut model, page) = begin(100, 100);
    for (place, color) in [
        (frame(-20, 60, 200, 80), RED),
        (frame(120, 0, 40, 20), BLUE),
    ] {
        let mut table = Table::new(1, 1).unwrap();
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, 0),
            CellLayout {
                fill: Some(color),
                ..Default::default()
            },
        );
        table.set_document_layout(layout).unwrap();
        model
            .insert_slide_structure(page, place, Object::Table(table))
            .unwrap();
    }
    let current = snap(model);
    let mut fonts = fonts();
    let mut output = Output::new(&current, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
    for (x, y, ink) in [
        (0, 60, true),
        (99, 99, true),
        (50, 59, false),
        (99, 10, false),
    ] {
        let color = if ink { rgba(RED) } else { [0; 4] };
        assert_eq!(pixel(&image, x, y), color, "{x} {y}");
    }
    assert!(output.pdf(&mut || false).is_ok());
}

#[test]
fn a_fill_behind_a_table_shows_where_cells_are_clear() {
    let (mut model, page) = begin(120, 120);
    let mut table = Table::new(2, 1).unwrap();
    let mut layout = TableLayout {
        ground: Some(Fill::Linear {
            angle: 5_400_000,
            stops: [
                (0, [0, 0, 0, 255]),
                (50_000, [100, 0, 0, 255]),
                (100_000, [200, 0, 0, 255]),
            ]
            .map(|(offset, rgba)| eoc_model::ColorStop { offset, rgba })
            .into(),
        }),
        ..Default::default()
    };
    layout.cells.insert(
        (1, 0),
        CellLayout {
            fill: Some([0, 0, 255]),
            transparency: 128,
            ..Default::default()
        },
    );
    table.set_document_layout(layout).unwrap();
    model
        .insert_slide_structure(page, frame(10, 10, 100, 100), Object::Table(table))
        .unwrap();
    let current = snap(model);
    let mut fonts = fonts();
    let mut output = Output::new(&current, &[page], &mut fonts, &Options::default()).unwrap();
    let image = output.image(0, 96, [0; 4], &mut || false).unwrap();
    let near = |x, y, color: [u8; 4]| {
        let found = pixel(&image, x, y);
        let close = found.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(close, "{x} {y} {found:?}");
    };
    near(50, 9, [0; 4]);
    near(50, 35, [50, 0, 0, 255]);
    near(50, 85, [75, 0, 127, 255]);
    let data = plain::plain(&output.pdf(&mut || false).unwrap());
    assert!(String::from_utf8_lossy(&data).contains("/ShadingType 2"));
}
