mod extended;
mod levels;
mod look;
mod loss;
mod paint;

use std::collections::{BTreeMap, BTreeSet};

use crate::format::{DateSystem, Locale, NumberFormat};
use crate::{
    CalculatedValue, CellAddress, CellKind, CellRange, CellValue, DiagnosticKind, Location, Model,
    ModelError, Object, ObjectId, Relation, Snapshot, Theme, Version,
};
pub use extended::*;
pub use levels::*;
pub use look::*;
pub use loss::*;
pub use paint::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chart {
    pub title: String,
    pub series: Vec<Series>,
    pub primary: Axes,
    pub secondary: Axes,
    pub legend: Option<LegendPosition>,
    pub look: Box<ChartLook>,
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
    pub look: Box<AxisLook>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendPosition {
    Left,
    Right,
    Top,
    Bottom,
    TopRight,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChartKind {
    Column,
    Bar,
    Line,
    Area,
    Scatter,
    Pie,
    Doughnut,
    /// A web with a ray for each category.
    Radar,
    FilledRadar,
}

impl ChartKind {
    pub fn stacks(self) -> bool {
        matches!(self, Self::Column | Self::Bar | Self::Line | Self::Area)
    }

    pub fn is_radar(self) -> bool {
        matches!(self, Self::Radar | Self::FilledRadar)
    }
}

/// What a name, a title or a formula shows when its cells were deleted.
pub const LOST_REFERENCE: &str = "#REF!";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    /// `LOST_REFERENCE` after the cell of the name was deleted.
    pub name: String,
    pub name_cell: Option<CellAddress>,
    pub kind: ChartKind,
    /// None after all of its cells were deleted. Excel 16.0.20625 then draws one point with the value 1.
    pub values: Option<CellRange>,
    /// Several columns or rows are levels, the innermost next to the values.
    pub categories: Option<CellRange>,
    pub pivot: Option<Box<PivotSeries>>,
    pub secondary: bool,
    pub labels: DataLabels,
    pub trendline: Option<Trendline>,
    /// The same for all series of one kind on one axis pair.
    pub stacking: Stacking,
    pub look: SeriesLook,
}

impl Series {
    pub fn new(name: String, kind: ChartKind, values: impl Into<Option<CellRange>>) -> Self {
        Self {
            name,
            kind,
            values: values.into(),
            name_cell: None,
            categories: None,
            pivot: None,
            secondary: false,
            labels: DataLabels::default(),
            trendline: None,
            stacking: Stacking::default(),
            look: SeriesLook::default(),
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
            look: Box::default(),
        }
    }

    /// The place of every series in the automatic colors. All are different.
    pub fn color_indices(&self) -> Vec<u32> {
        let mut used: BTreeSet<_> = self
            .series
            .iter()
            .filter_map(|s| s.look.color_index)
            .collect();
        let mut taken = BTreeSet::new();
        (0..)
            .zip(&self.series)
            .map(|(place, item)| {
                let own = item.look.color_index.filter(|&index| taken.insert(index));
                own.unwrap_or_else(|| {
                    let free = (place..).find(|index| !used.contains(index));
                    let index = free.unwrap_or(place);
                    used.insert(index);
                    index
                })
            })
            .collect()
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        let axes = [&self.primary, &self.secondary];
        if !self.look.valid() || !axes.iter().all(|a| a.x.look.valid() && a.y.look.valid()) {
            return Err(ModelError::InvalidChart);
        }
        // Depth is known for bars, which all have it then or none, and for pies.
        let solid = |item: &Series| item.look.solid.is_some();
        let bars = |item: &Series| matches!(item.kind, ChartKind::Column | ChartKind::Bar);
        let deep = self.look.view.is_some();
        let disc = deep && self.series.iter().all(|s| s.kind == ChartKind::Pie);
        if self
            .series
            .iter()
            .any(|s| solid(s) != (deep && !disc) || deep && !disc && !bars(s))
        {
            return Err(ModelError::InvalidChart);
        }
        let mut groups = BTreeMap::new();
        for item in &self.series {
            let common = (item.stacking, item.look.connected);
            let same = *groups.entry((item.kind, item.secondary)).or_insert(common);
            if same != common
                || item.look.connected && item.kind != ChartKind::Scatter
                || item.stacking != Stacking::None && !item.kind.stacks()
                || !item.look.valid(item.point_count())
                || !item.pivot.as_ref().is_none_or(|pivot| pivot.valid(item))
            {
                return Err(ModelError::InvalidChart);
            }
            let levels = item.category_levels().len();
            if let Some(categories) = item.categories
                && (levels == 0 || levels > 1 && item.kind == ChartKind::Scatter)
            {
                return Err(ModelError::InvalidRange(categories));
            }
            if matches!(item.trendline,Some(Trendline::Polynomial(n)) if !(2..=6).contains(&n))
                || matches!(item.trendline,Some(Trendline::MovingAverage(n)) if !(2..=255).contains(&n))
            {
                return Err(ModelError::InvalidChart);
            }
            let rings = matches!(item.kind, ChartKind::Doughnut | ChartKind::Pie);
            let web = item.kind.is_radar();
            // A web has no room for other kinds.
            if web != self.series[0].kind.is_radar()
                || web && item.trendline.is_some()
                || (rings && (item.secondary || item.trendline.is_some()))
                || (!rings && item.labels.percent)
                || item.look.errors.iter().any(|bars| {
                    rings || web || deep || bars.across && item.kind != ChartKind::Scatter
                })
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
    /// The innermost level.
    pub categories: Option<Vec<Option<String>>>,
    /// The levels above it, the nearest first.
    pub outer: Vec<Vec<CategorySpan>>,
    /// The categories that are numbers. None when any of them is text.
    pub category_numbers: Option<Vec<Option<f64>>>,
    /// Number formats of the first source cell with one.
    pub value_format: Option<String>,
    pub category_format: Option<String>,
    /// Points in hidden rows or columns that the chart leaves out. Empty when all are shown.
    pub hidden: Vec<bool>,
    /// For each of the error bars their own amounts above and below, without those of hidden cells.
    pub errors: Vec<[Vec<Option<f64>>; 2]>,
}

impl SeriesData {
    pub fn is_hidden(&self, point: usize) -> bool {
        self.hidden.get(point).copied().unwrap_or(false)
    }
}

fn count(range: CellRange) -> u64 {
    u64::from(range.row_count) * u64::from(range.column_count)
}

const POINT_LIMIT: u64 = 4_194_304;

/// What a cell means for a chart that wants numbers.
enum Plotted {
    Blank,
    Number(f64),
    Text,
}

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
    /// Whether formats of single points go with their cells when rows are deleted, moved or sorted.
    pub fn chart_points_follow(&self) -> bool {
        self.chart_points_follow
    }

    pub fn set_chart_points_follow(&mut self, follow: bool) {
        self.chart_points_follow = follow;
    }

    /// The theme that the colors and fonts of a chart refer to.
    pub fn chart_theme(&self, id: ObjectId) -> Result<Option<Theme>, ModelError> {
        match self.slide_of(id)? {
            Some(slide) => self.effective_slide_theme(slide),
            None => Ok(self.theme().cloned()),
        }
    }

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
                Some(crate::diagnostics::Output::Formula),
            )?;
        }
        Ok(())
    }
}

impl Snapshot {
    /// What a chart shows for a name or title that is linked to a cell.
    pub fn linked_text(&self, cell: CellAddress) -> Result<Option<String>, ModelError> {
        self.chart_text(cell, &mut (256 * 1024 * 1024), false)
    }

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
                CalculatedValue::Text(s) => Some(copy(&crate::halves::visible(s))?),
                CalculatedValue::Number(n) => Some(n.to_string()),
                CalculatedValue::Blank => None,
                CalculatedValue::Boolean(b) => Some(if *b { "TRUE" } else { "FALSE" }.into()),
                CalculatedValue::Error(code) => Some(copy(code)?),
            });
        }
        // A file may hold a typed value as 0 or 1.
        if table.cell_kind(addr.row, addr.column) == CellKind::Boolean {
            let on = table.value(addr.row, addr.column) == CellValue::Boolean(true);
            return Ok(Some(if on { "TRUE" } else { "FALSE" }.into()));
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

    /// The label in a cell as the worksheet shows it, which Excel stores for several levels.
    fn chart_label(
        &self,
        addr: CellAddress,
        bytes: &mut usize,
        look: &ChartLook,
    ) -> Result<Option<String>, ModelError> {
        let table = self.chart_table(addr)?;
        let code = table.number_format(addr.row, addr.column);
        let (Some(value), Some(code)) = (self.chart_number(addr)?, code) else {
            return self.chart_text(addr, bytes, false);
        };
        let tag = look.language.as_deref();
        let locale = tag.and_then(|tag| Locale::from_tag(tag).ok());
        let system = if look.dates_1904 {
            DateSystem::Excel1904
        } else {
            DateSystem::Excel1900
        };
        let shown = NumberFormat::parse(code).and_then(|format| {
            let value = CalculatedValue::Number(value);
            format.render(&value, locale.unwrap_or(Locale::EnUs), system)
        });
        // A format that cannot show the number leaves the number itself.
        let Ok(shown) = shown else {
            return self.chart_text(addr, bytes, false);
        };
        *bytes = bytes
            .checked_sub(shown.text.len())
            .ok_or(ModelError::ResourceLimit)?;
        Ok(Some(shown.text))
    }

    fn chart_table(&self, addr: CellAddress) -> Result<&crate::Table, ModelError> {
        match self.model().object(addr.table)? {
            Object::Table(table) => Ok(table),
            _ => Err(ModelError::InvalidCell(addr)),
        }
    }

    fn chart_number(&self, addr: CellAddress) -> Result<Option<f64>, ModelError> {
        if let Some(value) = self.checked_result(addr)? {
            return Ok(match value {
                CalculatedValue::Number(n) => Some(*n),
                _ => None,
            });
        }
        let table = self.chart_table(addr)?;
        Ok(match table.value(addr.row, addr.column) {
            CellValue::Number(n) if table.cell_kind(addr.row, addr.column) == CellKind::Number => {
                Some(n)
            }
            _ => None,
        })
    }

    fn chart_error(&self, addr: CellAddress) -> Result<bool, ModelError> {
        if let Some(value) = self.checked_result(addr)? {
            return Ok(matches!(value, CalculatedValue::Error(_)));
        }
        let table = self.chart_table(addr)?;
        Ok(table.cell_kind(addr.row, addr.column) == CellKind::Error)
    }

    fn chart_occupied(&self, addr: CellAddress) -> Result<bool, ModelError> {
        if let Some(value) = self.checked_result(addr)? {
            return Ok(*value != CalculatedValue::Blank);
        }
        let cell = self.chart_table(addr)?.cell(addr.row, addr.column);
        Ok(cell.is_some_and(|cell| !cell.text.is_empty()))
    }

    /// Excel 16.0.20625 plots errors as zero, but leaves out #N/A. `digits` reads numbers from texts.
    fn plotted(&self, addr: CellAddress, digits: bool) -> Result<Plotted, ModelError> {
        let truth = |value| Plotted::Number(f64::from(u8::from(value)));
        let error = |code: &str| match code {
            "#N/A" => Plotted::Blank,
            _ => Plotted::Number(0.),
        };
        if let Some(value) = self.checked_result(addr)? {
            return Ok(match value {
                CalculatedValue::Blank => Plotted::Blank,
                CalculatedValue::Number(number) => Plotted::Number(*number),
                CalculatedValue::Boolean(value) => truth(*value),
                CalculatedValue::Error(code) => error(code),
                CalculatedValue::Text(_) => Plotted::Text,
            });
        }
        Ok(match self.chart_table(addr)?.value(addr.row, addr.column) {
            CellValue::Blank => Plotted::Blank,
            CellValue::Number(number) => Plotted::Number(number),
            CellValue::Boolean(value) => truth(value),
            CellValue::Error(code) => error(&code),
            CellValue::Formula(_) => return Err(ModelError::UnconfirmedCell(addr)),
            CellValue::Text(text) if text.is_empty() => Plotted::Blank,
            CellValue::Text(_) if !digits => Plotted::Text,
            CellValue::Text(text) if text.starts_with('=') => {
                return Err(ModelError::UnconfirmedCell(addr));
            }
            CellValue::Text(text) => match number(&text, addr) {
                Ok(number) => Plotted::Number(number),
                Err(_) => Plotted::Text,
            },
        })
    }

    /// The value of a point. A text counts as zero.
    fn chart_value(&self, addr: CellAddress, digits: bool) -> Result<Option<f64>, ModelError> {
        Ok(match self.plotted(addr, digits)? {
            Plotted::Blank => None,
            Plotted::Number(number) => Some(number),
            Plotted::Text => Some(0.),
        })
    }

    /// The places of scattered points. None if a text among them makes Excel count the points.
    fn chart_places(
        &self,
        range: CellRange,
        digits: bool,
    ) -> Result<Option<Vec<Option<f64>>>, ModelError> {
        let mut places = Vec::with_capacity(count(range) as usize);
        for addr in addresses(range) {
            places.push(match self.plotted(addr, digits)? {
                Plotted::Blank => None,
                Plotted::Number(number) => Some(number),
                Plotted::Text => return Ok(None),
            });
        }
        Ok(Some(places))
    }

    fn chart_format(&self, range: CellRange) -> Result<Option<String>, ModelError> {
        let Some(first) = addresses(range).next() else {
            return Ok(None);
        };
        let table = self.chart_table(first)?;
        Ok(addresses(range)
            .find_map(|at| table.number_format(at.row, at.column))
            .map(str::to_owned))
    }

    fn chart_hidden(&self, range: CellRange) -> Result<Vec<bool>, ModelError> {
        let Some(first) = addresses(range).next() else {
            return Ok(Vec::new());
        };
        let table = self.chart_table(first)?;
        let hidden = |at: CellAddress| {
            table
                .grid()
                .is_some_and(|g| g.rows.is_hidden(at.row) || g.columns.is_hidden(at.column))
                || table
                    .filters()
                    .iter()
                    .any(|filter| filter.excluded.iter().any(|rows| rows.contains(&at.row)))
        };
        let list: Vec<_> = addresses(range).map(hidden).collect();
        Ok(if list.contains(&true) {
            list
        } else {
            Vec::new()
        })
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

    /// Excel 16.0.20625 skips hidden cells, draws nothing for a blank one, and takes text as zero.
    fn error_amounts(
        &self,
        source: Option<&ErrorSource>,
        look: &ChartLook,
        digits: bool,
    ) -> Result<Vec<Option<f64>>, ModelError> {
        let range = match source {
            None => return Ok(Vec::new()),
            Some(ErrorSource::List(list)) => {
                return Ok(list.iter().map(|n| n.map(Scalar::get)).collect());
            }
            Some(ErrorSource::Cells(range)) => *range,
            Some(ErrorSource::Lost) => return Ok(vec![Some(1.)]),
        };
        let hidden = if look.plot_hidden {
            Vec::new()
        } else {
            self.chart_hidden(range)?
        };
        let mut amounts = Vec::with_capacity(count(range) as usize);
        for (index, addr) in addresses(range).enumerate() {
            if hidden.get(index).copied().unwrap_or(false) {
                continue;
            }
            amounts.push(self.chart_value(addr, digits)?);
        }
        Ok(amounts)
    }

    /// The points of a chart that is an object. Its table may hold numbers as text.
    pub fn chart_data(&self, id: ObjectId) -> Result<ChartData, ModelError> {
        match self.model().object(id)? {
            Object::Chart(chart) => self.points(chart, true),
            _ => Err(ModelError::InvalidLocation),
        }
    }

    /// The data of a chart that is no object of its own, such as one above a worksheet.
    pub fn chart_points(&self, chart: &Chart) -> Result<ChartData, ModelError> {
        self.points(chart, false)
    }

    fn points(&self, chart: &Chart, digits: bool) -> Result<ChartData, ModelError> {
        self.model().check_complete()?;
        if chart.series.is_empty() {
            return Err(ModelError::InvalidChart);
        }
        for item in &chart.series {
            let own = [item.values, item.categories, item.name_range()];
            for range in own.into_iter().flatten().chain(item.error_ranges()) {
                match self.model().object(range.table)? {
                    Object::Table(table) if range.fits(table) => {}
                    _ => return Err(ModelError::InvalidRange(range)),
                }
            }
        }
        let mut bytes: usize = 256 * 1024 * 1024;
        let mut remaining = POINT_LIMIT;
        let mut data = Vec::new();
        for item in &chart.series {
            remaining = remaining
                .checked_sub(item.values.map_or(1, count))
                .and_then(|n| n.checked_sub(item.categories.map_or(0, count)))
                .and_then(|n| n.checked_sub(item.error_ranges().map(count).sum()))
                .ok_or(ModelError::ResourceLimit)?;
            let bars = item.look.errors.iter();
            let errors = bars
                .map(|bars| {
                    let [plus, minus] = bars.sources();
                    Ok([
                        self.error_amounts(plus, &chart.look, digits)?,
                        self.error_amounts(minus, &chart.look, digits)?,
                    ])
                })
                .collect::<Result<Vec<_>, ModelError>>()?;
            if let Some(pivot) = &item.pivot {
                bytes = bytes
                    .checked_sub(item.name.len() + pivot.bytes())
                    .ok_or(ModelError::ResourceLimit)?;
                data.push(SeriesData {
                    name: item.name.clone(),
                    values: pivot.values.iter().map(|v| v.map(Scalar::get)).collect(),
                    categories: pivot.categories.clone(),
                    outer: pivot.outer.clone(),
                    category_numbers: None,
                    value_format: pivot.value_format.clone(),
                    category_format: None,
                    hidden: Vec::new(),
                    errors,
                });
                continue;
            }
            let levels = item.category_levels();
            let name = if let Some(cell) = item.name_cell {
                self.chart_text(cell, &mut bytes, false)?
                    .unwrap_or_default()
            } else {
                bytes = bytes
                    .checked_sub(item.name.len())
                    .ok_or(ModelError::ResourceLimit)?;
                item.name.clone()
            };
            let values = match item.values {
                Some(range) => self.chart_column(range, |addr| self.chart_value(addr, digits))?,
                None => vec![Some(1.)],
            };
            let categories = levels
                .first()
                .map(|&range| {
                    self.chart_column(range, |addr| {
                        if levels.len() > 1 {
                            return self.chart_label(addr, &mut bytes, &chart.look);
                        }
                        self.chart_text(addr, &mut bytes, item.kind == ChartKind::Scatter)
                    })
                })
                .transpose()?;
            let hidden = match item.values {
                Some(range) if !chart.look.plot_hidden => self.chart_hidden(range)?,
                _ => Vec::new(),
            };
            let mut outer = Vec::new();
            for &range in levels.iter().skip(1) {
                let labels = self.chart_column(range, |addr| {
                    self.chart_label(addr, &mut bytes, &chart.look)
                })?;
                // Excel reads visible cells only, so a hidden row takes its label along.
                let visible = |index: &usize| !hidden.get(*index).copied().unwrap_or(false);
                let labels = labels.into_iter().enumerate();
                let labels = labels.filter(|(index, _)| visible(index));
                let spans = labels.filter_map(|(first, label)| {
                    Some(CategorySpan {
                        first,
                        label: label?,
                    })
                });
                outer.push(spans.collect());
            }
            let numbers = |range: CellRange| -> Result<Option<Vec<_>>, ModelError> {
                let mut found = false;
                let mut list = Vec::with_capacity(count(range) as usize);
                for addr in addresses(range) {
                    let number = self.chart_number(addr)?;
                    if number.is_none() && self.chart_occupied(addr)? && !self.chart_error(addr)? {
                        return Ok(None);
                    }
                    found |= number.is_some();
                    list.push(number);
                }
                Ok(found.then_some(list))
            };
            let category_numbers = match item.categories {
                _ if levels.len() > 1 => None,
                Some(range) if item.kind == ChartKind::Scatter => {
                    self.chart_places(range, digits)?
                }
                range => range.map(numbers).transpose()?.flatten(),
            };
            data.push(SeriesData {
                category_numbers,
                value_format: item
                    .values
                    .map(|range| self.chart_format(range))
                    .transpose()?
                    .flatten(),
                category_format: item
                    .categories
                    .map(|range| self.chart_format(range))
                    .transpose()?
                    .flatten(),
                hidden,
                errors,
                name,
                values,
                categories,
                outer,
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
