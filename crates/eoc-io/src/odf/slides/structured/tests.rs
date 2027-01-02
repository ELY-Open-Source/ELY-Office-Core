mod diagram;

use super::*;
use crate::odf::{CONTENT, INDEX, MANIFEST, manifest_entry};
use crate::xml::parse;
use crate::{FileFormat, OdfVersion, Package, sheet};
use eoc_model::{
    Cell, CellLayout, CellValue, Chart, ChartKind, Series, TableLayout, VerticalAlign,
};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const FRAME: SlideRect = SlideRect {
    left_emu: -635,
    top_emu: 1,
    width_emu: 3_250_001,
    height_emu: 2_350_002,
};

#[test]
fn table_structure_styles_and_frame_survive_four_profiles() -> Result<()> {
    for version in VERSIONS {
        let (office, document) = Package::create(FileFormat::Odp(version))?;
        let first = document.snapshot()?;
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
            1,
            2,
            Cell {
                text: "42".into(),
                ..Cell::default()
            },
        )?;
        let mut layout = TableLayout {
            widths: vec![450, 510, 600],
            fixed: true,
            ..TableLayout::default()
        };
        layout.cells.insert(
            (0, 0),
            CellLayout {
                vertical: VerticalAlign::Center,
                fill: Some([3, 40, 100]),
                ..CellLayout::default()
            },
        );
        table.set_document_layout(layout)?;
        let current = document.edit(first.version(), |tx| {
            tx.insert_slide_structure(
                first.model().slides()[0],
                FRAME,
                Object::Table(table.clone()),
            )?;
            Ok(())
        })?;
        let bytes = office.encode(&current).inspect_err(|code| {
            eprintln!("stage=odp_table_create version={version:?} code={code:?}")
        })?;
        let raw = Parts::read(&bytes)?;
        assert!(raw.text(CONTENT)?.contains("<table:covered-table-cell"));
        assert!(
            raw.text(CONTENT)?
                .contains(r#"table:number-rows-spanned="2""#)
        );
        let (package, opened) = Package::open(&bytes)?;
        let old = opened.snapshot()?;
        let &[id] = old.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(old.model().object(id)?, &Object::Table(table.clone()));
        assert_eq!(old.model().slide_frame(id)?, Some(FRAME));
        table.set(
            1,
            2,
            Cell {
                text: "&<4>".into(),
                ..Cell::default()
            },
        )?;
        let rect = SlideRect {
            top_emu: -900,
            ..FRAME
        };
        let updated = opened.edit(old.version(), |tx| {
            tx.replace(id, Object::Table(table.clone()))?;
            tx.set_slide_frame(id, rect)
        })?;
        let next = package.encode(&updated).inspect_err(|code| {
            eprintln!("stage=odp_table_patch version={version:?} code={code:?}")
        })?;
        let checked = Package::open(&next)?.1.snapshot()?;
        let id = checked.model().order()[0];
        assert_eq!(checked.model().slide_frame(id)?, Some(rect));
        assert_eq!(checked.model().object(id)?, &Object::Table(table));
    }
    Ok(())
}

fn sample(version: OdfVersion) -> Result<Vec<u8>> {
    let (office, document) = Package::create(FileFormat::Odp(version))?;
    let first = document.snapshot()?;
    let mut data = Table::new(4, 4)?;
    for (r, v) in [(1, 12.5), (2, 24.5)] {
        data.set_value(r, 0, CellValue::Text(r.to_string()))?;
        data.set_value(r, 1, CellValue::Number(v))?;
    }
    data.set_value(0, 1, CellValue::Text("ABC".into()))?;
    data.set_value(3, 3, CellValue::Text("0007".into()))?;
    let current = document.edit(first.version(), |tx| {
        let table = tx.insert(Object::Table(data))?;
        let mut series = Series::new(
            String::new(),
            ChartKind::Column,
            sheet::region(table, 1..3, 1..2),
        );
        series.name_cell = Some(eoc_model::CellAddress {
            table,
            row: 0,
            column: 1,
        });
        series.categories = Some(sheet::region(table, 1..3, 0..1));
        let chart = Chart::new("123".into(), vec![series]);
        tx.insert_slide_structure(first.model().slides()[0], FRAME, Object::Chart(chart))?;
        Ok(())
    })?;
    office
        .encode(&current)
        .inspect_err(|code| eprintln!("stage=odp_chart_create version={version:?} code={code:?}"))
}

fn paths(parts: &Parts) -> Result<Vec<String>> {
    let doc = parse(parts.text(CONTENT)?)?;
    doc.descendants()
        .filter(|node| node.has_tag_name((DRAW, "object")))
        .map(|node| package::content(parts, node))
        .collect()
}

#[test]
fn local_chart_subdocument_preserves_labels_types_and_unrelated_cells() -> Result<()> {
    for version in VERSIONS {
        let bytes = sample(version)?;
        let initial = Parts::read(&bytes)?;
        let [path]: [String; 1] = paths(&initial)?
            .try_into()
            .map_err(|_| Error::InvalidPackage)?;
        let doc = parse(initial.text(INDEX)?)?;
        let folder = path.strip_suffix(CONTENT).ok_or(Error::InvalidXml)?;
        assert_eq!(
            manifest_entry(doc.root_element(), folder)?.attribute((MANIFEST, "media-type")),
            Some("application/vnd.oasis.opendocument.chart")
        );
        // Without this part PowerPoint leaves the chart out.
        let styles = format!("{folder}styles.xml");
        assert!(initial.text(&styles)?.contains(version.as_str()));
        assert_eq!(
            manifest_entry(doc.root_element(), &styles)?.attribute((MANIFEST, "media-type")),
            Some("text/xml")
        );
        assert!(initial.text(&path)?.contains(r#"xlink:href=".""#));
        let (office, document) = Package::open(&bytes)?;
        let state = document.snapshot()?;
        let &[source, id] = state.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(state.model().slide_frame(source)?, None);
        assert_eq!(state.model().slide_frame(id)?, Some(FRAME));
        assert_eq!(state.chart_data(id)?.series[0].name, "ABC");
        let Object::Table(mut table) = state.model().object(source)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(table.value(2, 1), CellValue::Number(24.5));
        let Object::Chart(mut chart) = state.model().object(id)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        chart.title = "ABC".into();
        table.set_value(2, 1, CellValue::Number(33.5))?;
        table.set_value(0, 1, CellValue::Text("A".into()))?;
        let edited = document.edit(state.version(), |tx| {
            tx.replace(source, Object::Table(table.clone()))?;
            tx.replace(id, Object::Chart(chart))
        })?;
        let bytes = office.encode(&edited).inspect_err(|code| {
            eprintln!("stage=odp_chart_update version={version:?} code={code:?}")
        })?;
        let output = Parts::read(&bytes)?;
        assert_eq!(output.text(INDEX)?, initial.text(INDEX)?);
        assert_eq!(paths(&output)?, std::slice::from_ref(&path));
        assert!(output.text(&path)?.contains(r#"office:value="33.5""#));
        let checked = Package::open(&bytes)?.1.snapshot()?;
        let &[data, chart] = checked.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(checked.model().object(data)?, &Object::Table(table));
        assert_eq!(
            checked.chart_data(chart)?.series[0].values,
            [Some(12.5), Some(33.5)]
        );
        assert_eq!(checked.chart_data(chart)?.series[0].name, "A");
        assert!(matches!(checked.model().object(chart)?,Object::Chart(c) if c.title=="ABC"));
        let undo = document.undo(edited.version())?;
        assert_eq!(
            Parts::read(&office.encode(&undo)?)?.text(&path)?,
            initial.text(&path)?
        );
    }
    Ok(())
}

#[test]
fn copied_local_subdocuments_include_independent_data_and_auxiliary_xml() -> Result<()> {
    for version in VERSIONS {
        let mut parts = Parts::read(&sample(version)?)?;
        let path = paths(&parts)?.remove(0);
        let folder = path.strip_suffix(CONTENT).ok_or(Error::InvalidPackage)?;
        let attachment = format!("{folder}meta.xml");
        let entry = format!(
            r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{attachment}" manifest:media-type="text/xml"/>"#
        );
        let index = parse(parts.text(INDEX)?)?;
        let mut edits = Edits::default();
        edits.append(index.root_element(), entry)?;
        parts.set(INDEX, edits.apply(index.input_text())?)?;
        parts.add(&attachment, "<x xmlns=\"urn:1\"/>".into())?;
        let (office, document) = Package::open(&parts.encode()?)?;
        let first = document.snapshot()?;
        let copy = document.edit(first.version(), |tx| {
            tx.duplicate_slide(first.model().slides()[0]).map(|_| ())
        })?;
        let &[_, _, table, _] = copy.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let Object::Table(mut data) = copy.model().object(table)?.clone() else {
            return Err(Error::InvalidPackage);
        };
        data.set_value(1, 1, CellValue::Number(88.25))?;
        let edit = document.edit(copy.version(), |tx| tx.replace(table, Object::Table(data)))?;
        let saved = office.encode(&edit).inspect_err(|code| {
            eprintln!("stage=odp_chart_copy version={version:?} code={code:?}")
        })?;
        let out = Parts::read(&saved)?;
        let targets = paths(&out)?;
        assert_eq!(targets.len(), 2);
        assert_ne!(targets[0], targets[1]);
        assert_eq!(targets[0], path);
        let directory = targets[1]
            .strip_suffix(CONTENT)
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(
            out.text(&format!("{directory}meta.xml"))?,
            parts.text(&attachment)?
        );
        assert_eq!(out.text(&path)?, parts.text(&path)?);
        let state = Package::open(&saved)?.1.snapshot()?;
        for (i, n) in [(1, 12.5), (3, 88.25)] {
            let id = state.model().order()[i];
            assert_eq!(
                state.chart_data(id)?.series[0].values,
                [Some(n), Some(24.5)]
            );
        }
    }
    Ok(())
}
