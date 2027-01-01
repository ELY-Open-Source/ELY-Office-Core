//! Drawings above the cells. The source file keeps them, and this copy only shows them.
use std::sync::Arc;

use super::{Table, TableError};
use crate::{CellRange, Chart, Drawing, DrawingStyle, ExtendedChart, Shape, SlideFonts, Theme};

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

/// What a drawing between two cells does when rows or columns are inserted or removed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DrawingFollow {
    #[default]
    Resize,
    /// Moves with its first cell and keeps its size.
    Move,
    Fixed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SheetGraphic {
    /// Positions refer to an area of this size, which fills the anchor.
    Shapes {
        extent: [u64; 2],
        items: Vec<(Drawing, DrawingStyle)>,
    },
    Chart(Chart),
    Extended(Box<ExtendedChart>),
    Unsupported,
}

/// A theme with its fonts for each script, which the theme of a document keeps elsewhere.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChartTheme {
    pub theme: Theme,
    pub scripts: SlideFonts,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetDrawing {
    pub name: String,
    pub alt_text: String,
    pub anchor: DrawingAnchor,
    pub follow: DrawingFollow,
    pub graphic: SheetGraphic,
    /// The colors and fonts that a chart refers to.
    pub theme: Option<Arc<ChartTheme>>,
    /// Cells that a chart names outside its series, or all of them when it has no drawn form.
    pub references: Vec<CellRange>,
    /// The chart names cells in a way that cannot follow them, so rows and columns stay in place.
    pub untracked: bool,
    /// Some of its text or effects have no drawn form.
    pub partial: bool,
    /// Shown on screen.
    pub visible: bool,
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
            SheetGraphic::Chart(chart) => {
                let pivots = chart.series.iter().filter_map(|s| s.pivot.as_ref());
                size_of_val(chart.series.as_slice()) + pivots.map(|p| p.bytes()).sum::<usize>()
            }
            SheetGraphic::Extended(chart) => {
                size_of_val(&**chart) + size_of_val(chart.series.as_slice())
            }
            SheetGraphic::Unsupported => 0,
        };
        size_of::<Self>()
            + self.name.len()
            + self.alt_text.len()
            + size_of_val(self.references.as_slice())
            + graphic
    }
}

impl Table {
    /// From back to front.
    pub fn drawings(&self) -> &[SheetDrawing] {
        self.drawings.as_deref().unwrap_or_default()
    }

    /// Cells that the charts above this worksheet show or name.
    pub fn plotted_ranges(&self) -> impl Iterator<Item = CellRange> + '_ {
        self.drawings().iter().flat_map(|drawing| {
            let (classic, extended) = match &drawing.graphic {
                SheetGraphic::Chart(chart) => (chart.series.as_slice(), None),
                SheetGraphic::Extended(chart) => (&[][..], Some(chart)),
                _ => (&[][..], None),
            };
            let classic = classic
                .iter()
                .flat_map(|series| [Some(series.values), series.categories, series.name_range()]);
            let extended = extended.into_iter().flat_map(|chart| chart.ranges());
            let named = drawing.references.iter().copied();
            classic.flatten().chain(extended).chain(named)
        })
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
