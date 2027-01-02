use std::ops::Range;

use crate::{CellAddress, Chart, Equation, ModelError, ObjectId, Picture, Series, Table};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    Paragraph(String),
    Table(Table),
    Chart(Chart),
    Equation(Equation),
    Drawing(Drawing),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellRange {
    pub table: ObjectId,
    pub first_row: u32,
    pub first_column: u32,
    pub row_count: u32,
    pub column_count: u32,
}

impl From<CellAddress> for CellRange {
    fn from(at: CellAddress) -> Self {
        Self {
            table: at.table,
            first_row: at.row,
            first_column: at.column,
            row_count: 1,
            column_count: 1,
        }
    }
}

impl CellRange {
    pub fn start(self) -> CellAddress {
        CellAddress {
            table: self.table,
            row: self.first_row,
            column: self.first_column,
        }
    }

    pub fn rows(self) -> Range<u32> {
        self.first_row..self.first_row + self.row_count
    }

    pub fn columns(self) -> Range<u32> {
        self.first_column..self.first_column + self.column_count
    }

    pub fn fits(self, table: &Table) -> bool {
        self.row_count > 0
            && self.column_count > 0
            && self
                .first_row
                .checked_add(self.row_count)
                .is_some_and(|end| end <= table.rows())
            && self
                .first_column
                .checked_add(self.column_count)
                .is_some_and(|end| end <= table.columns())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawing {
    pub left_emu: i64,
    pub top_emu: i64,
    pub width_emu: u64,
    pub height_emu: u64,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Rectangle,
    Ellipse,
    Path(crate::VectorPath),
    Group(Vec<ObjectId>),
    /// A box of plain text on a slide, with its looks in the design of the box.
    TextBox(String),
    /// A box in a text document.
    StoryBox(StoryBox),
    Picture(Picture),
    Connector {
        start: ObjectId,
        end: ObjectId,
    },
}

/// What a box in a text document adds to its place and its look. The text in it is a story of blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoryBox {
    pub(crate) blocks: Vec<ObjectId>,
    /// Top, right, bottom and left distance of the text from the edges in EMU.
    pub insets: [u32; 4],
    pub vertical: crate::BoxVertical,
    pub writing: crate::BoxWriting,
    /// The box takes the height of its text.
    pub grows: bool,
    /// Lines run past the edge instead of breaking there.
    pub unbroken: bool,
    /// The chain of boxes that this one belongs to, and its place there. The first box holds the text.
    pub chain: Option<(u32, u32)>,
}

impl Shape {
    /// The width between the left and the right inset of a box of this width in a text document.
    pub fn room(&self, width: u64) -> Option<u64> {
        let Self::StoryBox(StoryBox { insets, .. }) = self else {
            return None;
        };
        width.checked_sub(u64::from(insets[1]) + u64::from(insets[3]))
    }
}

impl StoryBox {
    /// An empty box with these distances between its edges and its text.
    pub fn new(insets: [u32; 4]) -> Self {
        Self {
            insets,
            ..Self::default()
        }
    }

    pub fn blocks(&self) -> &[ObjectId] {
        &self.blocks
    }

    /// Whether two boxes are equal in all but their blocks.
    pub fn same_form(&self, other: &Self) -> bool {
        let bare = |frame: &Self| Self {
            blocks: Vec::new(),
            ..frame.clone()
        };
        bare(self) == bare(other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Series { index: usize, values: CellRange },
    Categories { index: usize, values: CellRange },
    ErrorAmounts { index: usize, values: CellRange },
    SeriesName { index: usize, values: CellRange },
    ConnectorStart(ObjectId),
    ConnectorEnd(ObjectId),
    Member(ObjectId),
}

impl Relation {
    pub fn target(self) -> ObjectId {
        match self {
            Self::Series { values, .. }
            | Self::Categories { values, .. }
            | Self::ErrorAmounts { values, .. }
            | Self::SeriesName { values, .. } => values.table,
            Self::ConnectorStart(id) | Self::ConnectorEnd(id) | Self::Member(id) => id,
        }
    }

    pub(crate) fn data_range(self) -> Option<CellRange> {
        match self {
            Self::Series { values, .. }
            | Self::Categories { values, .. }
            | Self::ErrorAmounts { values, .. }
            | Self::SeriesName { values, .. } => Some(values),
            _ => None,
        }
    }

    pub(crate) fn check(self, target: &Object) -> Result<(), ModelError> {
        match (self, target) {
            (
                Self::Series { values, .. }
                | Self::Categories { values, .. }
                | Self::ErrorAmounts { values, .. }
                | Self::SeriesName { values, .. },
                Object::Table(table),
            ) => {
                if !values.fits(table) {
                    return Err(ModelError::InvalidRange(values));
                }
            }
            (
                Self::ConnectorStart(_) | Self::ConnectorEnd(_) | Self::Member(_),
                Object::Drawing(_),
            ) => {}
            _ => return Err(ModelError::WrongTarget(self)),
        }
        Ok(())
    }
}

impl Object {
    /// The box in a text document that this object is.
    pub fn story_box(&self) -> Option<&StoryBox> {
        match self {
            Self::Drawing(Drawing {
                shape: Shape::StoryBox(frame),
                ..
            }) => Some(frame),
            _ => None,
        }
    }

    pub(crate) fn has_blocks(&self) -> bool {
        match self {
            Self::Table(table) => table.has_stories(),
            _ => self
                .story_box()
                .is_some_and(|frame| !frame.blocks.is_empty()),
        }
    }

    pub fn relations(&self) -> impl Iterator<Item = Relation> {
        let series: &[Series] = match self {
            Self::Chart(chart) => &chart.series,
            _ => &[],
        };
        let members: &[ObjectId] = match self {
            Self::Drawing(Drawing {
                shape: Shape::Group(children),
                ..
            }) => children,
            _ => &[],
        };
        let ends = match self {
            Self::Drawing(Drawing {
                shape: Shape::Connector { start, end },
                ..
            }) => Some([
                Relation::ConnectorStart(*start),
                Relation::ConnectorEnd(*end),
            ]),
            _ => None,
        };
        series
            .iter()
            .enumerate()
            .flat_map(|(index, series)| {
                [
                    Some(Relation::Series {
                        index,
                        values: series.values,
                    }),
                    series
                        .categories
                        .map(|values| Relation::Categories { index, values }),
                    series
                        .name_range()
                        .map(|values| Relation::SeriesName { index, values }),
                ]
                .into_iter()
                .flatten()
                .chain(
                    series
                        .error_ranges()
                        .map(move |values| Relation::ErrorAmounts { index, values }),
                )
            })
            .chain(ends.into_iter().flatten())
            .chain(members.iter().copied().map(Relation::Member))
    }
}
