use std::collections::BTreeSet;

use eoc_model::{
    CalculatedValue, CellAddress, Model, Object, ObjectId, SheetProtection, Table, valid_sheet_name,
};

use super::{
    COLUMNS, ROWS, WORKSHEET, annotations, cache, filters, metadata, strings, tracks, typed::Value,
    update::reference,
};
use crate::conversion::{Sheet, Visibility};
use crate::{Conformance, DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result, opc, xml};

const MAIN: &str = "xl/workbook.xml";

fn workbook(class: Conformance, sheets: &[Sheet]) -> Result<String> {
    // The workbook, content types and two relationship parts also occupy ZIP entries.
    if sheets.len() > usize::from(u16::MAX) - 4 {
        return Err(Error::Limit);
    }
    let active = sheets
        .iter()
        .position(|sheet| sheet.visibility == Visibility::Visible)
        .ok_or(Error::Unrepresentable)?;
    let mut book = format!(
        r#"<workbook xmlns="{}" xmlns:r="{}" conformance="{}">"#,
        class.sheet(),
        class.rel(),
        class.as_str()
    );
    if active != 0 {
        book.push_str(&format!(
            r#"<bookViews><workbookView activeTab="{active}" firstSheet="{active}"/></bookViews>"#
        ));
    }
    book.push_str("<sheets>");
    let mut names = BTreeSet::new();
    for (index, sheet) in sheets.iter().enumerate() {
        let name = &sheet.name;
        if !valid_sheet_name(name) || !names.insert(name.to_uppercase()) {
            return Err(Error::Unrepresentable);
        }
        let state = match sheet.visibility {
            Visibility::Visible => "",
            Visibility::Hidden => r#" state="hidden""#,
            Visibility::VeryHidden => r#" state="veryHidden""#,
        };
        let name = strings::encode(name)?;
        let n = index + 1;
        book.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{n}"{state} r:id="rId{n}"/>"#
        ));
    }
    book.push_str("</sheets></workbook>");
    Ok(book)
}

fn formula_result(result: &CalculatedValue) -> Result<(&'static str, String)> {
    let (kind, text) = match result {
        CalculatedValue::Number(n) if n.is_finite() => ("n", n.to_string()),
        CalculatedValue::Boolean(b) => ("b", u8::from(*b).to_string()),
        CalculatedValue::Text(s) => ("str", strings::encode(s)?),
        CalculatedValue::Error(s) if cache::error_code(s) => ("e", strings::encode(s)?),
        CalculatedValue::Blank => return Ok(("n", String::new())),
        _ => return Err(Error::Unrepresentable),
    };
    let space = if kind == "str" && text.trim() != text {
        r#" xml:space="preserve""#
    } else {
        ""
    };
    Ok((kind, format!("<v{space}>{text}</v>")))
}

fn cell_value(
    table: &Table,
    row: u32,
    column: u32,
    ns: &str,
    source: Option<(&Model, ObjectId)>,
) -> Result<(&'static str, String)> {
    let value = Value::at(table, row, column)?;
    let (kind, mut data) = match value {
        Value::Error(code) if !cache::error_code(code) => return Err(Error::Unrepresentable),
        _ => value.encode(ns)?,
    };
    if let Value::Formula(_) = value {
        if let Some(result) = source
            .and_then(|(model, table)| model.formula_cache(CellAddress { table, row, column }))
        {
            let (kind, cached) = formula_result(result)?;
            data.push_str(&cached);
            return Ok((kind, data));
        }
        if table
            .cell(row, column)
            .is_some_and(|cell| !cell.text.is_empty())
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok((kind, data))
}

#[cfg(test)]
fn worksheet(table: &Table, ns: &str, remaining: &mut usize) -> Result<String> {
    write_worksheet(table, ns, remaining, None)
}

fn write_worksheet(
    table: &Table,
    ns: &str,
    remaining: &mut usize,
    source: Option<(&Model, ObjectId)>,
) -> Result<String> {
    if table.rows() > ROWS || table.columns() > COLUMNS {
        return Err(Error::Unrepresentable);
    }
    let mut sheet = String::new();
    let mut append = |chunk: &str| -> Result<()> {
        *remaining = remaining.checked_sub(chunk.len()).ok_or(Error::Limit)?;
        sheet.try_reserve(chunk.len()).map_err(|_| Error::Limit)?;
        sheet.push_str(chunk);
        Ok(())
    };
    append(&format!(r#"<worksheet xmlns="{ns}"><sheetData>"#))?;
    let mut row = None;
    let mut merges = 0usize;
    for ((r, c), cell) in table.cells() {
        if row != Some(r) {
            if row.is_some() {
                append("</row>")?;
            }
            append(&format!(r#"<row r="{}">"#, r + 1))?;
            row = Some(r);
        }
        let address = reference(r, c);
        if cell.style.is_some() {
            return Err(Error::Unrepresentable);
        }
        let (kind, value) = cell_value(table, r, c, ns, source)?;
        append(&format!(r#"<c r="{address}" t="{kind}">{value}</c>"#))?;
        if cell.row_span > 1 || cell.column_span > 1 {
            merges += 1;
        }
    }
    if row.is_some() {
        append("</row>")?;
    }
    append("</sheetData>")?;
    if merges != 0 {
        append(&format!(r#"<mergeCells count="{merges}">"#))?;
        for ((r, c), cell) in table.cells() {
            if cell.row_span == 1 && cell.column_span == 1 {
                continue;
            }
            let first = reference(r, c);
            let last = reference(r + cell.row_span - 1, c + cell.column_span - 1);
            append(&format!(r#"<mergeCell ref="{first}:{last}"/>"#))?;
        }
        append("</mergeCells>")?;
    }
    append("</worksheet>")?;
    let protection = source
        .and_then(|(model, id)| model.sheet(id))
        .map(|s| s.protection)
        .unwrap_or_default();
    if table.grid().is_some() || protection != SheetProtection::None {
        let empty = Table::new(ROWS, COLUMNS)?;
        let updated = tracks::write(&empty, table, SheetProtection::None, protection, ns, &sheet)?;
        *remaining = remaining
            .checked_sub(updated.len().saturating_sub(sheet.len()))
            .ok_or(Error::Limit)?;
        sheet = updated;
    }
    xml::parse(&sheet)?;
    Ok(sheet)
}

pub(crate) fn build(model: &Model, class: Conformance, sheets: &[Sheet]) -> Result<Parts> {
    if model.has_styles()
        || model.workbook_links().next().is_some()
        || !model.slides().is_empty()
        || model.order().len() != sheets.len()
    {
        return Err(Error::Unrepresentable);
    }
    let book = workbook(class, sheets)?;
    let mut remaining = MAX_EXPANDED_BYTES
        .checked_sub(book.len())
        .ok_or(Error::Limit)?;
    let dxfs = annotations::Differentials::output(None, class.sheet(), model)?;
    let mut structured = false;
    let mut parts = opc::build(DocumentApp::Table, class, |builder| {
        builder.main(MAIN, book)?;
        for (index, &id) in model.order().iter().enumerate() {
            let Object::Table(table) = model.object(id)? else {
                return Err(Error::Unrepresentable);
            };
            structured |= !table.structured_tables().is_empty();
            let n = index + 1;
            let path = format!("xl/worksheets/sheet{n}.xml");
            let content = write_worksheet(table, class.sheet(), &mut remaining, Some((model, id)))?;
            let size = content.len();
            let content = annotations::convert(model, id, content, &dxfs)?;
            let content = filters::save(None, table, class.sheet(), content)?;
            let content = super::print::write(None, table, class.sheet(), content)?;
            remaining = remaining
                .checked_sub(content.len().saturating_sub(size))
                .ok_or(Error::Limit)?;
            builder.part(&path, WORKSHEET, content)?;
            builder.rel(MAIN, &format!("rId{n}"), "worksheet", &path)?;
        }
        Ok(())
    })?;
    drop(dxfs);
    let empty = Model::default();
    metadata::write_names(&empty, model, &mut parts, MAIN)?;
    super::styles::write(&empty, model, &mut parts)?;
    if structured {
        let source = parts.clone();
        super::write_structured(&opc::Opc::open(&source)?, &empty, model, &mut parts)?;
    }
    crate::conversion::write_settings(model, &mut parts, crate::FileFormat::Xlsx(class))?;
    super::pivot::convert(model, &mut parts)?;
    super::notes::write(&empty, model, &mut parts)?;
    parts.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    Ok(parts)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod exchange;
