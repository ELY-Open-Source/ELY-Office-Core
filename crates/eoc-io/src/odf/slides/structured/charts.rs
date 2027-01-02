use crate::odf::{self, OFFICE, TABLE, XLINK};
use crate::sheet::{COLUMNS, ROWS};
use crate::slides::structured::{rebind, sources};
use crate::xml::{Edits, parse};
use crate::{Error, MAX_EXPANDED_BYTES, OdfVersion, Result, chart};
use eoc_model::{
    CellAddress, CellKind, CellValue, Chart, Document, Model, Object, ObjectId, Table,
};
use std::collections::BTreeMap;

const CHART: &str = "urn:oasis:names:tc:opendocument:xmlns:chart:1.0";
const LOCAL: &str = "local-table";

fn data(model: &Model, chart: &Chart) -> Result<ObjectId> {
    let ids = sources(chart);
    if ids.len() != 1 {
        return Err(Error::Unrepresentable);
    }
    let id = ids.into_iter().next().ok_or(Error::Unrepresentable)?;
    if model.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(id)
}

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    let Object::Table(table) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if table.document_layout().is_some()
        || table.merged_cells().next().is_some()
        || table.cells().any(|((r, c), cell)| {
            cell.text.starts_with('=')
                || cell.style.is_some()
                || !matches!(
                    table.cell_kind(r, c),
                    CellKind::Text | CellKind::Blank | CellKind::Number
                )
        })
    {
        return Err(Error::Unrepresentable);
    }
    super::plain(table)?;
    Ok(table)
}

fn numbers(xml: &str, plain: &Table) -> Result<Table> {
    let tree = parse(xml)?;
    let local = tree
        .descendants()
        .find(|node| node.has_tag_name((TABLE, "table")))
        .ok_or(Error::InvalidXml)?;
    let mut table = plain.clone();
    let mut next_row = 0;
    for row in local
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-row")))
    {
        let rows = odf::sheet::extent(row, "number-rows-repeated", &mut next_row, ROWS)?;
        let mut next_col = 0;
        for cell in row
            .children()
            .filter(|n| n.has_tag_name((TABLE, "table-cell")))
        {
            let cols = odf::sheet::extent(cell, "number-columns-repeated", &mut next_col, COLUMNS)?;
            if cell.attribute((OFFICE, "value-type")) == Some("float") {
                let n = cell
                    .attribute((OFFICE, "value"))
                    .ok_or(Error::InvalidXml)?
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| Error::InvalidXml)?;
                for r in rows.clone() {
                    for c in cols.clone() {
                        table.set_value(r, c, CellValue::Number(n))?;
                    }
                }
            }
        }
    }
    Ok(table)
}

pub(super) fn load(
    xml: &str,
    remaining: &mut usize,
    notes: &chart::Notes,
) -> Result<(Table, ObjectId, Chart)> {
    let (document, id) = chart::local::open(xml, None, notes)?;
    let state = document.snapshot()?;
    let model = state.model();
    let Object::Chart(chart) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    let source = data(model, chart)?;
    let plain = table(model, source)?;
    *remaining = plain.cells().try_fold(*remaining, |budget, (_, cell)| {
        budget
            .checked_sub(size_of::<eoc_model::Cell>() + cell.text.len())
            .ok_or(Error::Limit)
    })?;
    Ok((numbers(xml, plain)?, source, chart.clone()))
}

fn empty(xml: &mut String, count: u32) {
    if count != 0 {
        xml.push_str(&format!(
            r#"<table:table-cell table:number-columns-repeated="{count}"/>"#
        ));
    }
}

fn gaps(xml: &mut String, count: u32, width: u32) {
    if count != 0 {
        xml.push_str(&format!(
            r#"<table:table-row table:number-rows-repeated="{count}">"#
        ));
        empty(xml, width);
        xml.push_str("</table:table-row>");
    }
}

// Use the author's coordinates and preserve cells outside the current chart ranges.
fn grid(table: &Table) -> Result<String> {
    if table.rows() > ROWS || table.columns() > COLUMNS {
        return Err(Error::Limit);
    }
    let width = table.columns();
    let mut xml = format!(
        r#"<table:table table:name="{LOCAL}"><table:table-column table:number-columns-repeated="{width}"/>"#
    );
    let mut index = 0;
    let mut cells = table.cells().peekable();
    while let Some(&((row, _), _)) = cells.peek() {
        gaps(&mut xml, row - index, width);
        xml.push_str("<table:table-row>");
        let mut next = 0;
        while let Some(((r, c), cell)) = cells.next_if(|((r, _), _)| *r == row) {
            empty(&mut xml, c - next);
            let value = &cell.text;
            match table.cell_kind(r,c) {
                CellKind::Number=>xml.push_str(&format!(r#"<table:table-cell office:value-type="float" office:value="{value}"><text:p>{value}</text:p></table:table-cell>"#)),
                CellKind::Text=>xml.push_str(&format!(r#"<table:table-cell office:value-type="string">{}</table:table-cell>"#,odf::paragraph(value)?)),
                CellKind::Blank=>empty(&mut xml,1),
                _=>return Err(Error::Unrepresentable),
            }
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            next = c + 1;
        }
        empty(&mut xml, width - next);
        xml.push_str("</table:table-row>");
        index = row + 1;
    }
    gaps(&mut xml, table.rows() - index, width);
    xml.push_str("</table:table>");
    Ok(xml)
}

pub(super) fn create(
    model: &Model,
    id: ObjectId,
    chart: &Chart,
    version: OdfVersion,
) -> Result<String> {
    let source = data(model, chart)?;
    let mut plain = table(model, source)?.clone();
    let theme = model.chart_theme(id)?;
    chart::check(id, None, chart, theme.as_ref(), version)?;
    let mut chart = chart::plain(chart, theme.as_ref());
    // ODF local series names are label-cell references. Allocate cells only for unbound labels.
    for series in &mut chart.series {
        if series.name_cell.is_none() && !series.name.is_empty() {
            let row = plain.rows();
            if row >= ROWS {
                return Err(Error::Unrepresentable);
            }
            plain.insert_rows(row, 1)?;
            plain.set_value(row, 0, CellValue::Text(series.name.clone()))?;
            series.name_cell = Some(CellAddress {
                table: source,
                row,
                column: 0,
            });
        }
    }
    let table_xml = grid(&plain)?;
    let mut nested = Model::default();
    let sheet = nested.insert(Object::Table(plain))?;
    let expected = rebind(&chart, &BTreeMap::from([(source, sheet)]))?;
    let id = nested.insert(Object::Chart(expected.clone()))?;
    let state = Document::new(nested)?.snapshot()?;
    let body = chart::write_odf(&state, id, &[(sheet, LOCAL)], version)?;
    let tree = parse(&body)?;
    let object = tree
        .descendants()
        .find(|n| n.has_tag_name((CHART, "chart")))
        .ok_or(Error::InvalidXml)?;
    let href = object
        .attribute_node((XLINK, "href"))
        .ok_or(Error::InvalidXml)?;
    let cache = object
        .children()
        .find(|n| n.has_tag_name((TABLE, "table")))
        .ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    edits.replace(href.range_value(), ".".into());
    edits.replace(cache.range(), table_xml);
    let body = edits.apply(&body)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let (saved, key, actual) = load(&body, &mut budget, &chart::Notes::default())?;
    let mut expected = expected;
    for (series, column) in expected.series.iter_mut().zip(state.chart_data(id)?.series) {
        if series.name_cell.is_some() {
            series.name = column.name;
        }
    }
    if rebind(&actual, &BTreeMap::from([(key, sheet)]))? != expected
        || &saved != table(state.model(), sheet)?
    {
        return Err(Error::Unrepresentable);
    }
    Ok(body)
}

pub(super) fn update(
    xml: &str,
    before: (&Model, &Chart),
    after: (&Model, &Chart),
) -> Result<String> {
    let source = data(before.0, before.1)?;
    let destination = data(after.0, after.1)?;
    if source != destination && after.0.copy_source(destination) != Some(source) {
        return Err(Error::Unrepresentable);
    }
    let old = table(before.0, source)?;
    let next = table(after.0, destination)?;
    let (document, id) = chart::local::open(xml, None, &chart::Notes::default())?;
    let snapshot = document.snapshot()?;
    let Object::Chart(original) = snapshot.model().object(id)? else {
        return Err(Error::InvalidPackage);
    };
    let sheet = data(snapshot.model(), original)?;
    let mut inner = table(snapshot.model(), sheet)?.clone();
    if numbers(xml, &inner)? != *old
        || rebind(before.1, &BTreeMap::from([(source, sheet)]))? != *original
    {
        return Err(Error::Unrepresentable);
    }
    let chart = rebind(after.1, &BTreeMap::from([(destination, sheet)]))?;
    if old == next && chart == *original {
        return Ok(xml.to_owned());
    }
    if (old.rows(), old.columns()) != (next.rows(), next.columns()) {
        return Err(Error::Unrepresentable);
    }
    for ((r, c), _) in old.cells() {
        if next.cell(r, c).is_none() {
            inner.remove(r, c);
        }
    }
    for ((r, c), cell) in next.cells() {
        if old.cell(r, c) != Some(cell) || next.cell_kind(r, c) != old.cell_kind(r, c) {
            inner.set(r, c, cell.clone())?;
        }
    }
    let state = document.edit(snapshot.version(), |tx| {
        tx.replace(sheet, Object::Table(inner))?;
        tx.replace(id, Object::Chart(chart))
    })?;
    let result = chart::local::write(xml, &state, id)?;
    let mut budget = MAX_EXPANDED_BYTES;
    if &load(&result, &mut budget, &chart::Notes::default())?.0 != next {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}
