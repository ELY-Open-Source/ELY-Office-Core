use std::collections::BTreeSet;

use eoc_model::{Model, Object, Table};

use super::{COLUMNS, ROWS, WORKSHEET, strings, update::reference};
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
        if name.encode_utf16().take(32).count() > 31
            || name.trim().is_empty()
            || name.contains([':', '\\', '/', '?', '*', '[', ']'])
            || name.chars().any(char::is_control)
            || name.starts_with('\'')
            || name.ends_with('\'')
            || name.eq_ignore_ascii_case("History")
            || !names.insert(name.to_uppercase())
        {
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

fn worksheet(table: &Table, ns: &str, remaining: &mut usize) -> Result<String> {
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
        let value = strings::encode(&cell.text)?;
        append(&format!(
            r#"<c r="{address}" t="inlineStr"><is><t xml:space="preserve">{value}</t></is></c>"#
        ))?;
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
    xml::parse(&sheet)?;
    Ok(sheet)
}

pub(crate) fn build(model: &Model, class: Conformance, sheets: &[Sheet]) -> Result<Parts> {
    if model.has_styles() || !model.slides().is_empty() || model.order().len() != sheets.len() {
        return Err(Error::Unrepresentable);
    }
    let book = workbook(class, sheets)?;
    let mut remaining = MAX_EXPANDED_BYTES
        .checked_sub(book.len())
        .ok_or(Error::Limit)?;
    let parts = opc::build(DocumentApp::Table, class, |builder| {
        builder.main(MAIN, book)?;
        for (index, &id) in model.order().iter().enumerate() {
            let Object::Table(table) = model.object(id)? else {
                return Err(Error::Unrepresentable);
            };
            let n = index + 1;
            let path = format!("xl/worksheets/sheet{n}.xml");
            let content = worksheet(table, class.sheet(), &mut remaining)?;
            builder.part(&path, WORKSHEET, content)?;
            builder.rel(MAIN, &format!("rId{n}"), "worksheet", &path)?;
        }
        Ok(())
    })?;
    parts.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    Ok(parts)
}

#[cfg(test)]
mod tests;
