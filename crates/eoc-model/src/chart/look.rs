use std::collections::BTreeMap;

use super::{Axis, ChartFill, ChartLine, ChartShape, ChartText, DataLabels};
use crate::{CellRange, ModelError};

/// A finite number compared by its bits.
#[derive(Clone, Copy, Debug)]
pub struct Scalar(f64);

impl Scalar {
    pub fn new(value: f64) -> Result<Self, ModelError> {
        value
            .is_finite()
            .then_some(Self(if value == 0. { 0. } else { value }))
            .ok_or(ModelError::InvalidChart)
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl PartialEq for Scalar {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for Scalar {}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Stacking {
    /// Bars stand side by side, lines and areas start from the axis.
    #[default]
    None,
    Stacked,
    Percent,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Blanks {
    #[default]
    Gap,
    Zero,
    Span,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChartNumberFormat {
    pub code: String,
    /// The format follows the source cells, and `code` is the last known one.
    pub linked: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TickMark {
    #[default]
    None,
    Inside,
    Outside,
    Cross,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TickLabels {
    #[default]
    NextToAxis,
    Low,
    High,
    None,
}

/// Where this axis meets the other one, in values of the other axis.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Crossing {
    /// At zero or the start, and at the far side for a secondary axis.
    #[default]
    Automatic,
    /// At zero or the start on any axis.
    Origin,
    Minimum,
    Maximum,
    At(Scalar),
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum TimeUnit {
    Days,
    Months,
    Years,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DateScale {
    pub base: Option<TimeUnit>,
    pub major: Option<TimeUnit>,
    pub minor: Option<TimeUnit>,
}

/// Every None is chosen from the data.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AxisScale {
    pub minimum: Option<Scalar>,
    pub maximum: Option<Scalar>,
    pub major: Option<Scalar>,
    pub minor: Option<Scalar>,
    pub log_base: Option<Scalar>,
    /// Labels show the values divided by this number.
    pub unit: Option<Scalar>,
    /// Categories are serial dates placed by time.
    pub dates: Option<DateScale>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AxisLook {
    pub scale: AxisScale,
    pub number_format: Option<ChartNumberFormat>,
    pub major_tick: TickMark,
    pub minor_tick: TickMark,
    pub labels: TickLabels,
    pub major_grid: Option<ChartLine>,
    pub minor_grid: Option<ChartLine>,
    pub crossing: Crossing,
    /// Whether values cross between categories. None follows the chart type.
    pub between: Option<bool>,
    /// Every how many categories a label or a tick stands.
    pub label_step: Option<u32>,
    pub tick_step: Option<u32>,
    /// Levels of categories share one label instead of standing below each other in groups.
    pub flat_levels: bool,
    pub line: Option<ChartLine>,
    pub text: ChartText,
    pub title: TitleLook,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TitleLook {
    /// The title is the name of the only series. The stored text is empty.
    pub automatic: bool,
    pub overlay: bool,
    pub shape: ChartShape,
    pub text: ChartText,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LegendLook {
    pub overlay: bool,
    pub shape: ChartShape,
    pub text: ChartText,
    /// Entries left out, counted over the series and then the trend lines.
    pub hidden: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LabelPosition {
    BestFit,
    Center,
    InsideBase,
    InsideEnd,
    OutsideEnd,
    Left,
    Right,
    Above,
    Below,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LabelLook {
    pub position: Option<LabelPosition>,
    pub number_format: Option<ChartNumberFormat>,
    pub separator: Option<String>,
    pub legend_key: bool,
    pub shape: ChartShape,
    pub text: ChartText,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MarkerSymbol {
    None,
    Circle,
    Square,
    Diamond,
    Triangle,
    Cross,
    Plus,
    Star,
    Dash,
    Dot,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChartMarker {
    pub symbol: Option<MarkerSymbol>,
    /// Points, from 2 to 72.
    pub size: Option<u8>,
    pub shape: ChartShape,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PointLabel {
    pub deleted: bool,
    pub shown: DataLabels,
    pub look: LabelLook,
    /// Text that replaces the values.
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PointLook {
    pub shape: ChartShape,
    pub marker: ChartMarker,
    /// Distance of a slice from the center in percent of the radius.
    pub explosion: Option<u32>,
    pub label: Option<PointLabel>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SeriesLook {
    /// The place in the automatic colors. None is the place in the chart.
    pub color_index: Option<u32>,
    /// Lines join the points of a scatter series. The same for all of them on one axis pair.
    pub connected: bool,
    pub shape: ChartShape,
    pub marker: ChartMarker,
    pub smooth: bool,
    pub explosion: Option<u32>,
    /// The body of a bar in a chart with a `view`.
    pub solid: Option<BarShape>,
    /// Negative bars are filled with white unless a point says otherwise.
    pub invert_negative: bool,
    pub labels: LabelLook,
    pub points: BTreeMap<u32, PointLook>,
    pub trend_name: Option<String>,
    pub trend_line: Option<ChartLine>,
    /// At most one for each direction.
    pub errors: Vec<ErrorBars>,
}

/// Lines through the points of a series that show how far a value may be off.
/// ECMA-376 Part 1, 21.2.2.55.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ErrorBars {
    /// They follow the x values of a scatter series.
    pub across: bool,
    pub sides: ErrorSides,
    pub amount: ErrorAmount,
    /// A short line closes each end.
    pub capped: bool,
    pub line: Option<ChartLine>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorSides {
    Both,
    Plus,
    Minus,
}

/// One amount for each shown point, or a single one for all of them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ErrorSource {
    Cells(CellRange),
    List(Vec<Option<Scalar>>),
    /// Its cells were deleted. Excel takes 1 for it.
    Lost,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ErrorAmount {
    Fixed(Scalar),
    /// Of each value.
    Percent(Scalar),
    /// This many standard deviations of all values.
    Deviations(Scalar),
    /// The standard error of all values.
    Standard,
    /// Amounts of their own. A side without any is not drawn.
    Own {
        plus: Option<ErrorSource>,
        minus: Option<ErrorSource>,
    },
}

impl ErrorBars {
    /// The amounts above and below the values, where they are given one by one.
    pub fn sources(&self) -> [Option<&ErrorSource>; 2] {
        match &self.amount {
            ErrorAmount::Own { plus, minus } => [plus.as_ref(), minus.as_ref()],
            _ => [None, None],
        }
    }

    pub fn ranges(&self) -> impl Iterator<Item = CellRange> + '_ {
        let sources = self.sources().into_iter().flatten();
        sources.filter_map(|source| match source {
            ErrorSource::Cells(range) => Some(*range),
            ErrorSource::List(_) | ErrorSource::Lost => None,
        })
    }

    pub fn ranges_mut(&mut self) -> impl Iterator<Item = &mut CellRange> {
        let sources = match &mut self.amount {
            ErrorAmount::Own { plus, minus } => [plus.as_mut(), minus.as_mut()],
            _ => [None, None],
        };
        let sources = sources.into_iter().flatten();
        sources.filter_map(|source| match source {
            ErrorSource::Cells(range) => Some(range),
            ErrorSource::List(_) | ErrorSource::Lost => None,
        })
    }

    fn valid(&self) -> bool {
        let amount = match &self.amount {
            ErrorAmount::Fixed(n) | ErrorAmount::Percent(n) | ErrorAmount::Deviations(n) => n.get(),
            ErrorAmount::Standard | ErrorAmount::Own { .. } => 0.,
        };
        if self
            .ranges()
            .any(|range| range.row_count > 1 && range.column_count > 1)
        {
            return false;
        }
        let line = self.line.clone();
        let shape = ChartShape {
            line,
            ..ChartShape::default()
        };
        amount >= 0. && shape.valid()
    }
}

/// The body of a bar with depth, ECMA-376 Part 1, 21.2.3.47. The last two end at the highest value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BarShape {
    Box,
    Cylinder,
    Cone,
    Pyramid,
    ConeToMax,
    PyramidToMax,
}

/// ECMA-376 Part 1, 21.2.2.228. Angles are degrees and sizes percent of the width of the chart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct View3d {
    pub elevation: i8,
    pub rotation: u16,
    /// None is chosen by the application.
    pub height: Option<u16>,
    pub depth: u16,
    /// Depth is a slanted shift and the front stays undistorted.
    pub right_angled: bool,
    /// Twice the field of view, without right angles.
    pub perspective: u8,
    /// Space between rows of bars in percent of their depth.
    pub gap_depth: Option<u16>,
    /// Series stand behind each other instead of side by side.
    pub rows: bool,
}

impl Default for View3d {
    /// The values of missing elements.
    fn default() -> Self {
        Self {
            elevation: 0,
            rotation: 0,
            height: None,
            depth: 100,
            right_angled: false,
            perspective: 30,
            gap_depth: None,
            rows: false,
        }
    }
}

/// The parts of a pivot table whose fields its chart shows as buttons, [MS-ODRAWXML] 2.7.3.4.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PivotButtons {
    pub filters: bool,
    pub categories: bool,
    pub values: bool,
    /// Above the legend.
    pub series: bool,
    /// Buttons that open and close groups, 2.22.3.10.
    pub groups: bool,
}

/// Display settings of the whole chart. Index 0 is the primary axis pair, 1 the secondary.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ChartLook {
    /// Language of the text the chart file holds.
    pub language: Option<String>,
    /// Space between bar groups in percent of one bar, at most 500.
    pub gap_width: [Option<u16>; 2],
    /// How far bars of one group cover each other in percent, from -100 to 100.
    /// None is 100 for stacked bars and 0 for others.
    pub overlap: [Option<i8>; 2],
    pub blanks: Blanks,
    /// Rows and columns hidden in the source are plotted as well.
    pub plot_hidden: bool,
    /// Points of a single series have different colors. None follows the chart type.
    pub vary_colors: Option<bool>,
    /// Clockwise from the top in degrees.
    pub first_angle: u16,
    /// Percent of the outer diameter.
    pub hole_size: Option<u8>,
    pub rounded: bool,
    /// Serial dates count from 1904.
    pub dates_1904: bool,
    /// The number of a built-in style, from 1 to 48.
    pub style: Option<u8>,
    pub area: ChartShape,
    pub plot: ChartShape,
    pub text: ChartText,
    pub title: TitleLook,
    pub legend: LegendLook,
    pub pivot_buttons: Option<PivotButtons>,
    /// How a chart with depth is seen. None is a flat chart.
    pub view: Option<View3d>,
    /// Names the series that stand behind each other.
    pub rows_axis: Option<Axis>,
    /// The values below the chart.
    pub table: Option<DataTable>,
}

/// ECMA-376 Part 1, 21.2.2.54.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DataTable {
    /// Lines between the rows, between the columns, and around the table and its headings.
    pub horizontal: bool,
    pub vertical: bool,
    pub outline: bool,
    /// The samples of the legend stand before the names.
    pub keys: bool,
    pub shape: ChartShape,
    pub text: ChartText,
}

fn valid_fill(fill: &Option<ChartFill>) -> bool {
    match fill {
        Some(ChartFill::Linear { stops, .. }) => {
            stops.len() > 1
                && stops.iter().all(|s| s.0 <= 100_000)
                && stops.is_sorted_by_key(|s| s.0)
        }
        _ => true,
    }
}

impl ChartShape {
    fn valid(&self) -> bool {
        valid_fill(&self.fill)
            && self.line.as_ref().is_none_or(|line| {
                valid_fill(&line.fill) && line.width_emu.is_none_or(|w| w <= 20_116_800)
            })
    }
}

impl ChartText {
    fn valid(&self) -> bool {
        self.size_hundredths_pt
            .is_none_or(|n| (100..=400_000).contains(&n))
            && valid_fill(&self.color)
    }
}

impl ChartNumberFormat {
    fn valid(&self) -> bool {
        !self.code.is_empty() && crate::format::NumberFormat::parse(&self.code).is_ok()
    }
}

impl ChartMarker {
    fn valid(&self) -> bool {
        self.size.is_none_or(|n| (2..=72).contains(&n)) && self.shape.valid()
    }
}

impl LabelLook {
    fn valid(&self) -> bool {
        self.number_format
            .as_ref()
            .is_none_or(ChartNumberFormat::valid)
            && self.shape.valid()
            && self.text.valid()
    }
}

impl SeriesLook {
    pub(super) fn valid(&self, points: u64) -> bool {
        self.shape.valid()
            && self.marker.valid()
            && self.labels.valid()
            && self.errors.iter().all(ErrorBars::valid)
            && !matches!(&self.errors[..], [a, b, more @ ..] if a.across == b.across || !more.is_empty())
            && self.points.iter().all(|(&index, point)| {
                u64::from(index) < points
                    && point.shape.valid()
                    && point.marker.valid()
                    && point.label.as_ref().is_none_or(|l| l.look.valid())
            })
    }
}

impl AxisLook {
    pub(super) fn valid(&self) -> bool {
        let s = self.scale;
        let positive = |n: Option<Scalar>| n.is_none_or(|n| n.get() > 0.);
        positive(s.major)
            && positive(s.unit)
            && positive(s.minor)
            && s.log_base
                .is_none_or(|n| (2.0..=1000.).contains(&n.get()) && s.dates.is_none())
            && !s
                .minimum
                .zip(s.maximum)
                .is_some_and(|(low, high)| low.get() >= high.get())
            && self.label_step != Some(0)
            && self.tick_step != Some(0)
            && self
                .number_format
                .as_ref()
                .is_none_or(ChartNumberFormat::valid)
            && self.text.valid()
            && self.title.text.valid()
            && self.title.shape.valid()
    }
}

impl View3d {
    /// The ranges of ECMA-376 Part 1, 21.2.3.
    fn valid(&self) -> bool {
        (-90..=90).contains(&self.elevation)
            && self.rotation <= 360
            && self.height.is_none_or(|n| (5..=500).contains(&n))
            && (20..=2000).contains(&self.depth)
            && self.perspective <= 240
            && self.gap_depth.is_none_or(|n| n <= 500)
    }
}

impl ChartLook {
    pub(super) fn valid(&self) -> bool {
        self.gap_width.iter().flatten().all(|&n| n <= 500)
            && self.view.as_ref().is_none_or(View3d::valid)
            && self.rows_axis.as_ref().is_none_or(|axis| axis.look.valid())
            && self
                .table
                .as_ref()
                .is_none_or(|table| table.shape.valid() && table.text.valid())
            && self
                .overlap
                .iter()
                .flatten()
                .all(|n| (-100..=100).contains(n))
            && self.first_angle <= 360
            && self.hole_size.is_none_or(|n| (1..=90).contains(&n))
            && self.style.is_none_or(|n| (1..=48).contains(&n))
            && [
                &self.area,
                &self.plot,
                &self.title.shape,
                &self.legend.shape,
            ]
            .into_iter()
            .all(ChartShape::valid)
            && [&self.text, &self.title.text, &self.legend.text]
                .into_iter()
                .all(ChartText::valid)
    }
}
