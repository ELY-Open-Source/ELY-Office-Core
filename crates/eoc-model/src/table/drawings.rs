//! Drawings above the cells. The source file keeps them, and this copy only shows them.
use std::sync::Arc;

use super::{Table, TableError};
use crate::{Chart, Drawing, DrawingStyle, Shape};

/// A cell and the distance from its leading and top edges.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CellPoint {
    pub row: u32,
    pub column: u32,
    pub offset: [u64; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrawingAnchor {
    /// Follows the cells at both corners.
    Cells([CellPoint; 2]),
    Cell {
        from: CellPoint,
        size: [u64; 2],
    },
    /// Measured from the first cell of the worksheet.
    Sheet {
        at: [u64; 2],
        size: [u64; 2],
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SheetGraphic {
    /// Positions refer to an area of this size, which fills the anchor.
    Shapes {
        extent: [u64; 2],
        items: Vec<(Drawing, DrawingStyle)>,
    },
    Chart(Chart),
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetDrawing {
    pub name: String,
    pub alt_text: String,
    pub anchor: DrawingAnchor,
    pub graphic: SheetGraphic,
    /// Some of its text or effects have no drawn form.
    pub partial: bool,
    pub printed: bool,
}

impl SheetDrawing {
    /// Bytes of the shared image data and the records.
    pub(super) fn bytes(&self) -> usize {
        let graphic = match &self.graphic {
            SheetGraphic::Shapes { items, .. } => items
                .iter()
                .map(|(drawing, _)| {
                    size_of::<(Drawing, DrawingStyle)>()
                        + match &drawing.shape {
                            Shape::Picture(picture) => picture.data.bytes().len(),
                            Shape::Path(path) => size_of_val(path.segments.as_slice()),
                            _ => 0,
                        }
                })
                .sum(),
            SheetGraphic::Chart(chart) => size_of_val(chart.series.as_slice()),
            SheetGraphic::Unsupported => 0,
        };
        size_of::<Self>() + self.name.len() + self.alt_text.len() + graphic
    }
}

impl Table {
    /// From back to front.
    pub fn drawings(&self) -> &[SheetDrawing] {
        self.drawings.as_deref().unwrap_or_default()
    }

    pub fn set_drawings(&mut self, drawings: Vec<SheetDrawing>) -> Result<(), TableError> {
        let inside = |at: &CellPoint| at.row < self.rows && at.column < self.columns;
        for drawing in &drawings {
            let valid = match &drawing.anchor {
                DrawingAnchor::Cells([from, to]) => {
                    inside(from) && inside(to) && from.row <= to.row && from.column <= to.column
                }
                DrawingAnchor::Cell { from, .. } => inside(from),
                DrawingAnchor::Sheet { .. } => true,
            };
            let empty = matches!(&drawing.graphic, SheetGraphic::Shapes { extent, .. } if extent.contains(&0));
            if !valid || empty {
                return Err(TableError::InvalidLayout);
            }
        }
        self.drawings = (!drawings.is_empty()).then(|| Arc::from(drawings));
        Ok(())
    }
}
