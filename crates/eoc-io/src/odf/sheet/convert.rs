use std::collections::BTreeSet;

use eoc_model::{Cell, Model, Object, Table};

use super::{COLUMNS, ROWS, append, append_attribute, blank, charge, text};
use crate::conversion::{Sheet, Visibility};
use crate::odf::{self, CONTENT, STYLE};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, OdfVersion, Parts, Result, xml};

fn repeat(out: &mut String, tag: &str, count: u32) -> Result<()> {
    match count {
        0 => Ok(()),
        1 => append(out, &format!("<table:{tag}/>")),
        _ => append(
            out,
            &format!(r#"<table:{tag} table:number-columns-repeated="{count}"/>"#),
        ),
    }
}

fn write_cell(out: &mut String, cell: &Cell, remaining: &mut usize) -> Result<()> {
    if cell.style.is_some() {
        return Err(Error::Unrepresentable);
    }
    charge(remaining, &cell.text, &[], 1, 1)?;
    append(out, r#"<table:table-cell office:value-type="string""#)?;
    for (axis, span) in [("rows", cell.row_span), ("columns", cell.column_span)] {
        if span > 1 {
            append(out, &format!(r#" table:number-{axis}-spanned="{span}""#))?;
        }
    }
    append(out, "><text:p>")?;
    append(out, &text::content(&cell.text, false)?)?;
    append(out, "</text:p></table:table-cell>")?;
    repeat(out, "covered-table-cell", cell.column_span - 1)
}

fn toggle<T: Ord + Copy>(set: &mut BTreeSet<T>, key: T) {
    if !set.insert(key) {
        set.remove(&key);
    }
}

fn rows(out: &mut String, table: &Table, remaining: &mut usize) -> Result<()> {
    let mut cells = table.cells().peekable();
    let mut changes = BTreeSet::<(u32, u32)>::new();
    let mut edges = BTreeSet::new();
    let mut row = 0;
    loop {
        while let Some(&(at, column)) = changes.first()
            && at == row
        {
            changes.pop_first();
            toggle(&mut edges, column);
        }
        let next_cell = cells.peek().map(|((r, _), _)| *r);
        let next_change = changes.first().map(|&(r, _)| r);
        let Some(next) = next_cell.into_iter().chain(next_change).min() else {
            break;
        };
        let bottom = next.max(row + 1);
        if bottom == row + 1 {
            append(out, "<table:table-row>")?;
        } else {
            let count = bottom - row;
            append(
                out,
                &format!(r#"<table:table-row table:number-rows-repeated="{count}">"#),
            )?;
        }
        let mut column = 0;
        let mut boundaries = edges.iter().copied();
        loop {
            let left = boundaries.next();
            let limit = left.unwrap_or(COLUMNS);
            while let Some(((_, c), cell)) = cells.next_if(|&((r, c), _)| r == row && c < limit) {
                repeat(out, "table-cell", c - column)?;
                write_cell(out, cell, remaining)?;
                column = c + cell.column_span;
                if cell.row_span > 1 {
                    // Shared edges cancel because the model forbids overlapping merges.
                    for y in [row + 1, row + cell.row_span] {
                        toggle(&mut changes, (y, c));
                        toggle(&mut changes, (y, column));
                    }
                }
            }
            let Some(left) = left else {
                break;
            };
            let right = boundaries.next().ok_or(Error::Unrepresentable)?;
            repeat(out, "table-cell", left - column)?;
            repeat(out, "covered-table-cell", right - left)?;
            column = right;
        }
        if column == 0 {
            append(out, "<table:table-cell/>")?;
        }
        append(out, "</table:table-row>")?;
        row = bottom;
    }
    if row == 0 {
        append(
            out,
            "<table:table-row><table:table-cell/></table:table-row>",
        )?;
    }
    Ok(())
}

pub(crate) fn build(model: &Model, version: OdfVersion, sheets: &[Sheet]) -> Result<Parts> {
    if model.has_styles()
        || !model.slides().is_empty()
        || sheets.is_empty()
        || model.order().len() != sheets.len()
    {
        return Err(Error::Unrepresentable);
    }
    let mut parts = odf::blank(DocumentApp::Table, version)?;
    let (head, tail) = parts
        .text(CONTENT)?
        .split_once(blank())
        .ok_or(Error::InvalidPackage)?;
    let mut content = head.to_owned();
    if sheets
        .iter()
        .any(|tab| tab.visibility == Visibility::Hidden)
    {
        let at = head.find("<office:body>").ok_or(Error::InvalidPackage)?;
        content.insert_str(
            at,
            &format!(
                r#"<office:automatic-styles xmlns:style="{STYLE}">
<style:style style:name="ta1" style:family="table"><style:table-properties table:display="false"/></style:style>
</office:automatic-styles>"#
            ),
        );
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut names = BTreeSet::new();
    for (&id, tab) in model.order().iter().zip(sheets) {
        let Object::Table(table) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        if table.rows() > ROWS
            || table.columns() > COLUMNS
            || tab.name.is_empty()
            || !names.insert(tab.name.to_uppercase())
        {
            return Err(Error::Unrepresentable);
        }
        remaining = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        let style = match tab.visibility {
            Visibility::Visible => "",
            Visibility::Hidden => r#" table:style-name="ta1""#,
            Visibility::VeryHidden => return Err(Error::Unrepresentable),
        };
        append(&mut content, r#"<table:table table:name=""#)?;
        append_attribute(&mut content, &tab.name)?;
        append(&mut content, &format!(r#""{style}>"#))?;
        repeat(&mut content, "table-column", table.columns())?;
        rows(&mut content, table, &mut remaining)?;
        append(&mut content, "</table:table>")?;
    }
    append(&mut content, tail)?;
    xml::parse(&content)?;
    parts.set(CONTENT, content)?;
    parts.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    Ok(parts)
}

#[cfg(test)]
mod tests;
