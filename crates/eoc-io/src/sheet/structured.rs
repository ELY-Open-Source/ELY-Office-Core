//! ISO/IEC 29500-1 §18.5.1. Worksheet cells own the data and any exceptions to column formulas.
mod write;

use std::collections::BTreeSet;

use eoc_model::{
    CellValue, Model, Object, StructuredColumn, StructuredTable, Table, TableAppearance,
    TableTotal, TotalFunction, format::DateSystem,
};
use roxmltree::Node;

use super::{area, child, children, constraints::flag, decode_name, filters, number, root};
use crate::{Error, Result, opc::Opc, xml};

pub(super) use write::{names, queried, write};

fn id(node: Node<'_, '_>) -> Result<u32> {
    number(node.attribute("id").ok_or(Error::InvalidXml)?)
}

fn count(node: Node<'_, '_>, actual: usize) -> Result<()> {
    if let Some(raw) = node.attribute("count")
        && number(raw)? as usize != actual
    {
        return Err(Error::InvalidXml);
    }
    Ok(())
}

fn single(node: Node<'_, '_>, attribute: &str, default: u32) -> Result<bool> {
    match node
        .attribute(attribute)
        .map(number)
        .transpose()?
        .unwrap_or(default)
    {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::Unsupported),
    }
}

/// The formula and whether it is an array formula.
fn formula(column: Node<'_, '_>, key: &'static str) -> Result<Option<(String, bool)>> {
    let Some(node) = child(column, key)? else {
        return Ok(None);
    };
    let array = flag(node, "array")? == Some(true);
    let mut text = String::from("=");
    for part in xml::children(node) {
        if part.is_element() {
            return Err(Error::InvalidXml);
        }
        if let Some(value) = part.text().filter(|_| part.is_text()) {
            text.push_str(value);
        }
    }
    if text[1..].trim().is_empty() || text[1..].starts_with('=') {
        return Err(Error::InvalidXml);
    }
    Ok(Some((text, array)))
}

fn column(node: Node<'_, '_>) -> Result<StructuredColumn> {
    let label = node
        .attribute("totalsRowLabel")
        .map(decode_name)
        .transpose()?;
    let (custom, total_array) = formula(node, "totalsRowFormula")?.unzip();
    let (calculated, array) = formula(node, "calculatedColumnFormula")?.unzip();
    let total = match (
        node.attribute("totalsRowFunction").unwrap_or("none"),
        label,
        custom,
    ) {
        ("none", None, None) => TableTotal::None,
        ("none", Some(s), None) => TableTotal::Label(s),
        ("custom", None, Some(s)) => TableTotal::Formula(s),
        (key, None, None) => TableTotal::Function(match key {
            "average" => TotalFunction::Average,
            "count" => TotalFunction::Count,
            "countNums" => TotalFunction::CountNums,
            "max" => TotalFunction::Max,
            "min" => TotalFunction::Min,
            "stdDev" => TotalFunction::StdDev,
            "sum" => TotalFunction::Sum,
            "var" => TotalFunction::Var,
            _ => return Err(Error::InvalidXml),
        }),
        _ => return Err(Error::Unsupported),
    };
    Ok(StructuredColumn {
        id: id(node)?,
        name: decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?,
        calculated,
        array: array.unwrap_or(false),
        total,
        total_array: total_array.unwrap_or(false),
    })
}

fn appearance(node: Node<'_, '_>) -> Result<TableAppearance> {
    Ok(TableAppearance {
        name: node.attribute("name").map(decode_name).transpose()?,
        show_first_column: flag(node, "showFirstColumn")?.unwrap_or(false),
        show_last_column: flag(node, "showLastColumn")?.unwrap_or(false),
        show_row_stripes: flag(node, "showRowStripes")?.unwrap_or(false),
        show_column_stripes: flag(node, "showColumnStripes")?.unwrap_or(false),
    })
}

fn bounds(node: Node<'_, '_>) -> Result<(std::ops::Range<u32>, std::ops::Range<u32>)> {
    area(node.attribute("ref").ok_or(Error::InvalidXml)?)
}

fn definition(node: Node<'_, '_>, remaining: &mut usize) -> Result<StructuredTable> {
    // The cells hold what a query or an XML map has loaded.
    if node
        .attribute("tableType")
        .is_some_and(|kind| !["worksheet", "queryTable", "xml"].contains(&kind))
    {
        return Err(Error::InvalidXml);
    }
    let (rows, cols) = bounds(node)?;
    let header = single(node, "headerRowCount", 1)?;
    let totals = single(node, "totalsRowCount", 0)?;
    flag(node, "totalsRowShown")?;
    if rows.len() < usize::from(header) + usize::from(totals) {
        return Err(Error::InvalidXml);
    }
    let name = decode_name(node.attribute("displayName").ok_or(Error::InvalidXml)?)?;
    let list = child(node, "tableColumns")?.ok_or(Error::InvalidXml)?;
    count(list, cols.len())?;
    if children(list, "tableColumn").count() != cols.len() {
        return Err(Error::InvalidXml);
    }
    *remaining = remaining
        .checked_sub(size_of::<StructuredTable>() + size_of::<StructuredColumn>() * cols.len())
        .ok_or(Error::Limit)?;
    let columns = children(list, "tableColumn")
        .map(column)
        .collect::<Result<_>>()?;
    let filter = child(node, "autoFilter")?;
    if let Some(f) = filter
        && (!header
            || f.attribute("ref").is_some()
                && bounds(f)? != (rows.start..rows.end - u32::from(totals), cols.clone()))
    {
        return Err(Error::InvalidXml);
    }
    Ok(StructuredTable {
        id: id(node)?,
        name,
        rows,
        first_column: cols.start,
        columns,
        header,
        totals,
        filter: filter.is_some(),
        appearance: child(node, "tableStyleInfo")?.map(appearance).transpose()?,
    })
}

pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    table: &mut Table,
    system: DateSystem,
    remaining: &mut usize,
) -> Result<()> {
    let Some(parts) = child(sheet, "tableParts")? else {
        return Ok(());
    };
    let mut seen = BTreeSet::new();
    let mut tables = Vec::new();
    let mut absent = 0;
    for link in children(parts, "tablePart") {
        let rid = link
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidXml)?;
        let part = book.related(path, rid, "table")?;
        if !seen.insert(part.clone()) {
            return Err(Error::InvalidPackage);
        }
        if book.parts.absent(&part) {
            absent += 1;
            continue;
        }
        let source = book.xml(&part)?;
        *remaining = remaining.checked_sub(source.len()).ok_or(Error::Limit)?;
        let doc = xml::parse(source)?;
        let node = root(&doc, book.class.sheet(), "table")?;
        let t = definition(node, remaining)?;
        if t.filter {
            filters::read(
                node,
                [t.rows.start, t.data_rows().end - 1],
                [t.first_column, t.column_range().end - 1],
                table,
                system,
            )?;
        }
        tables.push(t);
    }
    count(parts, tables.len() + absent)?;
    let texts = book.single_related(book.main, "sharedStrings")?;
    if texts.is_some_and(|path| book.parts.absent(&path)) {
        // The tables still know the headings that the missing texts held.
        for t in tables.iter().filter(|t| t.header) {
            for (column, heading) in t.column_range().zip(&t.columns) {
                let mut cell = table
                    .cell(t.rows.start, column)
                    .cloned()
                    .unwrap_or_default();
                cell.text.clone_from(&heading.name);
                let value = CellValue::Text(heading.name.clone());
                table.set_typed(t.rows.start, column, cell, value)?;
            }
        }
    }
    table.set_structured_tables(tables)?;
    Ok(())
}

/// The tables with their formulas as a file holds them.
pub(super) fn stored(tables: &[StructuredTable]) -> Result<Vec<StructuredTable>> {
    let mut tables = tables.to_vec();
    for column in tables.iter_mut().flat_map(|t| &mut t.columns) {
        let total = match &mut column.total {
            TableTotal::Formula(source) => Some(source),
            _ => None,
        };
        for source in column.calculated.iter_mut().chain(total) {
            let stored = eoc_table::formula::to_excel_formula(source);
            *source = stored.map_err(|_| Error::Unrepresentable)?;
        }
    }
    Ok(tables)
}

pub(super) fn validate(model: &Model) -> Result<()> {
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for &owner in model.order() {
        if let Object::Table(table) = model.object(owner)? {
            for t in table.structured_tables() {
                if !eoc_table::formula::valid_name(&t.name)
                    || !ids.insert(t.id)
                    || !names.insert(t.name.to_uppercase())
                {
                    return Err(Error::InvalidXml);
                }
            }
        }
    }
    if model
        .defined_names()
        .any(|d| names.contains(&d.name.to_uppercase()))
    {
        return Err(Error::InvalidXml);
    }
    Ok(())
}
