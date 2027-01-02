//! A color of a sparkline or a conditional format.
use super::super::styled::sheet_tint;
use super::SparkNumber;
use crate::Model;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum SheetColor {
    Rgb([u8; 3]),
    /// A color of the workbook's theme.
    Theme {
        slot: u8,
        tint: SparkNumber,
    },
}

impl Default for SheetColor {
    fn default() -> Self {
        Self::Rgb([0; 3])
    }
}

impl From<[u8; 3]> for SheetColor {
    fn from(rgb: [u8; 3]) -> Self {
        Self::Rgb(rgb)
    }
}

impl SheetColor {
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
