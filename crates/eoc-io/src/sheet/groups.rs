//! SpreadsheetML §18.3.1.40. A shared range can contain independent cells.
mod blocks;
mod scenario;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CellValue, FormulaKind, FormulaRegion, Table, TableError};
use eoc_table::formula;
use roxmltree::Node;

use super::{
    area, cells, child, constraints::flag, dynamic::Metadata, number, own_formula, rows_from,
    spill_mark, strings,
};
use crate::{Error, Result, xml};

type Position = (u32, u32);

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    xml::unqualified(node, key).map(|a| a.value())
}

fn charge(remaining: &mut usize, bytes: usize) -> Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

fn simple_text(node: Node<'_, '_>) -> bool {
    let mut parts = node.children();
    parts.next().is_none_or(|n| n.is_text()) && parts.next().is_none()
}

fn safe_formula(f: Node<'_, '_>) -> Result<bool> {
    let kind = attr(f, "t");
    if !simple_text(f)
        || f.attributes().filter(|a| !xml::is_space(a)).any(|a| {
            a.namespace().is_some()
                || !match a.name() {
                    "t" | "ref" | "ca" => true,
                    "si" => kind == Some("shared"),
                    "aca" => kind == Some("array"),
                    "dt2D" | "dtr" | "del1" | "del2" | "r1" | "r2" => kind == Some("dataTable"),
                    _ => false,
                }
        })
    {
        return Ok(false);
    }
    flag(f, "ca")?;
    flag(f, "aca")?;
    Ok(true)
}

// Protect the whole group if replacing its cache would also replace content we do not own.
fn safe_cell(cell: Node<'_, '_>, f: Option<Node<'_, '_>>, known: &[&str]) -> bool {
    if !matches!(strings::kind(cell), "n" | "str" | "b" | "e" | "d")
        || cell.attributes().any(|a| {
            a.namespace().is_some()
                || !(matches!(a.name(), "r" | "t" | "s") || known.contains(&a.name()))
        })
    {
        return false;
    }
    let mut formula_seen = false;
    let mut value_seen = false;
    for item in cell.children() {
        if item.is_text() && item.text().is_some_and(|s| s.trim().is_empty()) {
            continue;
        }
        if f.is_none() && !value_seen && spill_mark(item) {
            continue;
        }
        if Some(item) == f && !value_seen {
            formula_seen = true;
        } else if item.has_tag_name("v")
            && item.tag_name().namespace() == cell.tag_name().namespace()
            && !value_seen
            && strings::plain_value(item)
            && item
                .attributes()
                .all(|a| matches!(a.value(), "preserve" | "default"))
        {
            value_seen = true;
        } else {
            return false;
        }
    }
    formula_seen == f.is_some()
}

fn replace_formula(
    table: &mut Table,
    (r, c): Position,
    source: String,
    remaining: &mut usize,
) -> Result<()> {
    charge(remaining, source.len())?;
    let cell = table.cell(r, c).cloned().ok_or(Error::InvalidXml)?;
    table.set_typed(r, c, cell, CellValue::Formula(source))?;
    Ok(())
}

struct Master {
    at: Position,
    rows: Range<u32>,
    columns: Range<u32>,
}

#[derive(Default)]
struct Shared {
    master: Option<Master>,
    members: BTreeSet<Position>,
    protected: bool,
}

impl Shared {
    fn record(
        &mut self,
        at: Position,
        f: Node<'_, '_>,
        safe: bool,
        budget: &mut usize,
    ) -> Result<()> {
        if let Some(reference) = attr(f, "ref") {
            let (rows, columns) = area(reference)?;
            if self.master.is_some() || f.text().is_none_or(|s| s.trim().is_empty()) {
                return Err(Error::InvalidXml);
            }
            self.master = Some(Master { at, rows, columns });
        }
        self.protected |= !safe;
        charge(budget, size_of::<Position>())?;
        self.members.insert(at);
        Ok(())
    }

    fn expand(
        self,
        index: u32,
        table: &mut Table,
        budget: &mut usize,
    ) -> Result<Option<FormulaRegion>> {
        let Master {
            at: master,
            rows,
            columns,
        } = self.master.ok_or(Error::InvalidXml)?;
        if self
            .members
            .iter()
            .any(|(r, c)| !rows.contains(r) || !columns.contains(c))
        {
            return Err(Error::InvalidXml);
        }
        if self.protected {
            return Ok(None);
        }
        let source = table.formula(master.0, master.1).ok_or(Error::InvalidXml)?;
        let Ok(parsed) = formula::parse(source) else {
            return Ok(None);
        };
        // A dependent's own f text has no effect while its si points to this master.
        for &(r, c) in &self.members {
            if (r, c) != master {
                let source = parsed
                    .shifted(
                        i64::from(r) - i64::from(master.0),
                        i64::from(c) - i64::from(master.1),
                    )
                    .map_err(|_| Error::Limit)?;
                replace_formula(table, (r, c), source, budget)?;
            }
        }
        Ok(Some(FormulaRegion {
            rows,
            columns,
            kind: FormulaKind::Shared {
                index,
                master,
                members: self.members,
            },
        }))
    }
}

/// Formula groups gathered over the blocks of one worksheet.
pub(super) struct Reader {
    shared: BTreeMap<u32, Shared>,
    blocks: blocks::Blocks,
    /// Cells whose formula is an array or a data table in the file, also where the model holds neither.
    arrays: BTreeSet<Position>,
    limit: usize,
    budget: usize,
}

impl Reader {
    pub fn new(limit: usize) -> Self {
        Self {
            shared: BTreeMap::new(),
            blocks: blocks::Blocks::default(),
            arrays: BTreeSet::new(),
            limit,
            budget: limit,
        }
    }

    pub fn rows(&mut self, sheet: Node<'_, '_>, first: u32, metadata: &Metadata) -> Result<()> {
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let Self {
            shared,
            blocks,
            arrays,
            budget,
            ..
        } = self;
        for row in rows_from(data, first) {
            let (r, row) = row?;
            blocks.advance(r);
            let direct = data.parent() == Some(sheet) && row.parent() == Some(data);
            for cell in cells(row, r) {
                let (c, cell) = cell?;
                let direct = direct && cell.parent() == Some(row);
                let at = (r, c);
                let f = own_formula(cell)?;
                let plain = metadata.plain(cell)?;
                blocks.observe(at, cell, f, direct && plain);
                let Some(f) = f else { continue };
                match attr(f, "t") {
                    Some("shared") => {
                        let index = number(attr(f, "si").ok_or(Error::InvalidXml)?)?;
                        let safe = direct && safe_cell(cell, Some(f), &[]) && safe_formula(f)?;
                        let group = shared.entry(index).or_default();
                        if group.members.is_empty() {
                            charge(budget, size_of::<FormulaRegion>())?;
                        }
                        group.record(at, f, safe, budget)?;
                    }
                    Some("array" | "dataTable") => {
                        let kind = if attr(f, "t") == Some("dataTable") {
                            FormulaKind::DataTable
                        } else if metadata.dynamic(cell)? {
                            FormulaKind::Dynamic
                        } else {
                            FormulaKind::Array
                        };
                        let safe = direct
                            && plain
                            && safe_cell(
                                cell,
                                Some(f),
                                if kind == FormulaKind::Dynamic {
                                    &["cm", "vm"]
                                } else {
                                    &["vm"]
                                },
                            )
                            && safe_formula(f)?;
                        charge(budget, size_of::<FormulaRegion>())?;
                        arrays.insert(at);
                        blocks.start(at, f, kind, safe)?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Returns the cells that hold an array or a data table.
    pub fn finish(self, table: &mut Table, remaining: &mut usize) -> Result<BTreeSet<Position>> {
        let Self {
            shared,
            blocks,
            arrays,
            limit,
            budget,
        } = self;
        if shared.is_empty() && blocks.is_empty() {
            return Ok(arrays);
        }
        let mut budget = remaining.checked_sub(limit - budget).ok_or(Error::Limit)?;
        let mut next = table.clone();
        let mut regions = Vec::new();
        for (index, group) in shared {
            if let Some(region) = group.expand(index, &mut next, &mut budget)? {
                regions.push(region);
            }
        }
        blocks.restore(&mut next, &mut budget, &mut regions)?;
        next.set_formula_regions(regions).map_err(|e| match e {
            TableError::ResourceLimit => Error::Limit,
            _ => Error::InvalidXml,
        })?;
        *remaining = budget;
        *table = next;
        Ok(arrays)
    }
}
