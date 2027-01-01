//! Whole blocks of rows in a new order.
use std::ops::Range;
use std::sync::Arc;

use perennial::OrdMap;
use perennial::ordmap::DiffItem;

use super::{BLOCK_ROWS, Block, CellKind, Cells, Data, Entry, KINDS, Key, Marks};
use crate::{ModelError, StyleId, Table};

/// Where a formula of a moved row gets its text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlacedFormula {
    /// The cell at the destination already holds this formula.
    Destination,
    Text(String),
}

/// Formula cell in its old row, and its new row.
#[derive(Clone, Copy, Debug)]
pub struct MovedFormula<'a> {
    pub source: &'a str,
    pub column: u32,
    pub from: u32,
    pub to: u32,
}

impl Block {
    fn sorted(entries: Vec<(Key, Entry)>) -> Self {
        let mut marks: Vec<Marks> = Vec::new();
        for ((row, column), entry) in &entries {
            let at = marks
                .binary_search_by_key(column, |m| m.column)
                .unwrap_or_else(|at| {
                    let kinds = [0; KINDS];
                    marks.insert(
                        at,
                        Marks {
                            column: *column,
                            kinds,
                            formatted: 0,
                        },
                    );
                    at
                });
            let bit = 1 << (row % BLOCK_ROWS);
            marks[at].kinds[entry.data.kind() as usize] |= bit;
            if entry.cell.style.is_some() || entry.number_format.is_some() {
                marks[at].formatted |= bit;
            }
        }
        Self {
            entries: entries.into_iter().collect::<OrdMap<_, _>>(),
            marks,
        }
    }
}

impl Cells {
    /// Changed cells of each differing block: its first row, a column and the changed rows.
    pub(crate) fn changed_rows<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl Iterator<Item = (u32, u32, u64)> + 'a {
        self.blocks.diff(&other.blocks).flat_map(|change| {
            let (index, columns) = match change {
                DiffItem::Add(&index, block) | DiffItem::Remove(&index, block) => {
                    let held =
                        |m: &Marks| (m.column, m.filled() | m.kinds[CellKind::Blank as usize]);
                    (index, block.marks.iter().map(held).collect())
                }
                DiffItem::Update {
                    old: (&index, a),
                    new: (_, b),
                } => {
                    let mut columns: Vec<(u32, u64)> = Vec::new();
                    for change in a.entries.diff(&b.entries) {
                        let (row, column) = crate::changes::changed_key(change);
                        let at = columns
                            .binary_search_by_key(&column, |c| c.0)
                            .unwrap_or_else(|at| {
                                columns.insert(at, (column, 0));
                                at
                            });
                        columns[at].1 |= 1 << (row % BLOCK_ROWS);
                    }
                    (index, columns)
                }
            };
            columns
                .into_iter()
                .map(move |(column, rows)| (index * BLOCK_ROWS, column, rows))
        })
    }

    /// Styles of changed cells. Blocks without any format are passed over.
    pub(crate) fn changed_styles<'a>(
        &'a self,
        other: &'a Self,
    ) -> impl Iterator<Item = StyleId> + 'a {
        self.blocks.diff(&other.blocks).flat_map(move |change| {
            let block = match change {
                DiffItem::Add(&index, block)
                | DiffItem::Update {
                    new: (&index, block),
                    ..
                } => Some((index, block)),
                DiffItem::Remove(..) => None,
            };
            block.into_iter().flat_map(move |(index, block)| {
                block
                    .marked(index, 0..u32::MAX, |m| m.formatted)
                    .filter_map(move |key| {
                        let style = block.entries.get(&key)?.cell.style?;
                        (self.get(&key).and_then(|c| c.style) != Some(style)).then_some(style)
                    })
            })
        })
    }
}

/// Destination rows and the old row that the first of them holds, in destination order.
type Moves<'a> = &'a [(Range<u32>, u32)];

struct Mover<'a, F> {
    old: &'a Table,
    columns: Range<u32>,
    // Every row of the area inherits the same codes, so inheriting cells keep inheriting.
    uniform_codes: bool,
    place: F,
}

impl<F: FnMut(MovedFormula<'_>) -> Result<PlacedFormula, ModelError>> Mover<'_, F> {
    fn block(&self, row: u32) -> Option<&Block> {
        self.old.cells.blocks.get(&(row / BLOCK_ROWS))
    }

    fn inherited(&self, row: u32, column: u32) -> Option<&str> {
        self.old.grid()?.number_format(row, column)
    }

    fn moved(
        &mut self,
        entry: &Entry,
        column: u32,
        from: u32,
        to: u32,
    ) -> Result<Entry, ModelError> {
        let mut next = entry.clone();
        if let Data::Formula(source) = &entry.data {
            next.cell.text.clear();
            let placed = (self.place)(MovedFormula {
                source,
                column,
                from,
                to,
            })?;
            next.data = match placed {
                PlacedFormula::Text(text) => Data::Formula(text.into()),
                PlacedFormula::Destination => match self.old.cells.data(&(to, column)) {
                    Some(data @ Data::Formula(_)) => data.clone(),
                    _ => return Err(ModelError::InvalidFormula),
                },
            };
        }
        if !self.uniform_codes
            && next.number_format.is_none()
            && let Some(code) = self.inherited(from, column)
            && self.inherited(to, column) != Some(code)
        {
            next.number_format = Some(Arc::from(code));
        }
        Ok(next)
    }

    fn row(&mut self, from: u32, to: u32, out: &mut Vec<(Key, Entry)>) -> Result<(), ModelError> {
        let old = self.old;
        let Range { start, end } = self.columns;
        let copy = |row: u32, columns: Range<u32>| {
            old.cells
                .blocks
                .get(&(row / BLOCK_ROWS))
                .into_iter()
                .flat_map(move |b| b.entries.range((row, columns.start)..(row, columns.end)))
        };
        if from == to {
            out.extend(copy(to, 0..u32::MAX).map(|(&key, entry)| (key, entry.clone())));
            return Ok(());
        }
        out.extend(copy(to, 0..start).map(|(&key, entry)| (key, entry.clone())));
        for (&(_, column), entry) in copy(from, start..end) {
            let entry = self.moved(entry, column, from, to)?;
            out.push(((to, column), entry));
        }
        out.extend(copy(to, end..u32::MAX).map(|(&key, entry)| (key, entry.clone())));
        Ok(())
    }
}

impl Table {
    /// Moves rows of the given columns. The moves cover the area once in destination order.
    /// Merged cells must move whole, and the caller projects formula groups and formats.
    /// Returns how many 64-row blocks were written.
    pub fn reorder_rows(
        &mut self,
        columns: Range<u32>,
        moves: Moves<'_>,
        place: impl FnMut(MovedFormula<'_>) -> Result<PlacedFormula, ModelError>,
    ) -> Result<usize, ModelError> {
        let (Some(first), Some(last)) = (moves.first(), moves.last()) else {
            return Ok(0);
        };
        let rows = first.0.start..last.0.end;
        if rows.end > self.rows
            || columns.end > self.columns
            || self.formulas.is_some()
            || self.layout.is_some()
        {
            return Err(ModelError::InvalidLocation);
        }
        let old = self.clone();
        let uniform_codes = old
            .grid()
            .is_none_or(|grid| !grid.number_formats_differ(&rows, &columns));
        let mut mover = Mover {
            old: &old,
            columns: columns.clone(),
            uniform_codes,
            place,
        };
        let mut written = 0;
        let mut next = 0;
        let mut cleared = Vec::new();
        for index in rows.start / BLOCK_ROWS..=(rows.end - 1) / BLOCK_ROWS {
            let base = index * BLOCK_ROWS;
            let span = rows.start.max(base)..rows.end.min(base.saturating_add(BLOCK_ROWS));
            while moves[next].0.end <= span.start {
                next += 1;
            }
            let parts = || {
                moves[next..]
                    .iter()
                    .take_while(|(to, _)| to.start < span.end)
            };
            let still = parts().all(|(to, from)| to.start == *from);
            let empty = mover.block(base).is_none()
                && parts().all(|(to, from)| {
                    let source = from + span.start.max(to.start) - to.start
                        ..from + span.end.min(to.end) - to.start;
                    (source.start / BLOCK_ROWS..=(source.end - 1) / BLOCK_ROWS)
                        .all(|block| !old.cells.blocks.contains_key(&block))
                });
            if still || empty {
                continue;
            }
            let mut entries = Vec::new();
            for row in base..span.start {
                mover.row(row, row, &mut entries)?;
            }
            for (to, from) in parts() {
                for row in span.start.max(to.start)..span.end.min(to.end) {
                    mover.row(from + (row - to.start), row, &mut entries)?;
                }
            }
            for row in span.end..base.saturating_add(BLOCK_ROWS) {
                mover.row(row, row, &mut entries)?;
            }
            if !uniform_codes {
                cleared.extend(entries.iter().filter_map(|((row, column), entry)| {
                    let moved = span.contains(row) && columns.contains(column);
                    (moved && entry.number_format.is_none()).then_some((*row, *column))
                }));
            }
            if entries.is_empty() {
                self.cells.blocks.remove(&index);
                written += 1;
                continue;
            }
            let block = Block::sorted(entries);
            if old.cells.blocks.get(&index) != Some(&block) {
                self.cells.blocks.insert(index, block);
                written += 1;
            }
        }
        // A cell without a code must not take the code of the row it moved to.
        for (row, column) in cleared {
            let source = source_row(moves, row);
            if mover.inherited(source, column).is_none() && mover.inherited(row, column).is_some() {
                self.grid_mut()
                    .set_number_format(row..row + 1, column..column + 1, None)
                    .map_err(|_| ModelError::ResourceLimit)?;
            }
        }
        let merged: Vec<_> = old
            .merged
            .range((rows.start, 0)..(rows.end, 0))
            .filter(|(_, column)| columns.contains(column))
            .copied()
            .collect();
        if !merged.is_empty() {
            let mut targets: Vec<_> = moves
                .iter()
                .map(|(to, from)| (*from..from + (to.end - to.start), to.start))
                .collect();
            targets.sort_unstable_by_key(|(from, _)| from.start);
            for key in &merged {
                self.merged.remove(key);
            }
            for (row, column) in merged {
                let at = targets.partition_point(|(from, _)| from.end <= row);
                let (from, to) = &targets[at];
                self.merged.insert((to + (row - from.start), column));
            }
        }
        Ok(written)
    }
}

fn source_row(moves: Moves<'_>, row: u32) -> u32 {
    let (to, from) = &moves[moves.partition_point(|(to, _)| to.end <= row)];
    from + (row - to.start)
}
