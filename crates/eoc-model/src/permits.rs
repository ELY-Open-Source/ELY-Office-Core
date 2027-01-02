//! What the protection of a worksheet allows with its cells, as Excel 16.0.20625 answers it. A change is judged by what
//! differs afterwards, so every way of editing meets the same rule.
use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;

use crate::{
    CellAddress, CellValue, ChangeSet, DiagnosticKind, EditTarget, Location, Model, ModelError,
    Object, ObjectId, RuleKind, SheetLink, SheetProtection, Table, WorksheetGrid, workbook::denied,
};

/// Beyond this many cells a change of contents and formats together is refused on a protected worksheet.
const MOST: usize = 65_536;

/// The formula without its references, which follow cells that move.
fn skeleton(formula: &str) -> String {
    let mut rest = String::new();
    let mut chars = formula.chars().peekable();
    let (mut text, mut word) = (false, String::new());
    let settle = |word: &mut String, next: Option<char>, rest: &mut String| {
        let cell = word.contains('#')
            || word.contains(['$', '!'])
            || word.starts_with(|c: char| c.is_ascii_alphabetic())
                && word.ends_with(|c: char| c.is_ascii_digit());
        if !cell || next == Some('(') {
            rest.push_str(word);
        } else {
            rest.push('\u{1}');
        }
        word.clear();
    };
    while let Some(c) = chars.next() {
        if text {
            rest.push(c);
            text = c != '"';
        } else if c == '\'' {
            // The name of a worksheet in quotes.
            word.push('!');
            while let Some(c) = chars.next() {
                if c == '\'' && chars.next_if_eq(&'\'').is_none() {
                    break;
                }
            }
        } else if c.is_alphanumeric() || matches!(c, '$' | '!' | '#' | '_' | '.') {
            word.push(c);
        } else {
            if !word.is_empty() {
                settle(&mut word, Some(c), &mut rest);
            }
            text = c == '"';
            rest.push(c);
        }
    }
    if !word.is_empty() {
        settle(&mut word, None, &mut rest);
    }
    rest
}

fn follows(before: &CellValue, after: &CellValue) -> bool {
    matches!((before, after), (CellValue::Formula(a), CellValue::Formula(b)) if skeleton(a) == skeleton(b))
}

impl Model {
    fn is_guarded(&self, id: ObjectId) -> bool {
        self.sheet(id)
            .is_some_and(|sheet| sheet.protection != SheetProtection::None)
    }

    /// Whether the protection of its worksheet keeps the contents of this cell.
    fn is_kept(&self, cell: CellAddress) -> bool {
        let covers = |location: &Location| match location {
            Location::Object(id) => *id == cell.table,
            Location::Cells(area) => {
                (area.first_row..area.first_row + area.row_count).contains(&cell.row)
                    && (area.first_column..area.first_column + area.column_count)
                        .contains(&cell.column)
            }
            _ => false,
        };
        self.check_locked_cell(cell).is_err()
            || self
                .issues
                .get(&Some(cell.table))
                .into_iter()
                .flatten()
                .any(|issue| {
                    issue.kind == DiagnosticKind::ProtectedRegion && covers(&issue.location)
                })
    }

    /// Whether the formats of this cell may change. A protected worksheet decides it for all its cells alike.
    pub fn check_cell_format(&self, cell: CellAddress) -> Result<(), ModelError> {
        if !self.is_guarded(cell.table) {
            return self.check_edit_target(EditTarget::Cell(cell));
        }
        self.check_formats(cell.table)
    }

    pub fn check_formats(&self, id: ObjectId) -> Result<(), ModelError> {
        if !self.is_guarded(id) {
            return self.check_edit_target(EditTarget::Object(id));
        }
        if !self.sheet_permissions(id).format_cells {
            return Err(denied(id));
        }
        Ok(())
    }

    fn formats_differ(a: &Table, b: &Table, row: u32, column: u32) -> bool {
        let style = |table: &Table| table.cell(row, column).and_then(|cell| cell.style);
        style(a) != style(b) || a.number_format(row, column) != b.number_format(row, column)
    }

    /// Whether a change gives a cell another format and keeps its contents, which a protected worksheet refuses.
    pub(crate) fn only_formats(&self, after: &Self, changes: &ChangeSet, id: ObjectId) -> bool {
        let (Ok(Object::Table(a)), Ok(Object::Table(b))) = (self.object(id), after.object(id))
        else {
            return false;
        };
        self.is_guarded(id)
            && !self.sheet_permissions(id).format_cells
            && changes.table_cells(id).any(|cell| {
                let (row, column) = (cell.row, cell.column);
                a.same_value(b, row, column) && Self::formats_differ(a, b, row, column)
            })
    }

    /// What may come along with new contents. Merged cells arrive with a fill where formats are allowed, and conditional
    /// formats count as formats. A link goes with the old contents, and arrives where links are allowed too.
    fn permits_company(&self, a: &Table, b: &Table, id: ObjectId, open: &[(u32, u32)]) -> bool {
        let same_links = a.links() == b.links();
        if a.merged == b.merged && a.annotations() == b.annotations() && same_links {
            return true;
        }
        let open: HashSet<_> = open.iter().copied().collect();
        let permissions = self.sheet_permissions(id);
        let formats = permissions.format_cells;
        // A merge or a link of a file can cover the whole worksheet, so all of them together have one limit.
        let left = Cell::new(MOST.max(open.len()) as u64);
        let all = |rows: &Range<u32>, columns: &Range<u32>, test: &dyn Fn((u32, u32)) -> bool| {
            let size = u64::from(rows.end - rows.start) * u64::from(columns.end - columns.start);
            let Some(rest) = left.get().checked_sub(size) else {
                return false;
            };
            left.set(rest);
            let mut cells = rows
                .clone()
                .flat_map(|row| columns.clone().map(move |column| (row, column)));
            cells.all(|at| {
                #[cfg(test)]
                tests::LOOKED_AT.set(tests::LOOKED_AT.get() + 1);
                test(at)
            })
        };
        let free = |(row, column)| {
            !self.is_kept(CellAddress {
                table: id,
                row,
                column,
            })
        };
        let spans = |table: &Table, at: (u32, u32)| {
            table
                .cell(at.0, at.1)
                .map_or((1, 1), |cell| (cell.row_span, cell.column_span))
        };
        if a.merged != b.merged {
            let stays = a.merged.iter().all(|&at| spans(a, at) == spans(b, at));
            let arrives = b.merged.iter().all(|&at| {
                let (height, width) = spans(b, at);
                spans(a, at) == (height, width)
                    || open.contains(&at)
                        && all(&(at.0..at.0 + height), &(at.1..at.1 + width), &free)
            });
            if !(formats && stays && arrives) {
                return false;
            }
        }
        if a.annotations() != b.annotations() {
            let others = |table: &Table| {
                let rules = table.annotations().rules.iter();
                let rules = rules.filter(|rule| rule.kind != RuleKind::ConditionalFormat);
                rules.cloned().collect::<Vec<_>>()
            };
            if !formats
                || a.annotations().sparklines != b.annotations().sparklines
                || others(a) != others(b)
            {
                return false;
            }
        }
        if same_links {
            return true;
        }
        let links = permissions.insert_links;
        let [before, after] =
            [a, b].map(|table| table.links().iter().collect::<HashSet<&SheetLink>>());
        let gone = |at| open.contains(&at) || links && free(at);
        before
            .difference(&after)
            .all(|link| all(&link.rows, &link.columns, &gone))
            && after
                .difference(&before)
                .all(|link| links && all(&link.rows, &link.columns, &free))
    }

    /// Contents change in open cells only, and bring their formats and locks along. Formats alone need the permission,
    /// which covers locked cells too. A formula in a locked cell follows its references.
    pub(crate) fn permits_cells(&self, after: &Self, changes: &ChangeSet, id: ObjectId) -> bool {
        let (Ok(Object::Table(a)), Ok(Object::Table(b))) = (self.object(id), after.object(id))
        else {
            return false;
        };
        // Without a change the question is whether the cells may take one.
        if std::ptr::eq(self, after) || !self.is_guarded(id) {
            return false;
        }
        let Some(columns) = a.changed_columns(b).filter(|own| a.same_but_cells(b, own)) else {
            return false;
        };
        // The formula of a table column belongs to all its cells.
        let locked = columns.iter().any(|(rows, column)| {
            let mut cells = rows.clone().map(|row| CellAddress {
                table: id,
                row,
                column: *column,
            });
            cells.any(|cell| self.is_kept(cell))
        });
        if locked {
            return false;
        }
        let formats = self.sheet_permissions(id).format_cells;
        let mut open = Vec::new();
        for cell in changes.table_cells(id) {
            let (row, column) = (cell.row, cell.column);
            if a.same_value(b, row, column) {
                if !formats && Self::formats_differ(a, b, row, column) {
                    return false;
                }
            } else if !self.is_kept(cell) {
                open.push((row, column));
            } else if !follows(&a.value(row, column), &b.value(row, column)) {
                return false;
            }
        }
        if !self.permits_company(a, b, id, &open) {
            return false;
        }
        if a.grid() == b.grid() {
            return true;
        }
        let plain = WorksheetGrid::default();
        let (old, new) = (a.grid().unwrap_or(&plain), b.grid().unwrap_or(&plain));
        open.len() <= MOST && old.same_outside(new, &open, formats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, SheetPermissions, Worksheet};

    thread_local! {
        /// The cells of merges and links that were looked at one by one.
        pub(super) static LOOKED_AT: Cell<usize> = const { Cell::new(0) };
    }

    const ROWS: u32 = 1_048_576;
    const COLUMNS: u32 = 16_384;

    fn link(rows: Range<u32>, columns: Range<u32>, place: &str) -> SheetLink {
        SheetLink {
            rows,
            columns,
            address: None,
            location: Some(place.into()),
            tooltip: None,
            display: None,
            origin: None,
        }
    }

    /// Writes into A1 of a protected worksheet with open cells and gives it other links. Returns whether that is allowed
    /// and how many cells of links were looked at.
    fn relinked(
        before: Vec<SheetLink>,
        after: Vec<SheetLink>,
        insert_links: bool,
    ) -> (bool, usize) {
        let mut table = Table::new(ROWS, COLUMNS).unwrap();
        let grid = table.grid_mut();
        grid.set_locked(0..ROWS, 0..COLUMNS, false).unwrap();
        table.set_links(before).unwrap();
        let mut model = Model::default();
        let id = model.insert(Object::Table(table.clone())).unwrap();
        let sheet = Worksheet {
            name: "1".into(),
            visibility: Default::default(),
            protection: SheetProtection::Locked,
        };
        model.set_sheet(id, sheet).unwrap();
        let permissions = SheetPermissions {
            format_cells: true,
            insert_links,
            ..SheetPermissions::default()
        };
        model.set_sheet_permissions(id, permissions).unwrap();
        let document = Document::new(model).unwrap();
        let version = document.snapshot().unwrap().version();
        table.set_value(0, 0, CellValue::Number(1.0)).unwrap();
        table.set_links(after).unwrap();
        LOOKED_AT.set(0);
        let result = document.edit(version, |tx| tx.replace(id, Object::Table(table)));
        (result.is_ok(), LOOKED_AT.get())
    }

    #[test]
    fn links_over_whole_columns_are_not_looked_at_cell_by_cell() {
        let first = || link(0..1, 0..1, "B1");
        let columns = || link(0..ROWS, 1..COLUMNS, "B2");
        let sheet = || link(0..ROWS, 0..COLUMNS, "B3");
        // A large link that nobody touches costs nothing, and the one of the written cell goes.
        for insert_links in [false, true] {
            let kept = relinked(vec![columns(), first()], vec![columns()], insert_links);
            assert_eq!(kept, (true, 1));
        }
        assert_eq!(relinked(vec![], vec![first()], true), (true, 1));
        assert_eq!(relinked(vec![], vec![first()], false), (false, 0));
        // Large ones may neither arrive nor go, and that is known without a walk.
        for (before, after) in [
            (vec![], vec![sheet()]),
            (vec![sheet()], vec![]),
            (vec![columns()], vec![sheet()]),
        ] {
            assert_eq!(relinked(before, after, true), (false, 0));
        }
    }

    #[test]
    fn many_links_share_one_limit() {
        let cells = |count: u32| (0..count).map(|row| link(row..row + 1, 2..3, "B1"));
        let all: Vec<_> = cells(10_000).collect();
        assert_eq!(relinked(all.clone(), all.clone(), true), (true, 0));
        assert_eq!(relinked(vec![], all, true), (true, 10_000));
        // Each of these is small enough alone.
        let wide = (0..10_000).map(|row| link(row..row + 1, 0..COLUMNS, "B1"));
        let (taken, looked_at) = relinked(vec![], wide.collect(), true);
        assert!(!taken && looked_at <= MOST, "{looked_at}");
    }

    #[test]
    fn a_formula_follows_moved_cells_but_takes_no_other_change() {
        let formula = |text: &str| CellValue::Formula(text.into());
        for (before, after, expected) in [
            ("=A1+100", "=B2+100", true),
            ("=SUM(A1:B4)*2", "=SUM(A1:C4)*2", true),
            ("=A1&\"A1\"", "=Free!C1&\"A1\"", true),
            ("='My S'!A1", "=#REF!", true),
            ("=A1+100", "=A1+101", false),
            ("=A1+100", "=A1-100", false),
            ("=SUM(A1)", "=MAX(A1)", false),
            ("=LOG10(A1)", "=LOG2(A1)", false),
            ("=A1&\"A1\"", "=A1&\"B1\"", false),
            ("=Rate*2", "=Price*2", false),
        ] {
            assert_eq!(
                follows(&formula(before), &formula(after)),
                expected,
                "{before} {after}"
            );
        }
        assert!(!follows(&formula("=A1"), &CellValue::Number(1.0)));
    }
}
