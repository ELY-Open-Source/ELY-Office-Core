use std::collections::{BTreeSet, HashSet};

use eoc_model::{
    Cell, CellAddress, CellLayout, EditTarget, ModelError, Snapshot, Table, TableLayout, tasks,
};

use super::{Difference, DifferenceKind, DifferenceSite, objects::same_style, text};

fn location(table: &DifferenceSite, row: u32, column: u32) -> DifferenceSite {
    let mut site = table.clone();
    if let Some((_, r, c)) = site.nested.last_mut() {
        *r = row;
        *c = column;
    } else {
        site.target = EditTarget::Cell(CellAddress {
            table: table.target.object(),
            row,
            column,
        });
    }
    site
}

fn format_equal(a: &CellLayout, b: &CellLayout) -> bool {
    a.horizontal == b.horizontal
        && a.line == b.line
        && a.vertical == b.vertical
        && a.direction == b.direction
        && a.fill == b.fill
        && a.borders == b.borders
}

pub(super) fn compare(
    before: &Snapshot,
    after: &Snapshot,
    old: (&DifferenceSite, &Table),
    new: (&DifferenceSite, &Table),
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    walk(before, after, old, new, result, &mut HashSet::new())
}

fn walk(
    before: &Snapshot,
    after: &Snapshot,
    (old, left): (&DifferenceSite, &Table),
    (new, right): (&DifferenceSite, &Table),
    result: &mut Vec<Difference>,
    equal: &mut HashSet<(*const Table, *const Table)>,
) -> Result<(), ModelError> {
    let pair = (std::ptr::from_ref(left), std::ptr::from_ref(right));
    if equal.contains(&pair) {
        return Ok(());
    }
    let initial = result.len();
    let empty_layout = TableLayout::default();
    let a = left.document_layout().unwrap_or(&empty_layout);
    let b = right.document_layout().unwrap_or(&empty_layout);
    if left.rows() != right.rows() || left.columns() != right.columns() {
        result.push(Difference::both(
            DifferenceKind::Structure,
            old.clone(),
            new.clone(),
        ));
    }
    if a.header_rows != b.header_rows
        || a.fixed != b.fixed
        || a.widths != b.widths
        || a.rows != b.rows
    {
        result.push(Difference::both(
            DifferenceKind::Formatting,
            old.clone(),
            new.clone(),
        ));
    }
    let addresses: BTreeSet<_> = left
        .cells()
        .map(|(k, _)| k)
        .chain(right.cells().map(|(k, _)| k))
        .chain(a.cells.keys().copied())
        .chain(b.cells.keys().copied())
        .collect();
    let empty = Cell::default();
    let blank = CellLayout::default();
    for key @ (row, column) in addresses {
        tasks::checkpoint()?;
        let x = location(old, row, column);
        let y = location(new, row, column);
        let in_first = left.is_anchor(row, column);
        let in_second = right.is_anchor(row, column);
        if !in_first || !in_second {
            result.push(Difference {
                kind: DifferenceKind::Structure,
                before: in_first.then_some(x),
                after: in_second.then_some(y),
            });
            continue;
        }
        let first = left.cell(row, column).unwrap_or(&empty);
        let second = right.cell(row, column).unwrap_or(&empty);
        let l = a.cells.get(&key).unwrap_or(&blank);
        let r = b.cells.get(&key).unwrap_or(&blank);
        if first.row_span != second.row_span
            || first.column_span != second.column_span
            || !l
                .nested
                .iter()
                .map(|(p, _)| p)
                .eq(r.nested.iter().map(|(p, _)| p))
        {
            result.push(Difference::both(
                DifferenceKind::Structure,
                x.clone(),
                y.clone(),
            ));
        }
        if !format_equal(l, r)
            || !same_style(before.model(), after.model(), first.style, second.style)?
        {
            result.push(Difference::both(
                DifferenceKind::Formatting,
                x.clone(),
                y.clone(),
            ));
        }
        if !first.text.is_empty() || !second.text.is_empty() {
            text::compare(before, after, &x, &y, result)?;
        }
        for (index, ((_, one), (_, two))) in l.nested.iter().zip(&r.nested).enumerate() {
            // A shared nested table may occur repeatedly. Bound the expanded output, not its input grid.
            if result.len() > (256 * 1024 * 1024) / size_of::<Difference>() {
                return Err(ModelError::ResourceLimit);
            }
            let mut old_child = x.clone();
            let mut new_child = y.clone();
            old_child.nested.push((index, 0, 0));
            new_child.nested.push((index, 0, 0));
            walk(
                before,
                after,
                (&old_child, one),
                (&new_child, two),
                result,
                equal,
            )?;
        }
    }
    if initial == result.len() {
        equal.insert(pair);
    }
    Ok(())
}
