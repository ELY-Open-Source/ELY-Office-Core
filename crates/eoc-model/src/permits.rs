//! What the protection of a worksheet allows with its cells, as Excel 16.0.20625 answers it. A change is judged by what
//! differs afterwards, so every way of editing meets the same rule.
use crate::{
    CellAddress, CellValue, ChangeSet, DiagnosticKind, EditTarget, Location, Model, ModelError,
    Object, ObjectId, SheetProtection, Table, WorksheetGrid, workbook::denied,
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
