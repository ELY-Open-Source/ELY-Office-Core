//! Hyperlinks after rows, columns or cells move. What happens to each was asked of Excel.
use eoc_model::{CellRange, Model, ObjectId, SheetLink};

use super::{Change, Result, Tables, error, intersection, pending, table, translated};

fn area(table: ObjectId, link: &SheetLink) -> CellRange {
    CellRange {
        table,
        first_row: link.rows.start,
        first_column: link.columns.start,
        row_count: link.rows.end - link.rows.start,
        column_count: link.columns.end - link.columns.start,
    }
}

fn over(link: &SheetLink, area: CellRange) -> SheetLink {
    SheetLink {
        rows: area.first_row..area.first_row + area.row_count,
        columns: area.first_column..area.first_column + area.column_count,
        ..link.clone()
    }
}

impl Change<'_> {
    fn kept_links(self, model: &Model, id: ObjectId) -> Result<Vec<SheetLink>> {
        let mut links = Vec::new();
        let source = table(model, id)?;
        for link in source.links() {
            let covered = area(id, link);
            let within = |range| intersection(covered, range) == Some(covered);
            let place = match self {
                Self::Structure { .. } => {
                    let first = CellRange {
                        row_count: 1,
                        column_count: 1,
                        ..covered
                    };
                    let merged = source
                        .cell(covered.first_row, covered.first_column)
                        .is_some_and(|cell| (cell.row_span, cell.column_span) != (1, 1));
                    // Excel drops the link of a merged area with the track that holds its first cell.
                    if merged && self.reference(first)?.is_none() {
                        None
                    } else {
                        self.reference(covered)?
                    }
                }
                // Cells that arrive replace what was there. An area that moves only in part stays.
                Self::Transfer { from, to, copy } => {
                    (!within(to) && (copy || !within(from))).then_some(covered)
                }
                Self::Swap(swap) => Some(swap.whole(covered).unwrap_or(covered)),
                Self::Rows { range, order } => Some(if covered.row_count == 1 && within(range) {
                    CellRange {
                        first_row: order.target(covered.first_row),
                        ..covered
                    }
                } else {
                    covered
                }),
            };
            links.extend(place.map(|place| over(link, place)));
        }
        Ok(links)
    }

    pub(super) fn links(self, model: &Model, plans: &mut Tables) -> Result<()> {
        let sheets = match self {
            Self::Structure { sheet, .. } => [sheet, sheet],
            Self::Transfer { from, to, .. } => [from.table, to.table],
            Self::Rows { range, .. } => [range.table, range.table],
            Self::Swap(swap) => [swap.range.table, swap.range.table],
        };
        for (index, &id) in sheets.iter().enumerate() {
            if index == 1 && sheets[0] == id || model.sheet(id).is_none() {
                continue;
            }
            let mut links = self.kept_links(model, id)?;
            if let Self::Transfer { from, to, copy } = self
                && to.table == id
            {
                for link in table(model, from.table)?.links() {
                    let covered = area(from.table, link);
                    let taken = intersection(covered, from).filter(|part| copy || *part == covered);
                    links.extend(taken.map(|part| over(link, translated(part, from, to))));
                }
            }
            // The sheet that the caller prepared has no links yet.
            let prepared = plans.get(&id).unwrap_or(table(model, id)?);
            if links != prepared.links() {
                pending(model, plans, id)?.set_links(links).map_err(error)?;
            }
        }
        Ok(())
    }
}
