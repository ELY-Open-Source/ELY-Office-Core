use std::collections::{BTreeMap, BTreeSet, HashSet};

use eoc_model::{
    Cell, CellAddress, CellLayout, EditTarget, Model, ModelError, ObjectId, Snapshot, Table,
    TableLayout, tasks,
};

use super::{
    Difference, DifferenceKind, DifferenceSite, Pairs,
    blocks::{self, List},
    objects::same_style,
    text,
};

type Address = (u32, u32);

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

/// Where rows and columns went, if the blocks of every cell agree on it and the order is kept.
fn tracks(after: &Model, id: ObjectId, table: &Table) -> Option<[BTreeMap<u32, u32>; 2]> {
    let mut rows = BTreeMap::new();
    let mut columns = BTreeMap::new();
    for ((row, column), story) in table.stories() {
        let mut cells = story.iter().filter_map(|&block| after.cell_of(block));
        let Some(cell) = cells.find(|cell| cell.table == id) else {
            continue;
        };
        if *rows.entry(row).or_insert(cell.row) != cell.row
            || *columns.entry(column).or_insert(cell.column) != cell.column
        {
            return None;
        }
    }
    let rising = |map: &BTreeMap<u32, u32>| map.values().is_sorted_by(|a, b| a < b);
    (rising(&rows) && rising(&columns)).then_some([rows, columns])
}

/// Cells to compare with each other. After an insertion or deletion the blocks tell them apart.
fn partners(
    before: &Snapshot,
    after: &Snapshot,
    (old, left): (&DifferenceSite, &Table),
    (new, right): (&DifferenceSite, &Table),
) -> Vec<(Option<Address>, Option<Address>)> {
    let id = old.target.object();
    if before.version().document == after.version().document
        && id == new.target.object()
        && (left.rows() != right.rows() || left.columns() != right.columns())
        && left.has_stories()
        && right.has_stories()
        && let Some([rows, columns]) = tracks(after.model(), id, left)
    {
        let mut free: BTreeSet<_> = right.stories().map(|(at, _)| at).collect();
        let mut cells = Vec::new();
        for (at, _) in left.stories() {
            let other = rows.get(&at.0).copied().zip(columns.get(&at.1).copied());
            cells.push((Some(at), other.filter(|other| free.remove(other))));
        }
        cells.extend(free.into_iter().map(|at| (None, Some(at))));
        cells.sort_by_key(|&(first, second)| second.or(first));
        return cells;
    }
    let keys = |table: &Table| -> Vec<Address> {
        let layouts = table.document_layout().into_iter();
        let layouts = layouts.flat_map(|layout| layout.cells.keys().copied());
        table.cells().map(|(at, _)| at).chain(layouts).collect()
    };
    let all: BTreeSet<_> = keys(left).into_iter().chain(keys(right)).collect();
    let anchor = |table: &Table, at: Address| table.is_anchor(at.0, at.1).then_some(at);
    all.into_iter()
        .map(|at| (anchor(left, at), anchor(right, at)))
        .collect()
}

pub(super) fn compare(
    before: &Snapshot,
    after: &Snapshot,
    old: (&DifferenceSite, &Table),
    new: (&DifferenceSite, &Table),
    pairs: &Pairs,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    walk(before, after, old, new, pairs, result, &mut HashSet::new())
}

fn walk(
    before: &Snapshot,
    after: &Snapshot,
    (old, left): (&DifferenceSite, &Table),
    (new, right): (&DifferenceSite, &Table),
    pairs: &Pairs,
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
        || a.alignment != b.alignment
        || a.indent != b.indent
        || a.lines != b.lines
        || a.widths != b.widths
        || a.rows != b.rows
    {
        result.push(Difference::both(
            DifferenceKind::Formatting,
            old.clone(),
            new.clone(),
        ));
    }
    let empty = Cell::default();
    let blank = CellLayout::default();
    for (from, to) in partners(before, after, (old, left), (new, right)) {
        tasks::checkpoint()?;
        let site = |table, at: Address| location(table, at.0, at.1);
        let (Some(from), Some(to)) = (from, to) else {
            result.push(Difference {
                kind: DifferenceKind::Structure,
                before: from.map(|at| site(old, at)),
                after: to.map(|at| site(new, at)),
            });
            let gone = from.map_or(&[][..], |at| left.story(at.0, at.1));
            let made = to.map_or(&[][..], |at| right.story(at.0, at.1));
            let gone = List::objects(before, gone);
            blocks::cells(&gone, &List::objects(after, made), pairs, result)?;
            continue;
        };
        let (x, y) = (site(old, from), site(new, to));
        let first = left.cell(from.0, from.1).unwrap_or(&empty);
        let second = right.cell(to.0, to.1).unwrap_or(&empty);
        let l = a.cells.get(&from).unwrap_or(&blank);
        let r = b.cells.get(&to).unwrap_or(&blank);
        let plain = l.story.is_empty() && r.story.is_empty();
        // The blocks of a cell hold the style that a plain cell has for all its text.
        let mixed = l.story.is_empty() != r.story.is_empty();
        if first.row_span != second.row_span
            || first.column_span != second.column_span
            || plain
                && !l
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
            || !mixed && !same_style(before.model(), after.model(), first.style, second.style)?
        {
            result.push(Difference::both(
                DifferenceKind::Formatting,
                x.clone(),
                y.clone(),
            ));
        }
        if !plain {
            let old = List::cell(before, &x, left, from);
            blocks::cells(&old, &List::cell(after, &y, right, to), pairs, result)?;
            continue;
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
                pairs,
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
