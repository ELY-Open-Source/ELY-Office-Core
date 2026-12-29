use crate::{ModelError, ObjectId, Picture, Table};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Object {
    Paragraph(String),
    Table(Table),
    Chart(Chart),
    Equation(Equation),
    Drawing(Drawing),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chart {
    pub title: String,
    pub series: Vec<Series>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    pub name: String,
    pub kind: ChartKind,
    pub values: CellRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Column,
    Bar,
    Line,
    Area,
    Scatter,
    Pie,
    Doughnut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellRange {
    pub table: ObjectId,
    pub first_row: u32,
    pub first_column: u32,
    pub row_count: u32,
    pub column_count: u32,
}

impl CellRange {
    pub(crate) fn fits(self, table: &Table) -> bool {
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
pub enum Equation {
    Atom(String),
    Row(Vec<Equation>),
    Fraction {
        numerator: Box<Equation>,
        denominator: Box<Equation>,
    },
    Power {
        base: Box<Equation>,
        exponent: Box<Equation>,
    },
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
    ConnectorStart(ObjectId),
    ConnectorEnd(ObjectId),
    Member(ObjectId),
}

impl Relation {
    pub fn target(self) -> ObjectId {
        match self {
            Self::Series { values, .. } => values.table,
            Self::ConnectorStart(id) | Self::ConnectorEnd(id) | Self::Member(id) => id,
        }
    }

    pub(crate) fn check(self, target: &Object) -> Result<(), ModelError> {
        match (self, target) {
            (Self::Series { values, .. }, Object::Table(table)) => {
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
            .map(|(index, series)| Relation::Series {
                index,
                values: series.values,
            })
            .chain(ends.into_iter().flatten())
            .chain(members.iter().copied().map(Relation::Member))
    }
}
