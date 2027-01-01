use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;

use super::{Table, TableError};
use crate::{Alignment, AnchorAlign, Format, HorizontalOrigin, LineSpacing, VerticalOrigin};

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
    pub horizontal: Option<Alignment>,
    /// Line spacing from the table style or the cell's own paragraphs.
    pub line: Option<LineSpacing>,
    pub vertical: VerticalAlign,
    pub direction: CellDirection,
    pub fill: Option<[u8; 3]>,
    /// Top, right, bottom and left.
    pub borders: [Option<CellBorder>; 4],
    /// Insert before this zero-based paragraph, or after the last at the paragraph count.
    pub nested: Vec<(u32, Table)>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RowLayout {
    /// Height in twips, interpreted as a minimum unless exact.
    pub height: Option<u32>,
    pub exact: bool,
    pub keep_together: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TableLayout {
    pub fixed: bool,
    pub preferred_width: Option<PreferredWidth>,
    /// Top, right, bottom and left default inner margins in twips.
    pub margins: [Option<u32>; 4],
    pub floating: Option<FloatingTable>,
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
        text: &str,
    ) -> Result<(), TableError> {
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

    /// ECMA-376-1 §§17.4.11 and 17.4.35 give the default Word trailing and leading margins.
    pub fn word_cell_margins(&self, row: u32, column: u32) -> [u32; 4] {
        self.margins_or(row, column, [0, 115, 0, 115])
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

impl Table {
    pub fn document_layout(&self) -> Option<&TableLayout> {
        self.layout.as_deref()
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

    pub fn set_document_layout(&mut self, mut layout: TableLayout) -> Result<(), TableError> {
        if layout.header_rows > self.rows
            || (!layout.widths.is_empty() && layout.widths.len() != self.columns as usize)
            || layout.floating.is_some_and(|p| {
                p.horizontal == HorizontalOrigin::Character
                    || p.vertical == VerticalOrigin::Line
                    || p.align_x.is_some() && p.x != 0
                    || p.align_y.is_some() && p.y != 0
            })
            || layout.rows.iter().any(|(&row, properties)| {
                row >= self.rows
                    || properties.height == Some(0)
                    || (properties.exact && properties.height.is_none())
            })
        {
            return Err(TableError::InvalidLayout);
        }
        if layout.widths.iter().all(|&width| width == 0) {
            layout.widths.clear();
        }
        layout.preferred_width = layout.preferred_width.map(PreferredWidth::canonical);
        let mut nested = false;
        for (&(row, column), properties) in &mut layout.cells {
            properties.preferred_width = properties.preferred_width.map(PreferredWidth::canonical);
            self.check_anchor(row, column)?;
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
            if !properties.nested.is_empty() {
                nested = true;
                let text = self.cell(row, column).map_or("", |cell| cell.text.as_str());
                properties.check_positions(row, column, text)?;
            }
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
