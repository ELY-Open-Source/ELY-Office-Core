use std::collections::BTreeMap;

use super::{ChartFill, ChartLine, ChartShape, ChartText, DataLabels};
use crate::ModelError;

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
    /// Negative bars are filled with white unless a point says otherwise.
    pub invert_negative: bool,
    pub labels: LabelLook,
    pub points: BTreeMap<u32, PointLook>,
    pub trend_name: Option<String>,
    pub trend_line: Option<ChartLine>,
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

impl ChartLook {
    pub(super) fn valid(&self) -> bool {
        self.gap_width.iter().flatten().all(|&n| n <= 500)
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
