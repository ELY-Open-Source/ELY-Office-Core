//! Conditional formats that draw into the cell.
use super::{ScaleValue, SheetColor};

/// Excel's icon sets, each from the icon of the lowest values to that of the highest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IconSet {
    Arrows3,
    GrayArrows3,
    Flags3,
    Lights3,
    RimmedLights3,
    Signs3,
    Symbols3,
    PlainSymbols3,
    Stars3,
    Triangles3,
    Arrows4,
    GrayArrows4,
    RedToBlack4,
    Rating4,
    Lights4,
    Arrows5,
    GrayArrows5,
    Rating5,
    Quarters5,
    Boxes5,
}

impl IconSet {
    /// With the names of SpreadsheetML and its extension of 2009.
    pub const NAMES: [(Self, &str); 20] = [
        (Self::Arrows3, "3Arrows"),
        (Self::GrayArrows3, "3ArrowsGray"),
        (Self::Flags3, "3Flags"),
        (Self::Lights3, "3TrafficLights1"),
        (Self::RimmedLights3, "3TrafficLights2"),
        (Self::Signs3, "3Signs"),
        (Self::Symbols3, "3Symbols"),
        (Self::PlainSymbols3, "3Symbols2"),
        (Self::Stars3, "3Stars"),
        (Self::Triangles3, "3Triangles"),
        (Self::Arrows4, "4Arrows"),
        (Self::GrayArrows4, "4ArrowsGray"),
        (Self::RedToBlack4, "4RedToBlack"),
        (Self::Rating4, "4Rating"),
        (Self::Lights4, "4TrafficLights"),
        (Self::Arrows5, "5Arrows"),
        (Self::GrayArrows5, "5ArrowsGray"),
        (Self::Rating5, "5Rating"),
        (Self::Quarters5, "5Quarters"),
        (Self::Boxes5, "5Boxes"),
    ];

    pub fn named(name: &str) -> Option<Self> {
        let known = Self::NAMES.iter().find(|(_, known)| *known == name);
        known.map(|(set, _)| *set)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BarAxis {
    /// Where zero lies, when the range has negative and other values.
    #[default]
    Automatic,
    Middle,
    /// Negative values run in the same direction as the others.
    None,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DataBar {
    pub low: ScaleValue,
    pub high: ScaleValue,
    pub color: SheetColor,
    pub shows_value: bool,
    /// Lengths of the lowest and the highest value in percent of the cell.
    pub lengths: [u8; 2],
    pub gradient: bool,
    pub border: Option<SheetColor>,
    /// None takes the color of the other values.
    pub negative: Option<SheetColor>,
    pub negative_border: Option<SheetColor>,
    pub axis: BarAxis,
    pub axis_color: SheetColor,
    /// None follows the worksheet.
    pub right_to_left: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IconRule {
    /// The icon of each step, from the lowest. None leaves the cell without one.
    pub icons: Vec<Option<(IconSet, u8)>>,
    /// Where each step begins. The flag tells whether the limit itself belongs to it.
    pub limits: Vec<(ScaleValue, bool)>,
    pub shows_value: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuleDrawing {
    Bar(DataBar),
    Icons(IconRule),
    /// More properties of a bar in the same file, which its own rule already has.
    Extension,
}

/// Read and drawn, but not edited. The source of the rule can follow its range.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrawnRule {
    pub priority: u32,
    pub stop_if_true: bool,
    pub drawing: RuleDrawing,
}
