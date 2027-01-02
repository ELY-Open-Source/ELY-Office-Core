//! The look of sparklines. All sparklines of one group share it.
use super::super::styled::sheet_tint;
use crate::Model;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SparkColor {
    Rgb([u8; 3]),
    /// A color of the workbook's theme.
    Theme {
        slot: u8,
        tint: SparkNumber,
    },
}

impl Default for SparkColor {
    fn default() -> Self {
        Self::Rgb([0; 3])
    }
}

impl SparkColor {
    /// Black without the theme.
    pub fn rgb(self, model: &Model) -> [u8; 3] {
        match self {
            Self::Rgb(rgb) => rgb,
            Self::Theme { slot, tint } => model
                .sheet_palette()
                .and_then(|palette| palette.0.get(usize::from(slot)))
                .map_or([0; 3], |&base| sheet_tint(base, tint.get())),
        }
    }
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
    pub series: SparkColor,
    pub axis_color: SparkColor,
    /// Colors of the points that stand out. Of several for one point the first counts.
    pub highest: Option<SparkColor>,
    pub lowest: Option<SparkColor>,
    pub first: Option<SparkColor>,
    pub last: Option<SparkColor>,
    pub negative: Option<SparkColor>,
    /// Every point of a line.
    pub markers: Option<SparkColor>,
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
            series: SparkColor::Rgb([0x37, 0x60, 0x92]),
            axis_color: SparkColor::default(),
            highest: None,
            lowest: None,
            first: None,
            last: None,
            negative: None,
            markers: None,
        }
    }
}
