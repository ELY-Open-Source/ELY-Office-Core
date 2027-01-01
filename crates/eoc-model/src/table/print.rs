//! Sheet-local print coordinates use zero-based, half-open ranges and integer EMUs.
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use super::{SheetBanners, Table, TableError};
use crate::Orientation;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrintArea {
    pub rows: Range<u32>,
    pub columns: Range<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PrintScale {
    Percent(u16),
    /// Zero leaves that axis unconstrained.
    Fit {
        width: u32,
        height: u32,
    },
    /// Maximum total pages for each independent print area.
    Pages(u32),
}

impl Default for PrintScale {
    fn default() -> Self {
        Self::Percent(100)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PrintOrder {
    #[default]
    DownThenOver,
    OverThenDown,
}

/// Dimensions before applying the page orientation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintPaper {
    pub width: u64,
    pub height: u64,
}

impl PrintPaper {
    pub const A3: Self = Self {
        width: 10_692_000,
        height: 15_120_000,
    };
    pub const A4: Self = Self {
        width: 7_560_000,
        height: 10_692_000,
    };
    pub const A5: Self = Self {
        width: 5_328_000,
        height: 7_560_000,
    };
    pub const LETTER: Self = Self {
        width: 7_772_400,
        height: 10_058_400,
    };
    pub const LEGAL: Self = Self {
        width: 7_772_400,
        height: 12_801_600,
    };
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetPrintSettings {
    pub print: bool,
    /// Empty uses visible sheet content. Each explicit rectangle starts on a new page.
    pub areas: Vec<PrintArea>,
    pub repeat_rows: Option<Range<u32>>,
    pub repeat_columns: Option<Range<u32>>,
    /// Increasing indices of the first row or column on the next page.
    pub row_breaks: Vec<u32>,
    pub column_breaks: Vec<u32>,
    pub scale: PrintScale,
    pub orientation: Orientation,
    pub paper: PrintPaper,
    /// Top, right, bottom and left on the oriented page.
    pub margins: [u64; 4],
    pub order: PrintOrder,
    pub banners: SheetBanners,
    /// Number printed on the first page. Without one, numbers continue from the sheet before.
    pub first_page: Option<u32>,
    pub gridlines: bool,
    /// Column letters and row numbers beside the cells.
    pub headings: bool,
    /// Horizontally and vertically on the area between the margins.
    pub centered: [bool; 2],
}

impl Default for SheetPrintSettings {
    fn default() -> Self {
        Self {
            print: true,
            areas: Vec::new(),
            repeat_rows: None,
            repeat_columns: None,
            row_breaks: Vec::new(),
            column_breaks: Vec::new(),
            scale: PrintScale::default(),
            orientation: Orientation::default(),
            paper: PrintPaper::A4,
            margins: [685_800, 640_080, 685_800, 640_080],
            order: PrintOrder::default(),
            banners: SheetBanners::default(),
            first_page: None,
            gridlines: false,
            headings: false,
            centered: [false; 2],
        }
    }
}

impl SheetPrintSettings {
    /// Distance of the header or footer from the paper edge where it takes its room from the margin.
    pub fn banner_distance(&self, footer: bool) -> u64 {
        let edge = if footer { 2 } else { 0 };
        self.banners.margins[usize::from(footer)].min(self.margins[edge])
    }

    /// A one-page target is interchangeable with fitting to one page in each dimension.
    /// A header that starts below the edge of the cells counts as one at that edge.
    pub fn equivalent(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        let settled = |value: &Self| {
            let mut next = value.clone();
            if next.banners.is_empty() {
                next.banners = SheetBanners::default();
            }
            // Without a banner its distance from the paper edge has no effect.
            next.banners.margins = [false, true].map(|footer| {
                if next.banners.prints(footer) {
                    value.banner_distance(footer)
                } else {
                    0
                }
            });
            if next.scale == PrintScale::Pages(1) {
                next.scale = PrintScale::Fit {
                    width: 1,
                    height: 1,
                };
            }
            next
        };
        settled(self) == settled(other)
    }

    pub fn page_size(&self) -> (u64, u64) {
        match self.orientation {
            Orientation::Portrait => (self.paper.width, self.paper.height),
            Orientation::Landscape => (self.paper.height, self.paper.width),
        }
    }

    pub fn validate(&self, sheet: &Table) -> Result<(), TableError> {
        let valid = |range: &Range<u32>, limit: u32| !range.is_empty() && range.end <= limit;
        let breaks = |values: &[u32], limit: u32| {
            values.first() != Some(&0)
                && values.last().is_none_or(|&v| v < limit)
                && values.is_sorted_by(|a, b| a < b)
        };
        let (width, height) = self.page_size();
        let [top, right, bottom, left] = self.margins;
        if self
            .areas
            .iter()
            .any(|area| !valid(&area.rows, sheet.rows) || !valid(&area.columns, sheet.columns))
            || self
                .repeat_rows
                .as_ref()
                .is_some_and(|r| !valid(r, sheet.rows))
            || self
                .repeat_columns
                .as_ref()
                .is_some_and(|r| !valid(r, sheet.columns))
            || !breaks(&self.row_breaks, sheet.rows)
            || !breaks(&self.column_breaks, sheet.columns)
            || matches!(self.scale, PrintScale::Percent(p) if !(10..=400).contains(&p))
            || self.scale == PrintScale::Pages(0)
            || left.saturating_add(right) >= width
            || top.saturating_add(bottom) >= height
            || width.max(height) > i64::MAX as u64
            || !self.banners.is_empty()
                && self.banners.margins.iter().any(|&margin| margin >= height)
            || !self.banners.valid()
        {
            return Err(TableError::InvalidLayout);
        }
        Ok(())
    }
}

static DEFAULT: LazyLock<SheetPrintSettings> = LazyLock::new(SheetPrintSettings::default);

impl Table {
    pub fn print_settings(&self) -> &SheetPrintSettings {
        self.print.as_deref().unwrap_or(&DEFAULT)
    }

    pub fn set_print_settings(&mut self, settings: SheetPrintSettings) -> Result<(), TableError> {
        settings.validate(self)?;
        self.print = (settings != *DEFAULT).then(|| Arc::new(settings));
        Ok(())
    }
}
