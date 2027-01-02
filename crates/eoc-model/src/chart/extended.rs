//! Chart kinds that Office stores as chartex parts, [MS-ODRAWXML] 2.24. Each rule here is
//! Excel's own, taken from its answers and pictures.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    ChartLine, ChartNumberFormat, ChartShape, ChartText, DataLabels, LabelLook, LegendPosition,
    POINT_LIMIT, Scalar, TickMark, count, levels,
};
use crate::{CellAddress, CellRange, ModelError, Snapshot};

mod bins;
mod boxes;
mod steps;
mod style;
mod tree;

pub use bins::{Bin, BinLimit, BinRule, Binning, bins};
pub use boxes::{BoxParts, BoxSummary, Quartiles, summarize};
pub use steps::{ParetoBar, Step, StepKind, pareto, waterfall};
pub use style::{ExtendedStyle, StyledMark, StyledPart};
pub use tree::{Branch, GroupLabels, branches};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedChart {
    pub title: Option<ExtendedTitle>,
    pub series: Vec<ExtendedSeries>,
    pub axes: Vec<ExtendedAxis>,
    pub legend: Option<ExtendedLegend>,
    pub look: Box<ExtendedLook>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DockAlign {
    Near,
    #[default]
    Center,
    Far,
}

/// Where a title or legend stands around the plot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Docking {
    pub side: LegendPosition,
    pub align: DockAlign,
    pub overlay: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedTitle {
    /// None shows the placeholder of the application.
    pub text: Option<String>,
    pub cell: Option<CellAddress>,
    pub docking: Docking,
    pub shape: ChartShape,
    pub font: ChartText,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedLegend {
    pub docking: Docking,
    pub shape: ChartShape,
    pub font: ChartText,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExtendedKind {
    Waterfall {
        /// Lines between neighbouring bars.
        connected: bool,
        totals: BTreeSet<u32>,
    },
    Histogram(Binning),
    /// Bars of equal categories added up.
    Categories,
    /// Running share of the bars of another series, which this line sorts.
    ParetoLine {
        owner: u32,
    },
    BoxWhisker(BoxParts),
    Funnel,
    /// Tiles of nested groups, whose names stand in several columns.
    Treemap(GroupLabels),
    /// Rings of nested groups.
    Sunburst,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedLabels {
    pub shown: DataLabels,
    pub look: Box<LabelLook>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedSeries {
    pub kind: ExtendedKind,
    pub name: String,
    /// The filled cells make the name together, with a space between them.
    pub name_cells: Option<CellRange>,
    /// None for a line that follows another series.
    pub values: Option<CellRange>,
    /// Every row or column is a level of names.
    pub categories: Option<CellRange>,
    /// The points follow each other in a row instead of a column.
    pub across: bool,
    pub hidden: bool,
    /// The axes that the file names for it.
    pub axes: Vec<u32>,
    pub labels: Option<ExtendedLabels>,
    pub shape: ChartShape,
    pub points: BTreeMap<u32, ChartShape>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExtendedScale {
    /// Space between bars as a part of one bar.
    Category { gap: Option<Scalar> },
    Value {
        minimum: Option<Scalar>,
        maximum: Option<Scalar>,
        major: Option<Scalar>,
        minor: Option<Scalar>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExtendedAxis {
    pub id: u32,
    pub scale: ExtendedScale,
    pub hidden: bool,
    pub title: Option<ExtendedTitle>,
    /// Labels show percents.
    pub percent: bool,
    pub labels: bool,
    pub number_format: Option<ChartNumberFormat>,
    pub look: Box<ExtendedAxisLook>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExtendedAxisLook {
    pub major_grid: Option<ChartLine>,
    pub minor_grid: Option<ChartLine>,
    pub major_tick: TickMark,
    pub minor_tick: TickMark,
    pub shape: ChartShape,
    pub font: ChartText,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExtendedLook {
    pub area: ChartShape,
    pub plot: ChartShape,
    /// Kept for the file. Excel does not apply it to the texts of the chart.
    pub font: ChartText,
    /// What everything else falls back to.
    pub style: ExtendedStyle,
}

/// The cells of one series. Places count over the range of its values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtendedData {
    pub name: String,
    /// Text counts as zero and an empty cell as a gap.
    pub values: Vec<Option<f64>>,
    pub categories: Option<Vec<Option<String>>>,
    /// Names of nested groups from the outermost column inwards.
    pub levels: Vec<Vec<Option<String>>>,
    /// The number format of the first value with one.
    pub value_format: Option<String>,
}

impl ExtendedKind {
    /// The names stand in several columns.
    pub fn nested(&self) -> bool {
        matches!(self, Self::Treemap(_) | Self::Sunburst)
    }
}

impl ExtendedSeries {
    /// Every range that the series shows.
    pub fn ranges(&self) -> impl Iterator<Item = CellRange> {
        [self.values, self.categories, self.name_cells]
            .into_iter()
            .flatten()
    }

    /// The name cells of every level, the innermost first.
    pub fn category_levels(&self) -> Vec<CellRange> {
        let names = self.categories;
        names.map_or_else(Vec::new, |names| levels::lines(names, self.across))
    }

    fn depth(&self, range: CellRange) -> u32 {
        if self.across {
            range.row_count
        } else {
            range.column_count
        }
    }
}

impl ExtendedChart {
    /// Every range that the chart shows.
    pub fn ranges(&self) -> impl Iterator<Item = CellRange> {
        let axes = self.axes.iter().filter_map(|axis| axis.title.as_ref());
        let titles = self.title.iter().chain(axes);
        let titles = titles.filter_map(|title| title.cell.map(CellRange::from));
        self.series
            .iter()
            .flat_map(ExtendedSeries::ranges)
            .chain(titles)
    }

    pub fn validate(&self) -> Result<(), ModelError> {
        let valid = |index: usize, series: &ExtendedSeries| {
            let kind = match &series.kind {
                ExtendedKind::ParetoLine { owner } => {
                    *owner as usize != index
                        && series.values.is_none()
                        && self.series.get(*owner as usize).is_some_and(|owner| {
                            matches!(
                                owner.kind,
                                ExtendedKind::Histogram(_) | ExtendedKind::Categories
                            )
                        })
                }
                ExtendedKind::Categories => series.values.is_some() && series.categories.is_some(),
                ExtendedKind::Histogram(how) => series.values.is_some() && how.valid(),
                ExtendedKind::Waterfall { .. }
                | ExtendedKind::BoxWhisker(_)
                | ExtendedKind::Funnel => series.values.is_some(),
                ExtendedKind::Treemap(_) | ExtendedKind::Sunburst => {
                    series.values.is_some() && series.categories.is_some()
                }
            };
            kind && series.values.is_none_or(|range| series.depth(range) == 1)
        };
        let scale = |axis: &ExtendedAxis| match axis.scale {
            ExtendedScale::Category { gap } => gap.is_none_or(|n| (0. ..=5.).contains(&n.get())),
            ExtendedScale::Value {
                minimum,
                maximum,
                major,
                minor,
            } => {
                let positive = |n: Option<Scalar>| n.is_none_or(|n| n.get() > 0.);
                positive(major)
                    && positive(minor)
                    && !minimum
                        .zip(maximum)
                        .is_some_and(|(low, high)| low.get() >= high.get())
            }
        };
        // The text of a title and its font are stored as one, so a font needs a text of its own.
        let axes = self.axes.iter().filter_map(|axis| axis.title.as_ref());
        let titled = |title: &ExtendedTitle| {
            title.font == ChartText::default() || title.text.is_some() && title.cell.is_none()
        };
        let mut ids = BTreeSet::new();
        if self.series.is_empty()
            || !self.series.iter().enumerate().all(|(i, s)| valid(i, s))
            || !self.axes.iter().all(|a| ids.insert(a.id) && scale(a))
            || !self.title.iter().chain(axes).all(titled)
        {
            return Err(ModelError::InvalidChart);
        }
        Ok(())
    }
}

impl Snapshot {
    /// The shown texts of several cells as one name, one column after the other.
    pub fn linked_texts(&self, range: CellRange) -> Result<Option<String>, ModelError> {
        self.joined_text(range, &mut (256 * 1024 * 1024))
    }

    fn joined_text(
        &self,
        range: CellRange,
        bytes: &mut usize,
    ) -> Result<Option<String>, ModelError> {
        let mut parts = Vec::new();
        for column in 0..range.column_count {
            for row in 0..range.row_count {
                let cell = CellAddress {
                    table: range.table,
                    row: range.first_row + row,
                    column: range.first_column + column,
                };
                let text = self.chart_text(cell, bytes, false)?;
                parts.extend(text.filter(|text| !text.is_empty()));
            }
        }
        Ok((!parts.is_empty()).then(|| parts.join(" ")))
    }

    /// The cells of every series, in the order of the chart.
    pub fn extended_chart_data(
        &self,
        chart: &ExtendedChart,
    ) -> Result<Vec<ExtendedData>, ModelError> {
        chart.validate()?;
        self.model().check_complete()?;
        let mut bytes = 256 * 1024 * 1024;
        let mut remaining = POINT_LIMIT;
        let mut data = Vec::with_capacity(chart.series.len());
        for series in &chart.series {
            for range in series.ranges() {
                remaining = remaining
                    .checked_sub(count(range))
                    .ok_or(ModelError::ResourceLimit)?;
            }
            let name = match series.name_cells {
                Some(range) => self.joined_text(range, &mut bytes)?.unwrap_or_default(),
                None => series.name.clone(),
            };
            let values = series.values.map(|range| {
                self.chart_column(range, |addr| {
                    let text = self.chart_text(addr, &mut bytes, true)?;
                    let value = self.chart_number(addr)?;
                    Ok(text.map(|_| value.unwrap_or(0.)))
                })
            });
            let mut values = values.transpose()?.unwrap_or_default();
            let mut names = Vec::new();
            for range in series.category_levels() {
                names.push(
                    self.chart_column(range, |addr| self.chart_text(addr, &mut bytes, false))?,
                );
            }
            let (mut categories, mut levels) = (None, Vec::new());
            match series.kind {
                ExtendedKind::Treemap(_) | ExtendedKind::Sunburst => {
                    let points = names.first().map_or(0, Vec::len);
                    let name = series.name_cells.map_or(0, count) as usize;
                    // Excel draws nothing when a value or a name cell has no group.
                    if values.len().max(name) <= points {
                        values.resize(points, None);
                        names.reverse();
                        levels = names;
                    } else {
                        values.clear();
                    }
                }
                // Excel adds up by the outermost names, and counts them without a value for each.
                ExtendedKind::Categories => {
                    categories = names.pop();
                    let points = categories.as_ref().map_or(0, Vec::len);
                    if values.len() != points {
                        values = vec![Some(1.); points];
                    }
                }
                _ => {
                    categories = (!names.is_empty()).then(|| names.swap_remove(0));
                    let name = series.name_cells.map_or(0, count) as usize;
                    let points = categories.as_ref().map_or(0, Vec::len).max(name);
                    let drawn = matches!(
                        series.kind,
                        ExtendedKind::Waterfall { .. } | ExtendedKind::Funnel
                    );
                    if values.len() < points && drawn {
                        values.fill(None);
                    }
                    let points = points.max(values.len());
                    if !matches!(series.kind, ExtendedKind::Histogram(_)) {
                        values.resize(points, None);
                    }
                    if let Some(names) = &mut categories {
                        names.resize(points, None);
                    }
                }
            }
            let format = series.values.map(|range| self.chart_format(range));
            data.push(ExtendedData {
                name,
                values,
                categories,
                levels,
                value_format: format.transpose()?.flatten(),
            });
        }
        Ok(data)
    }
}
