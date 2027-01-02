//! The built-in styles of pivot tables. bench/office/excel_pivot_draw.ps1 lets Microsoft Excel
//! 16.0.20625 draw 30 pivot tables, which these rules reproduce cell by cell.
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use super::styled::{Rgb, StyleColor, StyleLine, StylePart, TableStyle, TableStyles, parse_styles};
use super::{Table, TableError};
use crate::{BorderLine, LineStyle};

static BUILT_IN: LazyLock<TableStyles> =
    LazyLock::new(|| parse_styles(include_str!("pivot_styles.tsv")));

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PivotLineKind {
    #[default]
    Data,
    Subtotal,
    Grand,
    Blank,
}

/// One row or column of the values, with the fields that it starts an item of.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PivotLine {
    pub kind: PivotLineKind,
    /// The outermost of these fields.
    pub level: u32,
    pub fields: u32,
}

impl PivotLine {
    fn starts(&self, field: u32) -> bool {
        self.kind == PivotLineKind::Data
            && (self.level..self.level.saturating_add(self.fields)).contains(&field)
    }
}

/// The lines of a report that one of its conditional formats compares a value with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotCount {
    /// Names the rule.
    pub priority: u32,
    /// A value is compared within its column and a group of rows. Otherwise with those beside it.
    pub by_rows: bool,
    /// The first row or column of the values.
    pub first: u32,
    /// None where it is not known what Excel compares.
    pub lines: Option<Vec<PivotLine>>,
}

impl PivotCount {
    /// The first line of the group: all before it that have the same outer items.
    pub fn group(&self, line: u32) -> Option<u32> {
        let lines = self.lines.as_ref()?;
        let at = line.checked_sub(self.first)? as usize;
        let own = lines.get(at)?;
        let outer = (own.level + own.fields).saturating_sub(1);
        let start = lines[..=at].iter().rposition(|line| line.level < outer);
        Some(self.first + start.unwrap_or(0) as u32)
    }
}

/// Where the labels of a row field stand.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PivotLabels {
    /// Counted from the first column of the report.
    pub column: u32,
    /// Labels stand beside their details instead of above them.
    pub tabular: bool,
}

/// The shape of a report with the name and the options of its style.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PivotLook {
    pub style: Arc<str>,
    /// The first cell below the page fields.
    pub first: (u32, u32),
    /// Rows of page fields, which end two rows above the first cell.
    pub page_rows: u32,
    /// The page fields in each of their columns, which have a label, a value and an empty cell.
    pub page_columns: Vec<u32>,
    /// Rows above the labels of the outermost column field.
    pub heading_row: u32,
    /// Rows above the values.
    pub header_rows: u32,
    /// Columns before the values.
    pub label_columns: u32,
    pub rows: Vec<PivotLine>,
    pub columns: Vec<PivotLine>,
    pub row_fields: Vec<PivotLabels>,
    pub column_fields: u32,
    pub row_headers: bool,
    pub column_headers: bool,
    pub row_stripes: bool,
    pub column_stripes: bool,
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

/// A part of the style that covers a cell, and the cells that it covers.
struct Part {
    element: usize,
    rows: Range<u32>,
    columns: Range<u32>,
}

const WHOLE: usize = 0;
const HEADER: usize = 1;
const GRAND: usize = 2;
const FIRST: usize = 3;
const LAST: usize = 4;
const ROW_STRIPE: usize = 5;
const COLUMN_STRIPE: usize = 7;
const CORNER: usize = 9;
const COLUMN_SUBTOTAL: usize = 13;
const ROW_SUBTOTAL: usize = 16;
const COLUMN_HEADING: usize = 20;
const ROW_HEADING: usize = 23;
const PAGE_LABEL: usize = 26;
const PAGE_VALUE: usize = 27;

/// The stripe of a row or column and what it covers, for two stripes that take turns.
fn stripe(data: &Range<u32>, index: u32, [first, second]: [u32; 2]) -> (usize, Range<u32>) {
    let (first, second) = (first.max(1), second.max(1));
    let start = index - (index - data.start) % (first + second);
    let (stripe, from, to) = if index < start + first {
        (0, start, start + first)
    } else {
        (1, start + first, start + first + second)
    };
    (stripe, from..to.min(data.end))
}

/// Styles tell three levels apart.
fn depth(level: u32) -> usize {
    level.min(2) as usize
}

impl PivotLook {
    /// How many of these page fields stand in each column.
    pub fn page_heights(count: u32, (rows, columns): (u32, u32), across: bool) -> Vec<u32> {
        let columns = columns.min(count);
        let height = |column: u32| {
            if across {
                (count - column).div_ceil(columns)
            } else {
                count.saturating_sub(column.saturating_mul(rows)).min(rows)
            }
        };
        (0..columns).map(height).collect()
    }

    /// All cells of the report with its page fields.
    pub fn rows_and_columns(&self) -> (Range<u32>, Range<u32>) {
        let (row, column) = self.first;
        let above = if self.page_rows > 0 {
            self.page_rows + 1
        } else {
            0
        };
        let rows = row.saturating_sub(above)
            ..row
                .saturating_add(self.header_rows)
                .saturating_add(self.rows.len() as u32);
        let columns = column
            ..column
                .saturating_add(self.label_columns)
                .saturating_add(self.columns.len() as u32);
        (rows, columns)
    }

    fn valid(&self, table: &Table) -> bool {
        let (rows, columns) = self.rows_and_columns();
        let most = u32::MAX as usize;
        self.rows.len() < most
            && self.columns.len() < most
            && (self.page_rows == 0 || self.first.0 > self.page_rows)
            && !rows.is_empty()
            && !columns.is_empty()
            && rows.end <= table.rows()
            && columns.end <= table.columns()
    }

    /// From the strongest to the weakest.
    fn parts(&self, (row, column): (u32, u32), bands: [u32; 4]) -> Vec<Part> {
        let [row_bands, column_bands] = [[bands[0], bands[1]], [bands[2], bands[3]]];
        let (first_row, first_column) = self.first;
        let (all_rows, columns) = self.rows_and_columns();
        let mut parts = Vec::new();
        let mut add = |element, rows, columns| {
            parts.push(Part {
                element,
                rows,
                columns,
            });
        };
        if row < first_row {
            // Each column of page fields is a block of its own, as tall as it has fields.
            let offset = column.wrapping_sub(first_column);
            let height = self.page_columns.get(offset as usize / 3).copied();
            let rows = all_rows.start..all_rows.start + height.unwrap_or(0);
            if rows.contains(&row) && offset % 3 < 2 {
                let first_column = column - offset % 3;
                let label = column == first_column;
                let element = if label { PAGE_LABEL } else { PAGE_VALUE };
                add(element, rows.clone(), column..column + 1);
                add(WHOLE, rows, first_column..first_column + 2);
            }
            return parts;
        }
        let rows = first_row..all_rows.end;
        if !rows.contains(&row) || !columns.contains(&column) {
            return parts;
        }
        let data = first_row + self.header_rows..rows.end;
        let values = first_column + self.label_columns..columns.end;
        let level_row = |level: u32| first_row + self.heading_row + level;
        if data.contains(&row) {
            self.row_parts(row, column, &data, &columns, &mut add);
        }
        if self.column_headers && row < data.start {
            let corner = first_row..data.start - 1;
            if corner.contains(&row) && column < values.start {
                add(CORNER, corner, first_column..values.start);
            }
            if values.contains(&column) {
                self.heading_parts(row, column, &values, level_row, &mut add);
            }
        }
        if self.column_headers && values.contains(&column) {
            self.column_parts(row, column, &values, rows.end, level_row, &mut add);
        }
        if self.column_headers && row < data.start {
            add(HEADER, first_row..data.start, columns.clone());
        }
        if self.row_headers && column < values.start {
            add(FIRST, rows.clone(), first_column..values.start);
        }
        if data.contains(&row) {
            if self.column_stripes && values.contains(&column) {
                let (stripe, covered) = stripe(&values, column, column_bands);
                add(COLUMN_STRIPE + stripe, data.clone(), covered);
            }
            if self.row_stripes {
                let (stripe, covered) = stripe(&data, row, row_bands);
                add(ROW_STRIPE + stripe, covered, columns.clone());
            }
        }
        add(WHOLE, rows, columns);
        parts
    }

    fn row_parts(
        &self,
        row: u32,
        column: u32,
        data: &Range<u32>,
        columns: &Range<u32>,
        add: &mut impl FnMut(usize, Range<u32>, Range<u32>),
    ) {
        let index = (row - data.start) as usize;
        let line = self.rows[index];
        let labels = |field: u32| self.row_fields.get(field as usize).copied();
        let start = |field| columns.start + labels(field).unwrap_or_default().column;
        match line.kind {
            PivotLineKind::Subtotal if column >= start(line.level) => {
                let element = ROW_SUBTOTAL + depth(line.level);
                add(element, row..row + 1, start(line.level)..columns.end);
            }
            PivotLineKind::Grand => add(GRAND, row..row + 1, columns.clone()),
            _ => {}
        }
        if !self.row_headers {
            return;
        }
        // The innermost field has details only.
        let fields = (self.row_fields.len() as u32).saturating_sub(1);
        for field in 0..fields {
            let Some(place) = labels(field) else { continue };
            let element = ROW_HEADING + depth(field);
            if !place.tabular {
                if line.starts(field) && column >= start(field) {
                    add(element, row..row + 1, start(field)..columns.end);
                }
                continue;
            }
            let within = |line: &PivotLine| line.level > field && line.kind != PivotLineKind::Blank;
            if column != start(field) || !line.starts(field) && !within(&line) {
                continue;
            }
            let above = if line.starts(field) {
                index
            } else {
                let before = self.rows[..index].iter().rposition(|line| !within(line));
                before.unwrap_or(0)
            };
            let below = self.rows[index + 1..].iter().position(|line| !within(line));
            let end = below.map_or(self.rows.len(), |below| index + 1 + below);
            let rows = data.start + above as u32..data.start + end as u32;
            add(element, rows, column..column + 1);
        }
    }

    fn column_parts(
        &self,
        row: u32,
        column: u32,
        values: &Range<u32>,
        end: u32,
        level_row: impl Fn(u32) -> u32,
        add: &mut impl FnMut(usize, Range<u32>, Range<u32>),
    ) {
        let line = self.columns[(column - values.start) as usize];
        let top = level_row(line.level);
        if line.kind == PivotLineKind::Subtotal && row >= top {
            add(
                COLUMN_SUBTOTAL + depth(line.level),
                top..end,
                column..column + 1,
            );
        }
        // No built-in style has a look for the grand totals of the rows.
        if line.kind == PivotLineKind::Grand && row >= level_row(0) {
            add(LAST, level_row(0)..end, column..column + 1);
        }
    }

    fn heading_parts(
        &self,
        row: u32,
        column: u32,
        values: &Range<u32>,
        level_row: impl Fn(u32) -> u32,
        add: &mut impl FnMut(usize, Range<u32>, Range<u32>),
    ) {
        let index = (column - values.start) as usize;
        let line = self.columns[index];
        for field in 0..self.column_fields {
            if level_row(field) != row {
                continue;
            }
            let within = |line: &PivotLine| line.level > field && line.kind != PivotLineKind::Blank;
            // The heading of a group goes on over its subtotals.
            let closes =
                |line: &PivotLine| line.level == field && line.kind == PivotLineKind::Subtotal;
            if !line.starts(field) && !within(&line) && !closes(&line) {
                continue;
            }
            let started = self.columns[..=index]
                .iter()
                .rposition(|line| line.starts(field));
            let first = started.unwrap_or(0);
            let rest = &self.columns[first + 1..];
            let inner = rest.iter().take_while(|line| within(line)).count();
            let closing = rest[inner..].iter().take_while(|line| closes(line)).count();
            let end = first + 1 + inner + closing;
            add(
                COLUMN_HEADING + depth(field),
                row..row + 1,
                values.start + first as u32..values.start + end as u32,
            );
        }
    }
}

pub(super) struct Pivoted<'a> {
    look: &'a PivotLook,
    style: Arc<TableStyle>,
}

impl<'a> Pivoted<'a> {
    /// None for a style that neither the workbook nor Excel has.
    pub(super) fn new(look: &'a PivotLook, own: Option<&TableStyles>) -> Option<Self> {
        let own = own.and_then(|styles| styles.get(&*look.style));
        let style = Arc::clone(own.or_else(|| BUILT_IN.get(&*look.style))?);
        Some(Self { look, style })
    }

    pub(super) fn find<T>(
        &self,
        at: (u32, u32),
        property: impl Fn(&StylePart) -> Option<T>,
    ) -> Option<T> {
        let parts = self.look.parts(at, self.style.bands);
        let mut elements = parts
            .iter()
            .filter_map(|part| self.style.parts[part.element].as_ref());
        elements.find_map(property)
    }

    /// The line that the cell itself asks for.
    fn own(&self, at: Option<(u32, u32)>, side: Side) -> Option<StyleLine> {
        let (row, column) = at?;
        let mut parts = self.look.parts((row, column), self.style.bands);
        // Where both stripes meet, the column gives the fill and the row the line.
        parts.sort_by_key(|part| match part.element {
            WHOLE => 3,
            element if (COLUMN_STRIPE..COLUMN_STRIPE + 2).contains(&element) => 2,
            element if (ROW_STRIPE..ROW_STRIPE + 2).contains(&element) => 1,
            _ => 0,
        });
        for part in parts {
            let Some(element) = &self.style.parts[part.element] else {
                continue;
            };
            let edge = match side {
                Side::Left if column == part.columns.start => StylePart::LEFT,
                Side::Right if column + 1 == part.columns.end => StylePart::RIGHT,
                Side::Left | Side::Right => StylePart::COLUMNS,
                Side::Top if row == part.rows.start => StylePart::TOP,
                Side::Bottom if row + 1 == part.rows.end => StylePart::BOTTOM,
                Side::Top | Side::Bottom => StylePart::ROWS,
            };
            if let Some(line) = element.lines[edge] {
                return Some(line);
            }
            if element.cleared[edge] {
                return None;
            }
        }
        None
    }

    /// Of the lines of two cells the thicker one is drawn, and of equal ones the darker.
    pub(super) fn line(
        &self,
        first: Option<(u32, u32)>,
        second: Option<(u32, u32)>,
        level: bool,
        color: impl Fn(StyleColor) -> Rgb,
    ) -> Option<BorderLine> {
        let [before, after] = if level {
            [Side::Bottom, Side::Top]
        } else {
            [Side::Right, Side::Left]
        };
        let lines = [self.own(first, before), self.own(second, after)];
        let weight = |line: &StyleLine| {
            let [red, green, blue] = color(line.color).map(u32::from);
            let dark = 299 * red + 587 * green + 114 * blue;
            let double = line.style == LineStyle::Double;
            (line.pixels + u32::from(double), u32::MAX - dark)
        };
        // Of two equal lines the first is as good as the second.
        let line = lines.into_iter().flatten().max_by_key(weight)?;
        Some(line.border(color(line.color)))
    }
}

impl Table {
    /// The shapes and styles of pivot tables, also of those that are kept without a layout.
    pub fn pivot_looks(&self) -> &[PivotLook] {
        self.pivot_looks.as_deref().unwrap_or_default()
    }

    /// What the rules of pivot tables count over, where that is not all of their cells.
    pub fn pivot_counts(&self) -> &[PivotCount] {
        self.pivot_counts.as_deref().unwrap_or_default()
    }

    pub fn set_pivot_counts(&mut self, counts: Vec<PivotCount>) {
        self.pivot_counts = (!counts.is_empty()).then(|| Arc::from(counts));
    }

    pub fn set_pivot_looks(&mut self, looks: Vec<PivotLook>) -> Result<(), TableError> {
        if looks.iter().any(|look| !look.valid(self)) {
            return Err(TableError::InvalidLayout);
        }
        self.pivot_looks = (!looks.is_empty()).then(|| Arc::from(looks));
        Ok(())
    }
}

/// Whether a style of this name is built in.
pub fn is_pivot_style(name: &str) -> bool {
    BUILT_IN.contains_key(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_styles_of_excel_are_there_and_a_strange_shape_is_refused() {
        assert_eq!(BUILT_IN.len(), 84);
        let table = Table::new(10, 4).unwrap();
        let look = PivotLook {
            first: (2, 1),
            header_rows: 1,
            label_columns: 1,
            rows: vec![PivotLine::default(); 7],
            columns: vec![PivotLine::default(); 2],
            ..PivotLook::default()
        };
        assert!(look.valid(&table));
        for wrong in [
            PivotLook {
                rows: vec![PivotLine::default(); 8],
                ..look.clone()
            },
            PivotLook {
                columns: vec![PivotLine::default(); 3],
                ..look.clone()
            },
            PivotLook {
                page_rows: 2,
                ..look.clone()
            },
        ] {
            assert!(!wrong.valid(&table), "{wrong:?}");
        }
    }
}
