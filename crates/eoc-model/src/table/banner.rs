//! Printed headers and footers of a worksheet.
use std::num::NonZeroU32;

use crate::{Format, Script};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct BannerStyle {
    /// Font, size, weight, slant, color and script. Other properties have no banner form.
    pub format: Format,
    pub underline: Underline,
    pub strike: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum BannerItem {
    Text(String),
    /// The page number with an added offset.
    Page(i32),
    Pages,
    Date,
    Time,
    File,
    /// The folder of the file, with its closing separator.
    Folder,
    Sheet,
    /// The image is stored outside the text and is reported when it has no printed form.
    Picture,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct BannerRun {
    pub style: BannerStyle,
    pub item: BannerItem,
}

/// The left, center and right sections of one header or footer.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct Banner {
    pub sections: [Vec<BannerRun>; 3],
}

impl Banner {
    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(Vec::is_empty)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PageBanners {
    pub header: Banner,
    pub footer: Banner,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetBanners {
    /// Used by every page without a banner of its own below.
    pub odd: PageBanners,
    pub even: Option<PageBanners>,
    pub first: Option<PageBanners>,
    /// From the top edge of the page to the header and from the footer to the bottom edge.
    pub margins: [u64; 2],
    /// The text follows the print scale of the cells.
    pub scaled: bool,
    /// The side sections start at the page margins.
    pub aligned: bool,
}

impl Default for SheetBanners {
    fn default() -> Self {
        Self {
            odd: PageBanners::default(),
            even: None,
            first: None,
            margins: [274_320; 2],
            scaled: true,
            aligned: true,
        }
    }
}

impl SheetBanners {
    pub fn is_empty(&self) -> bool {
        let empty = |page: &PageBanners| page.header.is_empty() && page.footer.is_empty();
        empty(&self.odd) && self.even.is_none() && self.first.is_none()
    }

    /// Whether any page has a header, or a footer.
    pub fn prints(&self, footer: bool) -> bool {
        [Some(&self.odd), self.even.as_ref(), self.first.as_ref()]
            .into_iter()
            .flatten()
            .any(|page| !if footer { &page.footer } else { &page.header }.is_empty())
    }

    /// `number` is the printed page number and `index` counts the worksheet's pages from zero.
    pub fn page(&self, number: i64, index: usize) -> &PageBanners {
        if index == 0
            && let Some(first) = &self.first
        {
            return first;
        }
        match &self.even {
            Some(even) if number % 2 == 0 => even,
            _ => &self.odd,
        }
    }

    pub(super) fn valid(&self) -> bool {
        let runs = [Some(&self.odd), self.even.as_ref(), self.first.as_ref()];
        runs.into_iter().flatten().all(|page| {
            [&page.header, &page.footer].into_iter().all(|banner| {
                banner.sections.iter().flatten().all(|run| {
                    let format = &run.style.format;
                    let plain = Format {
                        font_family: format.font_family.clone(),
                        font_size_hundredths_pt: format.font_size_hundredths_pt,
                        bold: format.bold,
                        italic: format.italic,
                        color_rgb: format.color_rgb,
                        script: format.script,
                        ..Format::default()
                    };
                    *format == plain
                        && format.script != Some(Script::Baseline)
                        && format.bold != Some(false)
                        && format.italic != Some(false)
                        && format
                            .font_size_hundredths_pt
                            .is_none_or(|size| size <= NonZeroU32::new(40_900).unwrap_or(size))
                })
            })
        })
    }
}
