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
    TextBox(String),
    Picture(Picture),
    Connector { start: ObjectId, end: ObjectId },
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
