use std::collections::BTreeSet;

use crate::{
    CalculatedValue, CellAddress, CellKind, CellRange, CellValue, DiagnosticKind, Location, Model,
    ModelError, Object, ObjectId, Relation, Snapshot, Version,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chart {
    pub title: String,
    pub series: Vec<Series>,
    pub primary: Axes,
    pub secondary: Axes,
    pub legend: Option<LegendPosition>,
    pub look: ChartLook,
}

/// Display settings stored in the chart file. Index 0 is the primary axis pair, 1 the secondary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChartLook {
    /// Language of every title in the chart.
    pub language: Option<String>,
    /// Space between bar groups in percent of one bar, at most 500.
    pub gap_width: [Option<u16>; 2],
    /// Whether the file asks for major gridlines on the value axis.
    pub gridlines: [bool; 2],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Axes {
    pub x: Axis,
    pub y: Axis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Axis {
    pub title: String,
    pub hidden: bool,
    pub reversed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendPosition {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataLabels {
    pub value: bool,
    pub category: bool,
    pub series: bool,
    pub percent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trendline {
    Linear,
    Exponential,
    Logarithmic,
    Power,
    Polynomial(u8),
    MovingAverage(u16),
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    pub name: String,
    pub name_cell: Option<CellAddress>,
    pub kind: ChartKind,
    pub values: CellRange,
    pub categories: Option<CellRange>,
    pub secondary: bool,
    pub labels: DataLabels,
    pub trendline: Option<Trendline>,
}

impl Series {
    pub fn new(name: String, kind: ChartKind, values: CellRange) -> Self {
        Self {
            name,
            kind,
            values,
            name_cell: None,
            categories: None,
            secondary: false,
            labels: DataLabels::default(),
            trendline: None,
        }
    }
}

impl Chart {
    pub fn new(title: String, series: Vec<Series>) -> Self {
        Self {
            title,
            series,
            primary: Axes::default(),
            secondary: Axes::default(),
            legend: Some(LegendPosition::Right),
            look: ChartLook::default(),
        }
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        if self.look.gap_width.iter().flatten().any(|&gap| gap > 500) {
            return Err(ModelError::InvalidChart);
        }
        for item in &self.series {
            if let Some(categories) = item.categories
                && count(categories) != count(item.values)
            {
                return Err(ModelError::InvalidRange(categories));
            }
            if matches!(item.trendline,Some(Trendline::Polynomial(n)) if !(2..=6).contains(&n))
                || matches!(item.trendline,Some(Trendline::MovingAverage(n)) if !(2..=255).contains(&n))
            {
                return Err(ModelError::InvalidChart);
            }
            let rings = matches!(item.kind, ChartKind::Doughnut | ChartKind::Pie);
            if (rings && (item.secondary || item.trendline.is_some()))
                || (!rings && item.labels.percent)
                || (item.kind == ChartKind::Scatter && item.categories.is_none())
            {
                return Err(ModelError::InvalidChart);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartData {
    pub version: Version,
    pub series: Vec<SeriesData>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeriesData {
    pub name: String,
    pub values: Vec<Option<f64>>,
    pub categories: Option<Vec<Option<String>>>,
}

fn count(range: CellRange) -> u64 {
    u64::from(range.row_count) * u64::from(range.column_count)
}

const POINT_LIMIT: u64 = 4_194_304;

fn addresses(range: CellRange) -> impl Iterator<Item = CellAddress> {
    (range.first_row..range.first_row + range.row_count).flat_map(move |row| {
        (range.first_column..range.first_column + range.column_count).map(move |column| {
            CellAddress {
                table: range.table,
                row,
                column,
            }
        })
    })
}

impl Model {
    /// Keep embedded workbook formulas intact while allowing their results to be recalculated.
    pub fn protect_chart_formulas(&mut self, id: ObjectId) -> Result<(), ModelError> {
        let chart = self.object(id)?;
        if !matches!(chart, Object::Chart(_)) {
            return Err(ModelError::InvalidLocation);
        }
        let mut formulas = BTreeSet::new();
        let mut remaining = POINT_LIMIT;
        for relation in chart.relations() {
            let Some(range) = relation.data_range() else {
                continue;
            };
            if !matches!(relation, Relation::SeriesName { .. }) {
                remaining = remaining
                    .checked_sub(count(range))
                    .ok_or(ModelError::ResourceLimit)?;
            }
            let Object::Table(table) = self.object(range.table)? else {
                return Err(ModelError::InvalidRange(range));
            };
            if table.indexed_cells(CellKind::Formula).next().is_some() {
                formulas.extend(
                    addresses(range).filter(|at| table.formula(at.row, at.column).is_some()),
                );
            }
        }
        for cell in formulas {
            let area = CellRange {
                table: cell.table,
                first_row: cell.row,
                first_column: cell.column,
                row_count: 1,
                column_count: 1,
            };
            self.record_issue(
                DiagnosticKind::UnsupportedObject,
                Location::Cells(area),
                true,
            )?;
        }
        Ok(())
    }
}

impl Snapshot {
    fn chart_text(
        &self,
        addr: CellAddress,
        bytes: &mut usize,
        numeric: bool,
    ) -> Result<Option<String>, ModelError> {
        let mut copy = |s: &str| {
            *bytes = bytes
                .checked_sub(s.len())
                .ok_or(ModelError::ResourceLimit)?;
            Ok::<String, ModelError>(s.to_owned())
        };
        let Object::Table(table) = self.model().object(addr.table)? else {
            return Err(ModelError::InvalidCell(addr));
        };
        if let Some(value) = self.checked_result(addr)? {
            return Ok(match value {
                CalculatedValue::Text(s) => Some(copy(s)?),
                CalculatedValue::Number(n) => Some(n.to_string()),
                CalculatedValue::Blank => None,
                CalculatedValue::Boolean(b) => Some(if *b { "TRUE" } else { "FALSE" }.into()),
                CalculatedValue::Error(_) => return Err(ModelError::UnconfirmedCell(addr)),
            });
        }
        if numeric
            && table.cell_kind(addr.row, addr.column) == CellKind::Number
            && let CellValue::Number(value) = table.value(addr.row, addr.column)
        {
            return Ok(Some(value.to_string()));
        }
        let Some(cell) = table.cell(addr.row, addr.column) else {
            return Ok(None);
        };
        if cell.text.starts_with('=') {
            return Err(ModelError::UnconfirmedCell(addr));
        }
        (!cell.text.is_empty())
            .then(|| copy(&cell.text))
            .transpose()
    }

    fn chart_column<T>(
        &self,
        range: CellRange,
        mut value: impl FnMut(CellAddress) -> Result<T, ModelError>,
    ) -> Result<Vec<T>, ModelError> {
        if range.row_count > 1 && range.column_count > 1 {
            return Err(ModelError::InvalidRange(range));
        }
        let mut out = Vec::new();
        out.try_reserve_exact(count(range) as usize)
            .map_err(|_| ModelError::ResourceLimit)?;
        for cell in addresses(range) {
            out.push(value(cell)?);
        }
        Ok(out)
    }

    pub fn chart_data(&self, id: ObjectId) -> Result<ChartData, ModelError> {
        let Object::Chart(chart) = self.model().object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        self.model().check_complete()?;
        if chart.series.is_empty() {
            return Err(ModelError::InvalidChart);
        }
        let mut bytes = 256 * 1024 * 1024;
        let mut remaining = POINT_LIMIT;
        let mut data = Vec::new();
        for item in &chart.series {
            remaining = remaining
                .checked_sub(count(item.values))
                .and_then(|n| n.checked_sub(item.categories.map_or(0, count)))
                .ok_or(ModelError::ResourceLimit)?;
            let name = if let Some(cell) = item.name_cell {
                self.chart_text(cell, &mut bytes, false)?
                    .unwrap_or_default()
            } else {
                bytes = bytes
                    .checked_sub(item.name.len())
                    .ok_or(ModelError::ResourceLimit)?;
                item.name.clone()
            };
            let values = self.chart_column(item.values, |addr| {
                self.chart_text(addr, &mut bytes, true)?
                    .map(|s| number(&s, addr))
                    .transpose()
            })?;
            let categories = item
                .categories
                .map(|range| {
                    self.chart_column(range, |addr| {
                        let text =
                            self.chart_text(addr, &mut bytes, item.kind == ChartKind::Scatter)?;
                        if item.kind == ChartKind::Scatter
                            && let Some(x) = &text
                        {
                            number(x, addr)?;
                        }
                        Ok(text)
                    })
                })
                .transpose()?;
            data.push(SeriesData {
                name,
                values,
                categories,
            });
        }
        Ok(ChartData {
            version: self.version(),
            series: data,
        })
    }
}

fn number(s: &str, addr: CellAddress) -> Result<f64, ModelError> {
    let n = s
        .trim()
        .parse::<f64>()
        .map_err(|_| ModelError::InvalidNumber(addr))?;
    if !n.is_finite() {
        return Err(ModelError::InvalidNumber(addr));
    }
    Ok(n)
}
