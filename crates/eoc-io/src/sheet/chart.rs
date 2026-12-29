use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellRange, Chart, ChartKind, Model, Object, ObjectId};

use super::{cells, child, root, rows, strings::editable_value, worksheets};
use crate::{
    Error, Parts, Result,
    opc::Opc,
    xml::{Edits, parse},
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
    let doc = parse(source)?;
    let worksheet = root(&doc, ns, "worksheet")?;
    let data = child(worksheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    for row in rows(data) {
        let (r, row) = row?;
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
            let number = text.parse::<f64>().map_err(|_| Error::Unrepresentable)?;
            if !number.is_finite() {
                return Err(Error::Unrepresentable);
            }
            let kind = cell.attribute_node("t").ok_or(Error::InvalidXml)?;
            edits.replace(kind.range_value(), "n".into());
            edits.replace(item.range(), format!(r#"<v xmlns="{ns}">{text}</v>"#));
        }
    }
    if !changed.is_empty() {
        return Err(Error::Unrepresentable);
    }
    edits.apply(source)
}
