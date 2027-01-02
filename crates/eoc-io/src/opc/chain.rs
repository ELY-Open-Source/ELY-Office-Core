//! ECMA-376-1 §§12.3.1 and 18.6. The chain records order, never dependency edges.

mod part;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellAddress, Model, ObjectId};
use roxmltree::Node;

use super::Opc;
use crate::xml::blocks::{Blocks, List};
use crate::{Error, Parts, Result, sheet, xml};
use part::{Kind, Part};

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    xml::unqualified(node, key).map(|a| a.value().trim_ascii())
}

fn read(
    book: &Opc<'_>,
    tabs: &[Node<'_, '_>],
    loaded: &[ObjectId],
    model: &Model,
) -> Result<Vec<CellAddress>> {
    let Some(part) = Part::find(book, Kind::Chain)? else {
        return Ok(Vec::new());
    };
    if !book.parts.contains(&part.path) {
        return Err(Error::Unrepresentable);
    }
    let ns = book.class.sheet();
    if loaded.len() != tabs.len() {
        return Err(Error::InvalidXml);
    }
    let mut sheets = BTreeMap::new();
    for (&tab, &id) in tabs.iter().zip(loaded) {
        let number = attr(tab, "sheetId")
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or(Error::InvalidXml)?;
        if model.sheet(id).is_none() {
            return Err(Error::Unrepresentable);
        }
        let table = eoc_table::workbook::table(model, id)?;
        if number == 0 || sheets.insert(number, (id, table)).is_some() {
            return Err(Error::InvalidXml);
        }
    }
    let mut last = None;
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    let mut extensions = false;
    let blocks = Blocks::split(book.xml(&part.path)?, List::Root)?;
    let frame = blocks.frame();
    let doc = blocks.parse(&frame)?;
    blocks.visit(&part.path, doc.root_element(), |root, step, _| {
        if !root.has_tag_name((ns, "calcChain")) {
            return Err(Error::InvalidXml);
        }
        for node in xml::children(root) {
            if !node.is_element() {
                if node.is_text() && node.text().is_some_and(|s| !s.trim().is_empty()) {
                    return Err(Error::InvalidXml);
                }
                continue;
            }
            if extensions {
                return Err(Error::InvalidXml);
            }
            if node.has_tag_name((ns, "extLst")) {
                extensions = true;
                continue;
            }
            if !node.has_tag_name((ns, "c"))
                || node.children().any(|n| {
                    n.is_element() || n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty())
                })
                || ["a", "l", "s", "t"].iter().any(|key| {
                    !matches!(attr(node, key), None | Some("0" | "1" | "false" | "true"))
                })
                || (node.has_attribute("l") && node.has_attribute("s"))
            {
                return Err(Error::InvalidXml);
            }
            // The sheet ID is independent of tab position and persists across successive c nodes.
            if let Some(raw) = attr(node, "i") {
                let id = raw.parse::<u32>().map_err(|_| Error::InvalidXml)?;
                last = Some(*sheets.get(&id).ok_or(Error::Unrepresentable)?);
            }
            let (table, data) = last.ok_or(Error::InvalidXml)?;
            let point = attr(node, "r")
                .filter(|s| !s.contains(':'))
                .ok_or(Error::InvalidXml)?;
            let (rows, columns) = sheet::area(point)?;
            let at = CellAddress {
                table,
                row: rows.start,
                column: columns.start,
            };
            if data.formula(at.row, at.column).is_none() || !seen.insert(at) {
                return Err(Error::Unrepresentable);
            }
            order.push(at);
        }
        Ok(step)
    })?;
    if order.is_empty() {
        return Err(Error::InvalidXml);
    }
    Ok(order)
}

pub(crate) fn hints(
    book: &Opc<'_>,
    tabs: &[Node<'_, '_>],
    loaded: &[ObjectId],
    model: &Model,
) -> Result<Vec<CellAddress>> {
    match read(book, tabs, loaded, model) {
        Err(code @ (Error::InvalidXml | Error::Unrepresentable | Error::Unsupported)) => {
            eprintln!("stage=calc_chain_hints code={code:?}");
            Ok(Vec::new())
        }
        other => other,
    }
}

pub(super) fn check_removal(book: &Opc<'_>) -> Result<()> {
    Part::find(book, Kind::Chain)?
        .ok_or(Error::Unrepresentable)?
        .check_root(book)
}

pub(crate) fn discard(book: &Opc<'_>, out: &mut Parts) -> Result<()> {
    part::remove(book, out, Kind::Chain)
        .inspect_err(|code| eprintln!("stage=calc_chain_remove code={code:?}"))
}

/// Drops the results of cube and real-time functions when one of their formulas changed or moved.
/// Excel refuses a file in which they name a cell without such a formula.
pub(crate) fn discard_volatile(
    book: &Opc<'_>,
    out: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    let Some(part) = Part::find(book, Kind::Volatile)? else {
        return Ok(());
    };
    if !book.parts.contains(&part.path) {
        return Ok(());
    }
    let (workbook, _) = sheet::worksheets(book)?;
    let tabs = sheet::Tabs::read(book, workbook.root_element())?;
    let mut sheets = BTreeMap::new();
    for (node, &id) in tabs.worksheets().zip(after.order()) {
        sheets.insert(attr(node, "sheetId").unwrap_or_default().to_owned(), id);
    }
    let formula = |model: &Model, id: ObjectId, at: (u32, u32)| {
        let table = eoc_table::workbook::cells(model, id).ok()?;
        table.formula(at.0, at.1).map(str::to_owned)
    };
    let doc = xml::parse(book.xml(&part.path)?)?;
    let kept = doc
        .descendants()
        .filter(|n| n.has_tag_name((book.class.sheet(), "tr")))
        .all(|n| {
            let at = attr(n, "r").and_then(|r| sheet::address(r).ok());
            let id = attr(n, "s").and_then(|s| sheets.get(s));
            at.zip(id).is_some_and(|(at, &id)| {
                let now = formula(after, id, at);
                now.is_some() && now == formula(before, id, at)
            })
        });
    if kept {
        return Ok(());
    }
    part::remove(book, out, Kind::Volatile)
        .inspect_err(|code| eprintln!("stage=volatile_remove code={code:?}"))
}
