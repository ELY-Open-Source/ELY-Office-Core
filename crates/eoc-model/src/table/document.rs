use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;

use super::{Table, TableError};
use crate::{Alignment, Format};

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
    pub format: Format,
    pub horizontal: Option<Alignment>,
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
    /// One positive twip width per column, or empty for an unspecified grid.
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
            || layout.widths.contains(&0)
            || layout.rows.iter().any(|(&row, properties)| {
                row >= self.rows
                    || properties.height == Some(0)
                    || (properties.exact && properties.height.is_none())
            })
        {
            return Err(TableError::InvalidLayout);
        }
        let mut nested = false;
        for (&(row, column), properties) in &layout.cells {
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
