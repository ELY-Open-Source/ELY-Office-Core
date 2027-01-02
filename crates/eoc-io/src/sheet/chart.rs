use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CellRange, Chart, ChartKind, Model, Object, ObjectId};

use super::{cells, child, root, rows_from, strings::editable_value, worksheets};
use crate::{
    Error, Parts, Result,
    opc::Opc,
    xml::{
        Edits,
        blocks::{Blocks, List, Rows},
    },
};

pub(crate) fn numbers(
    book: &Opc<'_>,
    out: &mut Parts,
    tables: &[ObjectId],
    before: &Model,
    after: &Model,
    chart: &Chart,
) -> Result<()> {
    let mut ranges = BTreeMap::<ObjectId, Vec<CellRange>>::new();
    for item in &chart.series {
        ranges
            .entry(item.values.table)
            .or_default()
            .push(item.values);
        for range in item.error_ranges() {
            ranges.entry(range.table).or_default().push(range);
        }
        if item.kind == ChartKind::Scatter {
            let x = item.categories.ok_or(Error::InvalidRange)?;
            ranges.entry(x.table).or_default().push(x);
        }
    }
    let (_, paths) = worksheets(book)?;
    for (id, path) in tables.iter().zip(&paths) {
        let Some(selected) = ranges.remove(id) else {
            continue;
        };
        let (Object::Table(old), Object::Table(new)) = (before.object(*id)?, after.object(*id)?)
        else {
            return Err(Error::Unrepresentable);
        };
        let mut changed = BTreeSet::new();
        for range in selected {
            for r in range.first_row..range.first_row + range.row_count {
                for c in range.first_column..range.first_column + range.column_count {
                    if let Some(cell) = new.cell(r, c)
                        && !cell.text.is_empty()
                        && old.cell(r, c) != Some(cell)
                    {
                        changed.insert((r, c));
                    }
                }
            }
        }
        if !changed.is_empty() {
            let text = convert(out.text(path)?, book.class.sheet(), &mut changed)?;
            out.set(path, text)?;
        }
    }
    if !ranges.is_empty() {
        return Err(Error::InvalidRange);
    }
    Ok(())
}

fn convert(source: &str, ns: &str, changed: &mut BTreeSet<(u32, u32)>) -> Result<String> {
    let blocks = Blocks::split(source, List::Rows)?;
    let frame = blocks.frame();
    let doc = blocks.parse(&frame)?;
    let worksheet = root(&doc, ns, "worksheet")?;
    let mut edits = Edits::default();
    let wanted: BTreeSet<u32> = changed.iter().map(|&(r, _)| r).collect();
    let touched = |rows: Range<u32>| wanted.iter().any(|r| rows.contains(r));
    blocks.edit(worksheet, &mut edits, touched, |block, edits| {
        convert_rows(block, ns, changed, edits)
    })?;
    if !changed.is_empty() {
        return Err(Error::Unrepresentable);
    }
    edits.apply(source)
}

fn convert_rows(
    block: Rows<'_, '_>,
    ns: &str,
    changed: &mut BTreeSet<(u32, u32)>,
    edits: &mut Edits,
) -> Result<u32> {
    let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut next = block.first;
    for row in rows_from(data, block.first) {
        let (r, row) = row?;
        next = r + 1;
        for cell in cells(row, r) {
            let (c, cell) = cell?;
            if !changed.remove(&(r, c)) {
                continue;
            }
            match cell.attribute("t") {
                None | Some("n") => continue,
                Some("inlineStr") => {}
                _ => return Err(Error::Unrepresentable),
            }
            let item = editable_value(cell, &[])?.ok_or(Error::InvalidXml)?;
            if item.parent() != Some(cell) {
                return Err(Error::Unrepresentable);
            }
            let text = child(item, "t")?
                .and_then(|t| t.text())
                .ok_or(Error::InvalidXml)?;
            let text = text.trim();
            // Other texts stay, and charts take them as zero.
            if !text.parse::<f64>().is_ok_and(f64::is_finite) {
                continue;
            }
            let kind = cell.attribute_node("t").ok_or(Error::InvalidXml)?;
            edits.replace(kind.range_value(), "n".into());
            edits.replace(item.range(), format!(r#"<v xmlns="{ns}">{text}</v>"#));
        }
    }
    Ok(next)
}
