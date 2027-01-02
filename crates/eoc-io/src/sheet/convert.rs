use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CalculatedValue, CellAddress, FormulaKind, Model, Object, ObjectId, SheetProtection, Table,
    valid_sheet_name,
};

use super::{
    COLUMNS, ROWS, WORKSHEET, annotations, cache, filters, metadata, strings, tracks, typed::Value,
    update::reference,
};
use crate::conversion::{Sheet, Visibility};
use crate::xml::blocks::{Blocks, List};
use crate::{Conformance, DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result, opc, xml};

const MAIN: &str = "xl/workbook.xml";

// A stale value may belong to a formula-free member. Clear it only in a recognized region.
pub(crate) fn clear_stale_value(
    sheet: &Table,
    at: (u32, u32),
    cell: roxmltree::Node<'_, '_>,
    edits: &mut xml::Edits,
) -> Result<()> {
    let f = super::own_formula(cell)?;
    let valid = match sheet.formula_region(at.0, at.1) {
        None => cache::ordinary(cell)?,
        Some(group) => match &group.kind {
            FormulaKind::Shared { index, .. } => f.is_some_and(|formula| {
                formula.attribute("t") == Some("shared")
                    && formula.attribute("si").and_then(|s| s.parse::<u32>().ok()) == Some(*index)
            }),
            _ if at != group.anchor() => {
                f.is_none() && super::child(cell, "is")?.is_none() && !cell.has_attribute("cm")
            }
            FormulaKind::Array | FormulaKind::Dynamic => f.is_some_and(|formula| {
                formula.attribute("t") == Some("array")
                    && cell.has_attribute("cm") == (group.kind == FormulaKind::Dynamic)
            }),
            FormulaKind::DataTable => {
                f.is_some_and(|formula| formula.attribute("t") == Some("dataTable"))
            }
            _ => false,
        },
    };
    if !valid
        || f.is_some_and(|node| node.parent() != Some(cell))
        || super::child(cell, "v")?.is_some_and(|v| {
            v.parent() != Some(cell) || f.is_some_and(|node| v.range().start < node.range().end)
        })
    {
        return Err(Error::Unrepresentable);
    }
    super::group_write::clear_cache(cell, edits)
}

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
        CalculatedValue::Number(n) if n.is_finite() => ("n", crate::xml::number(*n)),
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
    let cached = || {
        source.and_then(|(model, table)| model.formula_cache(CellAddress { table, row, column }))
    };
    if matches!(value, Value::Blank)
        && let Some(result) = cached()
        && table.formula_region(row, column).is_some()
    {
        return formula_result(result);
    }
    let (kind, mut data) = match value {
        Value::Error(code) if !cache::error_code(code) => return Err(Error::Unrepresentable),
        _ => value.encode(ns)?,
    };
    if let Value::Formula(_) = value {
        if let Some(result) = cached() {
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
    let lowered = match source {
        Some((model, id)) => super::signs::lowered(model, id, table)?,
        None => std::borrow::Cow::Borrowed(table),
    };
    let table = lowered.as_ref();
    let mut sheet = String::new();
    let mut append = |chunk: &str| -> Result<()> {
        *remaining = remaining.checked_sub(chunk.len()).ok_or(Error::Limit)?;
        sheet.try_reserve(chunk.len()).map_err(|_| Error::Limit)?;
        sheet.push_str(chunk);
        Ok(())
    };
    append(&format!("{}<sheetData>", super::start(ns)))?;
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
        let permissions = source.map(|(model, id)| model.sheet_permissions(id));
        let updated = tracks::permit(updated, ns, protection, permissions.unwrap_or_default())?;
        *remaining = remaining
            .checked_sub(updated.len().saturating_sub(sheet.len()))
            .ok_or(Error::Limit)?;
        sheet = updated;
    }
    let blocks = Blocks::split(&sheet, List::Rows)?;
    let frame = blocks.frame();
    let doc = blocks.parse(&frame)?;
    blocks.visit("", doc.root_element(), |_, first, _| Ok(first))?;
    Ok(sheet)
}

// The source package has already materialized confirmed spills. Only declared groups own ranges.
fn write_groups(model: &Model, class: Conformance, parts: &mut Parts) -> Result<()> {
    let mut cm = None;
    let mut marked = BTreeMap::<ObjectId, Vec<_>>::new();
    for at in model.stale_formula_cells() {
        let Object::Table(sheet) = model.object(at.table)? else {
            return Err(Error::Unrepresentable);
        };
        if sheet.formula(at.row, at.column).is_some() {
            marked
                .entry(at.table)
                .or_default()
                .push((at.row, at.column));
        }
    }
    if !marked.is_empty() {
        let settings = super::settings::read(&opc::Opc::open(parts)?)?;
        super::settings::write_cache(parts, settings, Some(false))?;
    }
    for (index, &id) in model.order().iter().enumerate() {
        let Object::Table(sheet) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        if sheet.formula_regions().is_empty() && !marked.contains_key(&id) {
            continue;
        }
        let sheet = super::signs::lowered(model, id, sheet)?;
        let mut layout = super::group_write::Layout {
            sheet: sheet.clone(),
            system: model.calculation_settings().date_system,
            ranges: Default::default(),
            followers: Default::default(),
            clear: Default::default(),
            dynamic: false,
            changed: sheet
                .formula_regions()
                .iter()
                .map(|group| group.rows.clone())
                .collect(),
        };
        for group in sheet.formula_regions() {
            match group.kind {
                FormulaKind::Shared { .. } => continue,
                FormulaKind::Dynamic => layout.dynamic = true,
                FormulaKind::Array | FormulaKind::DataTable => {}
                _ => return Err(Error::Unrepresentable),
            }
            layout.ranges.insert(group.anchor(), group.range(id));
        }
        if layout.dynamic && cm.is_none() {
            cm = Some(super::dynamic::ensure(parts)?);
        }
        let path = format!("xl/worksheets/sheet{}.xml", index + 1);
        if !sheet.formula_regions().is_empty() {
            let xml = layout.markup(parts.text(&path)?, class.sheet(), model, cm)?;
            parts.set(&path, xml)?;
        }
        if let Some(positions) = marked.remove(&id) {
            cache::restore(parts, &path, class.sheet(), &layout, &positions)?;
        }
    }
    if !marked.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// In a strict workbook the boxes of the notes join the drawings of their worksheets.
pub(crate) fn add_notes(model: &Model, parts: &mut Parts) -> Result<()> {
    super::notes::write(None, &Model::default(), model, parts)
}

/// `carried` says that the caller adds the sparklines, which the model holds without their look,
/// then the drawings, and the notes last.
pub(crate) fn build(
    model: &Model,
    class: Conformance,
    sheets: &[Sheet],
    carried: bool,
) -> Result<Parts> {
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
            if !carried && !table.annotations().sparklines.is_empty() {
                return Err(Error::Unrepresentable);
            }
            structured |= !table.structured_tables().is_empty();
            let n = index + 1;
            let path = format!("xl/worksheets/sheet{n}.xml");
            let content = write_worksheet(table, class.sheet(), &mut remaining, Some((model, id)))?;
            let size = content.len();
            let content = annotations::convert(model, id, content, &dxfs)?;
            let system = model.calculation_settings().date_system;
            let content = filters::save(None, table, class.sheet(), content, system)?;
            let content = super::print::write(
                None,
                table,
                class.sheet(),
                &super::styles::Colors::default(),
                content,
            )?;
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
    if !carried {
        add_notes(model, &mut parts)?;
    }
    write_groups(model, class, &mut parts)?;
    parts.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    Ok(parts)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod exchange;
