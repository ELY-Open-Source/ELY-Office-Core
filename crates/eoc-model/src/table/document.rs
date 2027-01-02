use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use super::{Cell, Table, TableError};
use crate::{
    Alignment, AnchorAlign, CellText, ComplexValues, Fill, Format, HorizontalOrigin, LineSpacing,
    ObjectId, ParagraphFlow, VerticalOrigin, WordSettings,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreferredWidth {
    Auto,
    Nil,
    Twips(u32),
    /// Fiftieths of a percent. 5000 represents the entire reference width.
    Percent(u32),
    /// Extra precision for decimal percentages which cannot use whole fiftieths.
    MillionthsOfPercent(u32),
}

impl PreferredWidth {
    /// Use the text area for a table and the resulting table width for a cell.
    pub fn resolve(self, basis: u32) -> Option<u32> {
        let (n, divisor) = match self {
            Self::Auto => return None,
            Self::Nil => return Some(0),
            Self::Twips(value) => return Some(value),
            Self::Percent(value) => (value, 5000u64),
            Self::MillionthsOfPercent(value) => (value, 100_000_000u64),
        };
        let product = u64::from(n) * u64::from(basis);
        Some(u32::try_from((product + divisor / 2) / divisor).unwrap_or(u32::MAX))
    }

    fn canonical(self) -> Self {
        match self {
            Self::MillionthsOfPercent(n) if n.is_multiple_of(20_000) => Self::Percent(n / 20_000),
            _ => self,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FloatingTable {
    pub horizontal: HorizontalOrigin,
    pub vertical: VerticalOrigin,
    /// Actual offsets in twips from the specified origins, zero on aligned axes.
    pub x: i32,
    pub y: i32,
    pub align_x: Option<AnchorAlign>,
    pub align_y: Option<AnchorAlign>,
    /// Top, right, bottom and left clearances from surrounding text in twips.
    pub distances: [u32; 4],
    pub allow_overlap: bool,
}

impl Default for FloatingTable {
    fn default() -> Self {
        Self {
            horizontal: HorizontalOrigin::Column,
            vertical: VerticalOrigin::Margin,
            x: 0,
            y: 0,
            align_x: None,
            align_y: None,
            distances: [0; 4],
            allow_overlap: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BorderStyle {
    Single,
    Dotted,
    Dashed,
    Double,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellBorder {
    pub width_eighth_pt: u16,
    pub style: BorderStyle,
    pub color: [u8; 3],
}

impl CellBorder {
    // MS-OI29500 §2.1.169, adjacent cell edges with zero cell spacing.
    fn priority(self) -> (u32, u8, Reverse<(u16, u16, u16)>) {
        let width = u32::from(self.width_eighth_pt);
        let (weight, precedence) = match self.style {
            BorderStyle::Single => (width, 4),
            BorderStyle::Double => (3 * width, 3),
            BorderStyle::Dotted => (1, 2),
            BorderStyle::Dashed => (1, 1),
        };
        let [red, green, blue] = self.color.map(u16::from);
        let brightness = blue + 2 * green;
        (
            weight,
            precedence,
            Reverse((red + brightness, brightness, green)),
        )
    }

    /// Pass the edges in reading order. The first wins an exact tie.
    pub fn resolve(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        match (first, second) {
            (Some(a), Some(b)) if b.priority() > a.priority() => Some(b),
            _ => first.or(second),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CellDirection {
    #[default]
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
}

impl CellDirection {
    pub fn is_turned(self) -> bool {
        matches!(self, Self::TopToBottom | Self::BottomToTop)
    }
}

/// What a cell of a sheet states about its text: a quarter turn, the order of the letters, or both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellReading {
    direction: CellDirection,
    leftward: Option<bool>,
}

impl CellReading {
    /// `turn` counts only as a quarter turn. `None` stands for a cell that states nothing.
    pub fn new(turn: Option<CellDirection>, leftward: Option<bool>) -> Option<Self> {
        let direction = match (turn.filter(|turn| turn.is_turned()), leftward) {
            (Some(turn), _) => turn,
            (None, Some(true)) => CellDirection::RightToLeft,
            (None, Some(false)) => CellDirection::LeftToRight,
            (None, None) => return None,
        };
        Some(Self {
            direction,
            leftward,
        })
    }

    pub fn direction(self) -> CellDirection {
        self.direction
    }

    /// Whether the letters run from right to left. `None` leaves it to the text.
    pub fn leftward(self) -> Option<bool> {
        self.leftward
    }
}

impl Default for CellReading {
    fn default() -> Self {
        CellDirection::default().into()
    }
}

impl From<CellDirection> for CellReading {
    fn from(direction: CellDirection) -> Self {
        let leftward = (!direction.is_turned()).then_some(direction == CellDirection::RightToLeft);
        Self {
            direction,
            leftward,
        }
    }
}

impl From<CellDirection> for Option<CellReading> {
    fn from(direction: CellDirection) -> Self {
        Some(direction.into())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VerticalAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CellLayout {
    pub preferred_width: Option<PreferredWidth>,
    /// Top, right, bottom and left inner margins in twips. Missing sides inherit independently.
    pub margins: [Option<u32>; 4],
    pub format: Format,
    /// What the table style says for runs of complex scripts.
    pub complex: ComplexValues,
    pub horizontal: Option<Alignment>,
    /// Line spacing from the table style or the cell's own paragraphs.
    pub line: Option<LineSpacing>,
    /// Paragraph properties that the table style gives to blocks without their own.
    pub flow: Option<Box<ParagraphFlow>>,
    pub vertical: VerticalAlign,
    pub direction: CellDirection,
    pub fill: Option<[u8; 3]>,
    /// How far the ground shows through the fill, from 0 for not at all to 255.
    pub transparency: u8,
    /// Top, right, bottom and left.
    pub borders: [Option<CellBorder>; 4],
    /// Insert before this zero-based paragraph, or after the last at the paragraph count.
    pub nested: Vec<(u32, Table)>,
    /// Blocks of this cell in a text document, in reading order. The cell itself then has no text.
    pub story: Vec<ObjectId>,
    /// On a slide, the settings of text whose parts differ. They lie over those above.
    pub runs: Option<Arc<CellText>>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RowLayout {
    /// Height in twips, interpreted as a minimum unless exact.
    pub height: Option<u32>,
    pub exact: bool,
    pub keep_together: bool,
    /// Grid columns without a cell at the start and at the end of the row.
    pub before: u32,
    pub after: u32,
    /// Preferred widths of these two gaps.
    pub gaps: [Option<PreferredWidth>; 2],
}

const SLIDE_CELL_MARGINS: [u32; 4] = [72, 144, 72, 144];

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TableLayout {
    pub fixed: bool,
    /// The first column stands at the right. Start and indent count from there, and the left and
    /// right lines of cells change sides, but their margins do not.
    pub right_to_left: bool,
    pub preferred_width: Option<PreferredWidth>,
    /// Top, right, bottom and left default inner margins in twips.
    pub margins: [Option<u32>; 4],
    pub floating: Option<FloatingTable>,
    /// Start, centre or end of the text area. None leaves it to the indent.
    pub alignment: Option<Alignment>,
    /// Distance from the start of the text area in twips, also negative.
    pub indent: Option<i32>,
    /// Lines of the table itself at its top, its bottom and between its rows, also where a cell has
    /// its own. Word closes the part of a table on each page with the outer two.
    pub lines: [Option<CellBorder>; 3],
    /// On a slide, what lies behind the whole table. It shows where cells have no fill.
    pub ground: Option<Fill>,
    /// Grid widths in twips. Zero means unspecified, an empty vector leaves every column unspecified.
    pub widths: Vec<u32>,
    pub header_rows: u32,
    pub rows: BTreeMap<u32, RowLayout>,
    pub cells: BTreeMap<(u32, u32), CellLayout>,
}

impl CellLayout {
    pub(super) fn check_positions(
        &self,
        row: u32,
        column: u32,
        cell: Option<&Cell>,
    ) -> Result<(), TableError> {
        let text = cell.map_or("", |cell| cell.text.as_str());
        let styled = cell.is_some_and(|cell| cell.style.is_some());
        if !self.story.is_empty() && (styled || !text.is_empty() || !self.nested.is_empty()) {
            return Err(TableError::InvalidCell { row, column });
        }
        if let Some((last, _)) = self.nested.last()
            && (self.nested.windows(2).any(|pair| pair[0].0 > pair[1].0)
                || *last as usize > text.split('\n').count())
        {
            return Err(TableError::InvalidCell { row, column });
        }
        Ok(())
    }
}

impl TableLayout {
    fn margins_or(&self, row: u32, column: u32, defaults: [u32; 4]) -> [u32; 4] {
        let cell = self.cells.get(&(row, column));
        std::array::from_fn(|i| {
            cell.and_then(|c| c.margins[i])
                .or(self.margins[i])
                .unwrap_or(defaults[i])
        })
    }

    pub fn cell_margins(&self, row: u32, column: u32) -> [u32; 4] {
        self.margins_or(row, column, [0; 4])
    }

    /// A slide leaves a tenth of an inch beside the text of a cell and half of that above and below,
    /// as around the text of a shape. Measured in PowerPoint 16.0.20625.
    pub fn slide_cell_margins(&self, row: u32, column: u32) -> [u32; 4] {
        self.margins_or(row, column, SLIDE_CELL_MARGINS)
    }

    /// Word 16 leaves half a point at both sides of a cell when neither the table nor its style has
    /// margins. ECMA-376-1 §§17.4.11 and 17.4.35 state 115 twips, which Word does not use.
    pub fn word_cell_margins(&self, settings: &WordSettings, row: u32, column: u32) -> [u32; 4] {
        let usual = [0, 10, 0, 10];
        let defaults = std::array::from_fn(|i| settings.table_margins[i].unwrap_or(usual[i]));
        self.margins_or(row, column, defaults)
    }

    // Layouts already attached to child tables are immutable and may be shared by many siblings.
    fn depth(&self, depths: &mut BTreeMap<*const Self, u8>) -> u8 {
        let key = std::ptr::from_ref(self);
        if let Some(&depth) = depths.get(&key) {
            return depth;
        }
        let mut depth = 1;
        for (_, child) in self.cells.values().flat_map(|cell| &cell.nested) {
            let child_depth = child
                .document_layout()
                .map_or(1, |layout| layout.depth(depths));
            depth = depth.max(1 + child_depth);
        }
        depths.insert(key, depth);
        depth
    }
}

/// Nested tables of plain cells, each with the paragraph it stands before.
type NestedTables = BTreeMap<(u32, u32), Vec<(u32, Table)>>;

impl Table {
    /// Changes cells in ways that keep the layout valid, also in tables inside them.
    pub(crate) fn revise_cells(&mut self, change: &mut dyn FnMut(&mut CellLayout)) {
        let Some(layout) = &mut self.layout else {
            return;
        };
        let mut next = TableLayout::clone(layout);
        for cell in next.cells.values_mut() {
            change(cell);
            for (_, table) in &mut cell.nested {
                table.revise_cells(change);
            }
        }
        if next != **layout {
            next.cells.retain(|_, cell| *cell != CellLayout::default());
            self.layout = (next != TableLayout::default()).then(|| Arc::new(next));
        }
    }

    pub fn document_layout(&self) -> Option<&TableLayout> {
        self.layout.as_deref()
    }

    /// The blocks of a cell in a text document. Empty for a cell that holds plain text.
    pub fn story(&self, row: u32, column: u32) -> &[ObjectId] {
        self.document_layout()
            .and_then(|layout| layout.cells.get(&(row, column)))
            .map_or(&[], |cell| cell.story.as_slice())
    }

    /// Stories of all cells in reading order.
    pub fn stories(&self) -> impl DoubleEndedIterator<Item = ((u32, u32), &[ObjectId])> {
        self.layout
            .iter()
            .flat_map(|layout| layout.cells.iter())
            .filter(|(_, cell)| !cell.story.is_empty())
            .map(|(&at, cell)| (at, cell.story.as_slice()))
    }

    /// Whether a table style gives the blocks of any cell text or paragraph properties.
    pub fn has_text_defaults(&self) -> bool {
        self.layout.iter().any(|layout| {
            layout.cells.values().any(|cell| {
                !cell.story.is_empty()
                    && (cell.horizontal.is_some()
                        || cell.line.is_some()
                        || cell.flow.is_some()
                        || cell.format != Format::default())
            })
        })
    }

    pub fn has_stories(&self) -> bool {
        self.stories().next().is_some()
    }

    pub(crate) fn story_mut(&mut self, row: u32, column: u32) -> &mut Vec<ObjectId> {
        let layout = Arc::make_mut(self.layout.get_or_insert_with(Arc::default));
        &mut layout.cells.entry((row, column)).or_default().story
    }

    pub(crate) fn clear_stories(&mut self) {
        if let Some(layout) = &mut self.layout {
            for cell in Arc::make_mut(layout).cells.values_mut() {
                cell.story = Vec::new();
            }
        }
    }

    pub(crate) fn takes_story(&self, row: u32, column: u32) -> bool {
        self.cell(row, column)
            .is_none_or(|cell| cell.text.is_empty() && cell.style.is_none())
            && self
                .document_layout()
                .and_then(|layout| layout.cells.get(&(row, column)))
                .is_none_or(|cell| cell.nested.is_empty())
    }

    /// Number of table levels, itself included.
    pub(crate) fn nesting(&self) -> usize {
        self.document_layout()
            .map_or(1, |layout| layout.depth(&mut BTreeMap::new()).into())
    }

    /// Grid columns in which this row has cells.
    pub fn cell_columns(&self, row: u32) -> Range<u32> {
        let layout = self.document_layout();
        let row = layout.and_then(|layout| layout.rows.get(&row));
        row.map_or(0..self.columns, |row| row.before..self.columns - row.after)
    }

    /// Every cell in reading order, without the positions that merged cells cover.
    pub(crate) fn anchors(&self) -> Result<Vec<(u32, u32)>, TableError> {
        const LIMIT: usize = 1 << 20;
        if self.rows as usize > LIMIT {
            return Err(TableError::ResourceLimit);
        }
        // End row and end column of the merged cells above, by their first column.
        let mut above = BTreeMap::<u32, (u32, u32)>::new();
        let mut anchors = Vec::new();
        for row in 0..self.rows {
            above.retain(|_, (bottom, _)| *bottom > row);
            let Range {
                start: mut column,
                end,
            } = self.cell_columns(row);
            while column < end {
                if let Some(&(_, right)) = above.get(&column) {
                    column = right;
                    continue;
                }
                if anchors.len() == LIMIT {
                    return Err(TableError::ResourceLimit);
                }
                anchors.push((row, column));
                let (height, width) = self
                    .cell(row, column)
                    .map_or((1, 1), |cell| (cell.row_span, cell.column_span));
                let right = column + width;
                if height > 1 {
                    above.insert(column, (row + height, right));
                }
                column = right;
            }
        }
        Ok(anchors)
    }

    /// Empties every cell but keeps its span and appearance. Returns the nested tables.
    pub(crate) fn take_content(&mut self) -> Result<NestedTables, TableError> {
        let mut layout = self
            .layout
            .take()
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default();
        let mut nested = BTreeMap::new();
        for (&at, cell) in &mut layout.cells {
            if !cell.nested.is_empty() {
                nested.insert(at, std::mem::take(&mut cell.nested));
            }
            cell.horizontal = None;
            cell.line = None;
            cell.format = Format::default();
            if cell.direction == CellDirection::RightToLeft {
                cell.direction = CellDirection::LeftToRight;
            }
        }
        let cells: Vec<_> = self
            .cells()
            .map(|(at, cell)| (at, cell.row_span, cell.column_span))
            .collect();
        for ((row, column), row_span, column_span) in cells {
            self.remove(row, column);
            if row_span > 1 || column_span > 1 {
                let cell = Cell {
                    row_span,
                    column_span,
                    ..Cell::default()
                };
                self.set(row, column, cell)?;
            }
        }
        self.set_document_layout(layout)?;
        Ok(nested)
    }

    pub(super) fn check_anchor(&self, row: u32, column: u32) -> Result<(), TableError> {
        if row >= self.rows || column >= self.columns {
            return Err(TableError::OutOfBounds { row, column });
        }
        if !self.is_anchor(row, column) {
            return Err(TableError::InvalidCell { row, column });
        }
        Ok(())
    }

    /// A row has neither content nor merged cells where it has no cells.
    fn check_gaps(&self, layout: &TableLayout) -> Result<(), TableError> {
        let gap = |row: u32, columns: Range<u32>| {
            layout.rows.get(&row).is_some_and(|properties| {
                columns.start < properties.before || columns.end > self.columns - properties.after
            })
        };
        if layout
            .rows
            .values()
            .all(|row| row.before == 0 && row.after == 0)
        {
            return Ok(());
        }
        if let Some(&(row, column)) = layout.cells.keys().find(|at| gap(at.0, at.1..at.1 + 1)) {
            return Err(TableError::InvalidCell { row, column });
        }
        for ((row, column), cell) in self.cells() {
            let columns = column..column + cell.column_span;
            let uneven = layout.rows.range(row..row + cell.row_span);
            if uneven
                .into_iter()
                .any(|(&row, _)| gap(row, columns.clone()))
            {
                return Err(TableError::InvalidCell { row, column });
            }
        }
        Ok(())
    }

    pub fn set_document_layout(&mut self, mut layout: TableLayout) -> Result<(), TableError> {
        if layout.header_rows > self.rows
            || matches!(
                layout.alignment,
                Some(Alignment::Justify | Alignment::Distribute)
            )
            || (!layout.widths.is_empty() && layout.widths.len() != self.columns as usize)
            || layout.floating.is_some_and(|p| {
                p.horizontal == HorizontalOrigin::Character
                    || p.vertical == VerticalOrigin::Line
                    || p.align_x.is_some() && p.x != 0
                    || p.align_y.is_some() && p.y != 0
            })
            || layout
                .lines
                .iter()
                .flatten()
                .any(|line| line.width_eighth_pt == 0)
            || layout.rows.iter().any(|(&row, properties)| {
                row >= self.rows
                    || u64::from(properties.before) + u64::from(properties.after)
                        >= u64::from(self.columns)
                    || properties.height == Some(0)
                    || (properties.exact && properties.height.is_none())
            })
        {
            return Err(TableError::InvalidLayout);
        }
        self.check_gaps(&layout)?;
        if layout.widths.iter().all(|&width| width == 0) {
            layout.widths.clear();
        }
        layout.preferred_width = layout.preferred_width.map(PreferredWidth::canonical);
        for row in layout.rows.values_mut() {
            row.gaps = row.gaps.map(|width| width.map(PreferredWidth::canonical));
        }
        let mut nested = false;
        for (&(row, column), properties) in &mut layout.cells {
            properties.preferred_width = properties.preferred_width.map(PreferredWidth::canonical);
            if row >= self.rows
                || column >= self.columns
                || self.covering_anchor(row, column) != (row, column)
            {
                return Err(TableError::InvalidCell { row, column });
            }
            if properties
                .borders
                .iter()
                .flatten()
                .any(|b| b.width_eighth_pt == 0)
                || properties
                    .nested
                    .iter()
                    .any(|(_, child)| child.cells().any(|(_, cell)| cell.style.is_some()))
            {
                return Err(TableError::InvalidCell { row, column });
            }
            nested |= !properties.nested.is_empty();
            properties.check_positions(row, column, self.cell(row, column))?;
        }
        if nested && layout.depth(&mut BTreeMap::new()) > 16 {
            return Err(TableError::NestingLimit);
        }
        layout.rows.retain(|_, row| *row != RowLayout::default());
        layout
            .cells
            .retain(|_, cell| *cell != CellLayout::default());
        if layout == TableLayout::default() {
            self.layout = None;
        } else if self.document_layout() != Some(&layout) {
            self.layout = Some(Arc::new(layout));
        }
        Ok(())
    }
}
