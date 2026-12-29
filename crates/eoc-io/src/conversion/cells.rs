use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{Model, Object, Table};
use roxmltree::Node;

use crate::odf::{self, TABLE, sheet::positive};
use crate::{DocumentApp, Error, FileFormat, Input, Package, Result, opc, sheet, xml};

// Check normalized model values and the original merge spans separately.
fn values(table: &Table) -> impl Iterator<Item = ((u32, u32), &str)> {
    table
        .cells()
        .filter(|(_, cell)| !cell.text.is_empty())
        .map(|(address, cell)| (address, cell.text.as_str()))
}

// Removing each match detects duplicate merges in any order.
type Merges = BTreeSet<(u32, u32, u32, u32)>;

pub(super) fn verify(expected: &Model, actual: &Model, output: &Package) -> Result<()> {
    if expected.order().len() != actual.order().len() {
        return Err(Error::Unrepresentable);
    }
    let mut tables = expected.order().iter().zip(actual.order());
    let mut next = || -> Result<Merges> {
        let (&before, &after) = tables.next().ok_or(Error::Unrepresentable)?;
        let (Object::Table(left), Object::Table(right)) =
            (expected.object(before)?, actual.object(after)?)
        else {
            return Err(Error::Unrepresentable);
        };
        if !values(left).eq(values(right)) {
            return Err(Error::Unrepresentable);
        }
        Ok(left
            .cells()
            .filter(|(_, cell)| cell.row_span > 1 || cell.column_span > 1)
            .map(|((r, c), cell)| (r, c, cell.row_span, cell.column_span))
            .collect())
    };
    match output.input() {
        Input::Document(FileFormat::Xlsx(_)) => {
            let book = opc::Opc::open(&output.parts)?;
            for path in sheet::worksheets(&book)?.1 {
                let doc = xml::parse(book.xml(&path)?)?;
                xlsx(doc.root_element(), next()?)?;
            }
        }
        Input::Document(FileFormat::Ods(_)) => {
            let doc = xml::parse(output.parts.text(odf::CONTENT)?)?;
            let body = odf::body(doc.root_element(), DocumentApp::Table)?;
            for tab in odf::units(body, DocumentApp::Table) {
                ods(tab, next()?)?;
            }
        }
        _ => return Err(Error::InvalidPackage),
    }
    if tables.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn xlsx(root: Node<'_, '_>, mut expected: Merges) -> Result<()> {
    if let Some(list) = sheet::child(root, "mergeCells")? {
        if expected.is_empty()
            || list
                .attribute("count")
                .is_some_and(|n| n.parse::<usize>() != Ok(expected.len()))
        {
            return Err(Error::Unrepresentable);
        }
        for node in xml::children(list).filter(Node::is_element) {
            if !node.has_tag_name("mergeCell")
                || node.tag_name().namespace() != root.tag_name().namespace()
                || xml::children(node).any(|child| child.is_element())
            {
                return Err(Error::InvalidXml);
            }
            let (r, c) = sheet::area(node.attribute("ref").ok_or(Error::InvalidXml)?)?;
            if !expected.remove(&(r.start, c.start, r.end - r.start, c.end - c.start)) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if !expected.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

// Matching disjoint rectangular covers cancel at their corners, including repeated rows.
fn toggle(corners: &mut BTreeSet<(u32, u32)>, rows: Range<u32>, columns: Range<u32>) {
    for r in [rows.start, rows.end] {
        for c in [columns.start, columns.end] {
            if !corners.insert((r, c)) {
                corners.remove(&(r, c));
            }
        }
    }
}

fn ods(tab: Node<'_, '_>, mut expected: Merges) -> Result<()> {
    let mut corners = BTreeSet::new();
    let mut r = 0u32;
    for row in tab.children().filter(Node::is_element) {
        if row.has_tag_name((TABLE, "table-column")) {
            continue;
        }
        if !row.has_tag_name((TABLE, "table-row")) {
            return Err(Error::Unrepresentable);
        }
        let bottom = r
            .checked_add(positive(row, "number-rows-repeated")?)
            .ok_or(Error::Limit)?;
        let mut c = 0u32;
        for cell in row.children().filter(Node::is_element) {
            let right = c
                .checked_add(positive(cell, "number-columns-repeated")?)
                .ok_or(Error::Limit)?;
            let height = positive(cell, "number-rows-spanned")?;
            let width = positive(cell, "number-columns-spanned")?;
            if cell.has_attribute((TABLE, "number-matrix-rows-spanned"))
                || cell.has_attribute((TABLE, "number-matrix-columns-spanned"))
            {
                return Err(Error::Unrepresentable);
            }
            if cell.has_tag_name((TABLE, "covered-table-cell")) {
                if cell
                    .attributes()
                    .any(|a| a.namespace() != Some(TABLE) || a.name() != "number-columns-repeated")
                    || cell.children().any(|n| {
                        n.is_element()
                            || n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty())
                    })
                {
                    return Err(Error::Unrepresentable);
                }
                toggle(&mut corners, r..bottom, c..right);
            } else if !cell.has_tag_name((TABLE, "table-cell")) {
                return Err(Error::Unrepresentable);
            } else if height > 1 || width > 1 {
                // Each iteration consumes a distinct model anchor or fails.
                for y in r..bottom {
                    for x in c..right {
                        if !expected.remove(&(y, x, height, width)) {
                            return Err(Error::Unrepresentable);
                        }
                        toggle(&mut corners, y..y + height, x..x + width);
                        toggle(&mut corners, y..y + 1, x..x + 1);
                    }
                }
            }
            c = right;
        }
        r = bottom;
    }
    if !expected.is_empty() || !corners.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
