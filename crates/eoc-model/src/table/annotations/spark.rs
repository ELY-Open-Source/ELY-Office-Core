//! The look of sparklines. All sparklines of one group share it.
use super::SheetColor;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SparkKind {
    #[default]
    Line,
    Column,
    WinLoss,
}

/// What an empty source cell does to a line.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SparkGaps {
    Gap,
    #[default]
    Zero,
    Connect,
}

/// A finite number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SparkNumber(f64);

impl Eq for SparkNumber {}

impl Ord for SparkNumber {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Both zeros are equal, as in the comparison of floats.
        (self.0 + 0.).total_cmp(&(other.0 + 0.))
    }
}

impl PartialOrd for SparkNumber {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl SparkNumber {
    pub fn new(value: f64) -> Option<Self> {
        value.is_finite().then_some(Self(value))
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

/// One end of the value axis.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SparkLimit {
    /// From the values of each sparkline.
    #[default]
    Own,
    /// From the values of the whole group.
    Group,
    Fixed(SparkNumber),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SparkLook {
    pub kind: SparkKind,
    pub gaps: SparkGaps,
    /// Thickness of a line in points.
    pub weight: SparkNumber,
    pub low: SparkLimit,
    pub high: SparkLimit,
    /// A line at zero where the values have both signs.
    pub axis: bool,
    pub backwards: bool,
    /// Hidden source cells count as well.
    pub hidden_cells: bool,
    pub series: SheetColor,
    pub axis_color: SheetColor,
    /// Colors of the points that stand out. Of several for one point the first counts.
    pub highest: Option<SheetColor>,
    pub lowest: Option<SheetColor>,
    pub first: Option<SheetColor>,
    pub last: Option<SheetColor>,
    pub negative: Option<SheetColor>,
    /// Every point of a line.
    pub markers: Option<SheetColor>,
}

impl Default for SparkLook {
    fn default() -> Self {
        Self {
            kind: SparkKind::default(),
            gaps: SparkGaps::default(),
            weight: SparkNumber(0.75),
            low: SparkLimit::default(),
            high: SparkLimit::default(),
            axis: false,
            backwards: false,
            hidden_cells: false,
            // The color of a new sparkline in Excel.
            series: SheetColor::Rgb([0x37, 0x60, 0x92]),
            axis_color: SheetColor::default(),
            highest: None,
            lowest: None,
            first: None,
            last: None,
            negative: None,
            markers: None,
        }
    }
}
