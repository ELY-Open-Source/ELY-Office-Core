//! Settings of charts that the file format of a document cannot hold.
use super::{Chart, Series};
use crate::{ChangeSet, Model, ModelError, Object, SheetDrawing, SheetGraphic, Theme};

crate::limits::listed! {
/// A setting of a chart that a file format does not hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChartDetail {
    /// The values below the chart.
    DataTable,
    /// The angles and the depth in which a chart is seen. That it has depth is kept.
    View,
    /// Cones and pyramids that end at the highest value. They end at their own.
    BodyToMaximum,
    /// Error bars of more or less than one standard deviation, or with a list of amounts.
    ErrorBars,
    /// Error bars without a line at their ends. They get one.
    OpenErrorBars,
    /// Series that a pie keeps without showing them.
    HiddenSeries,
    NoSeries,
    /// Values whose cells were deleted.
    LostValues,
    /// Lying and standing bars in one chart.
    MixedBars,
    CategoryLevels,
    /// Series with other categories than the ones before them.
    SeriesCategories,
    PivotTable,
    /// The name of the series in its labels.
    SeriesInLabels,
    LabelPosition,
    /// Polynomials and moving averages.
    Trendline,
    TrendlineName,
    RoundedCorners,
    Style,
    /// Dates that count from 1904.
    DateSystem,
    VaryColors,
    InvertNegative,
    TitleOverlay,
    LegendOverlay,
    LegendEntries,
    Color,
    TextColor,
    Gradient,
    Dash,
    Font,
    MarkerSymbol,
    MarkerColors,
    DateAxis,
    DisplayUnit,
    LogBase,
    CrossBetween,
    LabelStep,
    TickStep,
    /// A smaller step that does not divide the larger one.
    MinorStep,
    // What follows names changes of charts that stay in their file as they are.
    Kind,
    Title,
    Legend,
    Axes,
    Look,
    SeriesName,
    SeriesLook,
    SeriesCount,
    /// The cells that the chart reads.
    Cells,
    /// The place of the chart on its worksheet, or its name.
    Place,
    Added,
    Removed,
}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChartLoss {
    /// None for a setting of the whole chart.
    pub series: Option<u32>,
    pub detail: ChartDetail,
}

impl From<ChartDetail> for ChartLoss {
    fn from(detail: ChartDetail) -> Self {
        Self {
            series: None,
            detail,
        }
    }
}

/// What the file format of a document does with changed charts.
#[derive(Clone, Copy, Debug)]
pub enum ChartRules {
    /// Lists the settings without a form in the file, for the theme that the chart uses.
    Settings(fn(&Chart, Option<&Theme>) -> Vec<ChartLoss>),
    /// Charts on worksheets stay as they are in the file.
    Stored,
}

fn same_cells(series: &mut Series, other: &Series) {
    series.values = other.values;
    series.categories = other.categories;
    series.name_cell = other.name_cell;
    let own = series.look.errors.iter_mut().flat_map(|b| b.ranges_mut());
    let others = other.look.errors.iter().flat_map(|bars| bars.ranges());
    own.zip(others).for_each(|(own, other)| *own = other);
}

/// What a new form of a chart changes, apart from the cells that it reads.
fn changed_settings(old: &Chart, new: &Chart) -> Vec<ChartLoss> {
    let mut found = Vec::new();
    for (changed, detail) in [
        (old.title != new.title, ChartDetail::Title),
        (old.legend != new.legend, ChartDetail::Legend),
        (
            (&old.primary, &old.secondary) != (&new.primary, &new.secondary),
            ChartDetail::Axes,
        ),
        (old.look != new.look, ChartDetail::Look),
        (
            old.series.len() != new.series.len(),
            ChartDetail::SeriesCount,
        ),
    ] {
        if changed {
            found.push(detail.into());
        }
    }
    for (place, (old, new)) in old.series.iter().zip(&new.series).enumerate() {
        let mut moved = new.clone();
        same_cells(&mut moved, old);
        // Points that went with their cells take their formats along.
        let mut kept = old.clone();
        let count = new.point_count();
        kept.look
            .points
            .retain(|&point, _| u64::from(point) < count);
        let detail = if old.kind != new.kind {
            ChartDetail::Kind
        } else if old.name != new.name {
            ChartDetail::SeriesName
        } else if kept != moved {
            ChartDetail::SeriesLook
        } else {
            continue;
        };
        found.push(ChartLoss {
            series: Some(place as u32),
            detail,
        });
    }
    found
}

/// The first series that no longer knows some of its cells.
fn lost_cells(old: &Chart, new: &Chart) -> Option<u32> {
    let known = |series: &Series| {
        let own = [series.values, series.categories];
        let own = own.iter().flatten().count() + usize::from(series.name_cell.is_some());
        let errors = series.look.errors.iter();
        own + errors.map(|bars| bars.ranges().count()).sum::<usize>()
    };
    let mut pairs = old.series.iter().zip(&new.series);
    let place = pairs.position(|(old, new)| known(new) < known(old))?;
    Some(place as u32)
}

/// The charts among the drawings of a worksheet that are not as before, by their places.
pub fn changed_charts(before: &[SheetDrawing], after: &[SheetDrawing]) -> Vec<(u32, ChartLoss)> {
    fn chart(drawing: &SheetDrawing) -> Option<&Chart> {
        match &drawing.graphic {
            SheetGraphic::Chart(chart) => Some(chart),
            _ => None,
        }
    }
    let mut found = Vec::new();
    if std::ptr::eq(before, after) {
        return found;
    }
    let same_count = before.len() == after.len();
    let partner = |all: &'_ [SheetDrawing], place: usize, name: &str| {
        if same_count {
            Some(place)
        } else {
            all.iter().position(|drawing| drawing.name == name)
        }
    };
    for (place, drawing) in after.iter().enumerate() {
        let Some(new) = chart(drawing) else {
            continue;
        };
        let old = partner(before, place, &drawing.name).map(|at| &before[at]);
        let Some((old, was)) = old.and_then(|old| Some((old, chart(old)?))) else {
            found.push((place as u32, ChartDetail::Added.into()));
            continue;
        };
        if old == drawing {
            continue;
        }
        if let Some(series) = lost_cells(was, new) {
            let detail = ChartDetail::Cells;
            let series = Some(series);
            found.push((place as u32, ChartLoss { series, detail }));
            continue;
        }
        let settings = changed_settings(was, new);
        if !settings.is_empty() {
            found.extend(settings.into_iter().map(|loss| (place as u32, loss)));
        } else if was != new {
            found.push((place as u32, ChartDetail::Cells.into()));
        } else {
            found.push((place as u32, ChartDetail::Place.into()));
        }
    }
    for (place, drawing) in before.iter().enumerate() {
        let left = partner(after, place, &drawing.name).and_then(|at| chart(&after[at]));
        if chart(drawing).is_some() && left.is_none() {
            found.push((place as u32, ChartDetail::Removed.into()));
        }
    }
    found
}

impl ChartLoss {
    /// Rows and columns that come and go do this to a chart without touching its settings.
    pub fn follows_cells(self) -> bool {
        // A series is named only when it has lost its cells.
        self.series.is_none()
            && matches!(
                self.detail,
                ChartDetail::Cells | ChartDetail::Place | ChartDetail::Added | ChartDetail::Removed
            )
    }
}

impl Model {
    /// States what the file format does with changed charts. Edits that it would lose are refused.
    pub fn limit_charts(&mut self, rules: ChartRules) {
        self.chart_rules = Some(rules);
    }

    /// Refuses a change that gives a chart a setting without a form in the file.
    pub(crate) fn check_charts(&self, after: &Self, changes: &ChangeSet) -> Result<(), ModelError> {
        let Some(rules) = self.chart_rules else {
            return Ok(());
        };
        for &id in changes.inserted.iter().chain(&changes.updated) {
            let (before, now) = (self.object(id).ok(), after.object(id).ok());
            let lost = match (rules, before, now) {
                (ChartRules::Settings(lost), before, Some(Object::Chart(new))) => {
                    let theme = after.chart_theme(id)?;
                    // A copy keeps what the file holds of its original.
                    let origin = || self.object(after.copy_source(id)?).ok();
                    let old = match before.or_else(origin) {
                        Some(Object::Chart(old)) if old == new => continue,
                        Some(Object::Chart(old)) => lost(old, theme.as_ref()),
                        _ => Vec::new(),
                    };
                    let mut lost = lost(new, theme.as_ref()).into_iter();
                    lost.find(|loss| !old.contains(loss)).map(|l| (None, l))
                }
                (ChartRules::Stored, Some(Object::Table(old)), Some(Object::Table(new))) => {
                    let changed = changed_charts(old.drawings(), new.drawings());
                    let mut changed = changed.into_iter();
                    let own = changed.find(|(_, loss)| !loss.follows_cells());
                    own.map(|(drawing, loss)| (Some(drawing), loss))
                }
                _ => None,
            };
            if let Some((drawing, loss)) = lost {
                return Err(ModelError::chart_loss(id, drawing, loss));
            }
        }
        Ok(())
    }
}
