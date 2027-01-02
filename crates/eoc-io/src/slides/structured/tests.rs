mod diagram;

use super::*;
use crate::{FileFormat, Package, opc, sheet, xml::parse};
use eoc_model::{
    Cell, CellLayout, CellValue, Chart, ChartKind, Series, Table, TableLayout, VerticalAlign,
};

const PATH: &str = "ppt/slides/slide1.xml";
const BOUNDS: SlideRect = SlideRect {
    left_emu: -635,
    top_emu: 635,
    width_emu: 1_000_001,
    height_emu: 480_001,
};
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

#[test]
fn merged_table_structure_and_private_neighbors_survive_a_local_text_edit() -> Result<()> {
    for class in CLASSES {
        let (package, document) = Package::create(FileFormat::Pptx(class))?;
        let start = document.snapshot()?;
        let mut table = Table::new(2, 3)?;
        table.set(
            0,
            0,
            Cell {
                text: "ABC\n123".into(),
                row_span: 2,
                column_span: 2,
                style: None,
            },
        )?;
        table.set(
            0,
            2,
            Cell {
                text: "321".into(),
                ..Cell::default()
            },
        )?;
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, 0),
            CellLayout {
                fill: Some([17, 34, 51]),
                vertical: VerticalAlign::Center,
                ..CellLayout::default()
            },
        );
        table.set_document_layout(layout)?;
        let next = document.edit(start.version(), |tx| {
            tx.insert_slide_structure(start.model().slides()[0], BOUNDS, Object::Table(table))?;
            Ok(())
        })?;
        let mut parts = Parts::read(&package.encode(&next)?)?;
        let original = parts.text(PATH)?;
        assert!(original.contains(r#"rowSpan="2" gridSpan="2""#));
        assert!(original.contains(r#"vMerge="1" hMerge="1""#));
        let extra = r#"<a:rPr xmlns:z="urn:1" z:i="2" b="1"/>"#;
        let body = original.replace("<a:t>321</a:t>", &format!("{extra}<a:t>321</a:t>"));
        parts.set(PATH, body)?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let current = document.snapshot()?;
        let id = current.model().order()[0];
        assert_eq!(current.model().slide_frame(id)?, Some(BOUNDS));
        let Object::Table(mut table) = current.model().object(id)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        let cell = table.cell(0, 0).ok_or(Error::InvalidPackage)?;
        assert_eq!(
            (cell.row_span, cell.column_span, cell.text.as_str()),
            (2, 2, "ABC\n123")
        );
        assert_eq!(table.grid().and_then(|g| g.columns.size(0)), Some(333_334));
        assert_eq!(table.grid().and_then(|g| g.rows.size(1)), Some(240_000));
        assert_eq!(
            table.document_layout().ok_or(Error::InvalidPackage)?.cells[&(0, 0)].fill,
            Some([17, 34, 51])
        );
        table.set(
            0,
            2,
            Cell {
                text: "<&>".into(),
                ..Cell::default()
            },
        )?;
        let frame = SlideRect {
            left_emu: 777,
            ..BOUNDS
        };
        let changed = document.edit(current.version(), |tx| {
            tx.set_slide_frame(id, frame)?;
            tx.replace(id, Object::Table(table.clone()))
        })?;
        let bytes = package.encode(&changed)?;
        let verified = Parts::read(&bytes)?;
        assert!(verified.text(PATH)?.contains(extra));
        let state = Package::open(&bytes)?.1.snapshot()?;
        let new = state.model().order()[0];
        assert_eq!(state.model().object(new)?, &Object::Table(table));
        assert_eq!(state.model().slide_frame(new)?, Some(frame));
    }
    Ok(())
}

fn with_chart(class: Conformance) -> Result<Vec<u8>> {
    let (package, document) = Package::create(FileFormat::Pptx(class))?;
    let start = document.snapshot()?;
    let mut table = Table::new(2, 2)?;
    for (row, value) in [12.5, 24.5].into_iter().enumerate() {
        table.set_value(row as u32, 0, CellValue::Text(row.to_string()))?;
        table.set_value(row as u32, 1, CellValue::Number(value))?;
    }
    let state = document.edit(start.version(), |tx| {
        let source = tx.insert(Object::Table(table))?;
        let mut values = Series::new(
            "ABC".into(),
            ChartKind::Column,
            sheet::region(source, 0..2, 1..2),
        );
        values.categories = Some(sheet::region(source, 0..2, 0..1));
        let chart = Chart::new("123".into(), vec![values]);
        tx.insert_slide_structure(start.model().slides()[0], BOUNDS, Object::Chart(chart))?;
        Ok(())
    })?;
    package.encode(&state).inspect_err(|code| {
        eprintln!("stage=presentation_chart_create class={class:?} code={code:?}")
    })
}

fn chart_parts(parts: &Parts, slide: &str) -> Result<(String, String)> {
    let book = Opc::open(parts)?;
    let path = book
        .single_related(slide, "chart")?
        .ok_or(Error::InvalidPackage)?;
    let (workbook, _) = chart::workbook(&book, &path)?;
    Ok((path, workbook))
}

#[test]
fn embedded_chart_rebuilds_the_cache_from_edited_workbook_and_reopens() -> Result<()> {
    for class in CLASSES {
        let bytes = with_chart(class)?;
        let initial = Parts::read(&bytes)?;
        let (path, source) = chart_parts(&initial, PATH)?;
        assert!(initial.text(&path)?.contains("<c:v>12.5</c:v>"));
        let (package, document) = Package::open(&bytes)?;
        let state = document.snapshot()?;
        let &[table, id] = state.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(state.model().slide_frame(table)?, None);
        assert_eq!(state.model().slide_frame(id)?, Some(BOUNDS));
        let Object::Table(mut data) = state.model().object(table)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        data.set_value(0, 1, CellValue::Number(40.75))?;
        let changed =
            document.edit(state.version(), |tx| tx.replace(table, Object::Table(data)))?;
        let saved = package.encode(&changed).inspect_err(|code| {
            eprintln!("stage=presentation_chart_values class={class:?} code={code:?}")
        })?;
        let out = Parts::read(&saved)?;
        assert_eq!(out.text(PATH)?, initial.text(PATH)?);
        assert_ne!(out.bytes(&source)?, initial.bytes(&source)?);
        assert!(out.text(&path)?.contains("<c:v>40.75</c:v>"));
        let (updated, next) = Package::open(&saved)?;
        let checked = next.snapshot()?;
        let Object::Chart(chart) = checked.model().object(checked.model().order()[1])? else {
            return Err(Error::InvalidPackage);
        };
        let Object::Table(data) = checked
            .model()
            .object(chart.series[0].values.unwrap().table)?
        else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(data.value(0, 1), CellValue::Number(40.75));
        let mut renamed = chart.clone();
        renamed.title = "ABC".into();
        let key = checked.model().order()[1];
        let edited = next.edit(checked.version(), |tx| {
            tx.replace(key, Object::Chart(renamed))
        })?;
        let saved = updated.encode(&edited).inspect_err(|code| {
            eprintln!("stage=presentation_chart_title class={class:?} code={code:?}")
        })?;
        let observed = Package::open(&saved)?.1.snapshot()?;
        assert!(
            matches!(observed.model().object(observed.model().order()[1])?,Object::Chart(value) if value.title=="ABC")
        );
        let reverted = document.undo(changed.version())?;
        assert_eq!(
            Parts::read(&package.encode(&reverted)?)?.bytes(&source)?,
            initial.bytes(&source)?
        );
    }
    Ok(())
}

#[test]
fn unknown_graphic_data_is_not_imported_as_a_table_or_an_image() -> Result<()> {
    for class in CLASSES {
        let mut parts = opc::blank(crate::DocumentApp::Show, class)?;
        let a = class.drawing();
        let extra = format!(
            r#"<p:graphicFrame xmlns:a="{a}"><p:nvGraphicFramePr><p:cNvPr id="7" name="7"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><a:graphic><a:graphicData uri="urn:1"><x:p xmlns:x="urn:1"/></a:graphicData></a:graphic></p:graphicFrame>"#
        );
        let mut initial = Model::default();
        let page = initial.begin_slide()?;
        let id = initial.insert_slide_structure(page, BOUNDS, Object::Table(Table::new(1, 1)?))?;
        let source = parts.clone();
        let neighbor = create(&Opc::open(&source)?, PATH, &initial, id, 8, &mut parts)?;
        parts.set(
            PATH,
            parts
                .text(PATH)?
                .replace("</p:spTree>", &format!("{extra}{neighbor}</p:spTree>")),
        )?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let state = document.snapshot()?;
        let &[id] = state.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let Object::Table(mut table) = state.model().object(id)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        table.set(
            0,
            0,
            Cell {
                text: "ABC".into(),
                ..Cell::default()
            },
        )?;
        let changed = document.edit(state.version(), |tx| tx.replace(id, Object::Table(table)))?;
        let output = Parts::read(&package.encode(&changed)?)?;
        assert!(output.text(PATH)?.contains(&extra));
        assert!(output.text(PATH)?.contains("<a:t>ABC</a:t>"));
    }
    Ok(())
}

#[test]
fn invalid_merge_or_nonempty_covered_cell_is_never_silently_dropped() -> Result<()> {
    let a = Conformance::Strict.drawing();
    let mut table = Table::new(1, 2)?;
    table.set(
        0,
        0,
        Cell {
            text: "ABC".into(),
            column_span: 2,
            ..Cell::default()
        },
    )?;
    let xml = tables::create(&table, BOUNDS, Conformance::Strict)?;
    for bad in [
        xml.replace("hMerge=\"1\"", "hMerge=\"0\""),
        xml.replace("<a:p/>", "<a:p><a:r><a:t>2</a:t></a:r></a:p>"),
        xml.replace("gridSpan=\"2\"", "gridSpan=\"3\""),
    ] {
        let mut remaining = crate::MAX_EXPANDED_BYTES;
        assert!(matches!(
            tables::read(parse(&bad)?.root_element(), a, &mut remaining),
            Err(Error::Unsupported | Error::InvalidXml)
        ));
    }
    Ok(())
}

#[test]
fn duplicate_slide_relinks_the_chart_without_changing_its_original_or_auxiliary_parts() -> Result<()>
{
    for class in CLASSES {
        let mut parts = Parts::read(&with_chart(class)?)?;
        let (chart_path, book_path) = chart_parts(&parts, PATH)?;
        let rels = opc::relationship::path(&chart_path);
        let attachment = r#"<Relationship Id="aux" Type="urn:1" Target="../media/opaque.bin"/>"#;
        parts.set(
            &rels,
            parts
                .text(&rels)?
                .replace("</Relationships>", &format!("{attachment}</Relationships>")),
        )?;
        parts.set(
            opc::TYPES,
            parts.text(opc::TYPES)?.replace(
                "</Types>",
                &format!(
                    "{}</Types>",
                    opc::override_xml("ppt/media/opaque.bin", "application/octet-stream")?
                ),
            ),
        )?;
        parts.add_bytes("ppt/media/opaque.bin", vec![1, 2, 3])?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let start = document.snapshot()?;
        let page = start.model().slides()[0];
        let copied = document.edit(start.version(), |tx| tx.duplicate_slide(page).map(|_| ()))?;
        let &[_, _, source, _] = copied.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let Object::Table(mut table) = copied.model().object(source)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        table.set_value(0, 1, CellValue::Number(88.5))?;
        let state = document.edit(copied.version(), |tx| {
            tx.replace(source, Object::Table(table))
        })?;
        let bytes = package.encode(&state)?;
        let output = Parts::read(&bytes)?;
        let paths = crate::slides::paths(&Opc::open(&output)?)?;
        let (duplicate, secondary) = chart_parts(&output, &paths[1])?;
        assert_ne!(duplicate, chart_path);
        assert_ne!(secondary, book_path);
        for path in [&chart_path, &book_path, &rels] {
            assert_eq!(output.bytes(path)?, parts.bytes(path)?);
        }
        assert!(output.text(&duplicate)?.contains("<c:v>88.5</c:v>"));
        assert!(
            output
                .text(&opc::relationship::path(&duplicate))?
                .contains(attachment)
        );
        assert_eq!(output.bytes("ppt/media/opaque.bin")?, [1, 2, 3]);
        let snapshot = Package::open(&bytes)?.1.snapshot()?;
        for (i, n) in [(1, 12.5), (3, 88.5)] {
            let chart = snapshot.model().order()[i];
            assert_eq!(
                snapshot.chart_data(chart)?.series[0].values,
                [Some(n), Some(24.5)]
            );
        }
    }
    Ok(())
}

#[test]
fn chart_frame_only_edit_keeps_workbook_and_chart_xml_identical() -> Result<()> {
    for class in CLASSES {
        let bytes = with_chart(class)?;
        let original = Parts::read(&bytes)?;
        let (chart, book) = chart_parts(&original, PATH)?;
        let (package, document) = Package::open(&bytes)?;
        let state = document.snapshot()?;
        let id = state.model().order()[1];
        let rect = SlideRect {
            top_emu: -1234,
            width_emu: 345678,
            ..BOUNDS
        };
        let moved = document.edit(state.version(), |tx| tx.set_slide_frame(id, rect))?;
        let bytes = package.encode(&moved)?;
        let output = Parts::read(&bytes)?;
        for path in [&chart, &book] {
            assert_eq!(original.bytes(path)?, output.bytes(path)?);
        }
        let saved = Package::open(&bytes)?.1.snapshot()?;
        assert_eq!(
            saved.model().slide_frame(saved.model().order()[1])?,
            Some(rect)
        );
    }
    Ok(())
}
