//! Row numbers and column letters beside the printed cells, with the lines of Microsoft Excel 16.0.20625.
//! bench/office/excel_headings.ps1 and excel_heading_cases.ps1 hold the cases that these rules were
//! measured on.
use std::collections::BTreeMap;
use std::num::{NonZeroU16, NonZeroU32};

use eoc_model::{BorderLine, EMU_PER_LOGICAL_PX, Format, LineStyle, Model, PrintScale, Table};
use eoc_render::{CellLine, LineRun, Rect, RenderError, text_style};
use eoc_text::Fonts;

use super::overhang::Ruler;
use super::{PrintPage, PrintPlan, PrintRect};
use crate::grid::{DEFAULT_ROW_HEIGHT, heading_line, printed_units, printed_width};

/// Excel lays pages out in this part of an inch.
pub(super) const UNIT: u64 = 914_400 / 600;
/// Gridlines are one unit thick at every scale, and not dotted like hairlines of cells.
pub(super) const GRID_LINE: BorderLine = BorderLine {
    width_emu: UNIT as u32,
    style: LineStyle::Solid,
    rgb: [0; 3],
};
/// The lines of the headings and around the page, which do not follow the scale either.
pub(super) const FRAME_LINE: BorderLine = BorderLine {
    width_emu: 8 * UNIT as u32,
    style: LineStyle::Solid,
    rgb: [0; 3],
};
/// Labels lie this many units to the right of the middle, and to the left on a sheet from right to left.
const SHIFT: [i64; 2] = [8, -7];

/// A row number or the letters of a column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadingLabel {
    pub rect: PrintRect,
    pub text: String,
    /// How far the middle of the text lies beside the middle of the rectangle.
    pub shift: i64,
    /// From the lower edge up to the baseline. None centers the text.
    pub below: Option<i64>,
}

/// Sizes of the headings on a page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Heads {
    /// Width of the row numbers and height of the column letters, before the scale of the page.
    pub size: [u64; 2],
    /// From the lower edge of the column letters up to their baseline, on the page.
    pub below: Option<u64>,
}

/// The sizes at every scale that a page can get. `last` is the number of the last printed row.
pub(super) fn sizes(
    model: &Model,
    scale: PrintScale,
    last: u32,
    ruler: Option<&mut Ruler<'_>>,
) -> Result<BTreeMap<u16, Heads>, RenderError> {
    let scales = match scale {
        PrintScale::Percent(percent) => percent..=percent,
        _ => 10..=100,
    };
    let digits = u64::from(last.max(1).ilog10() + 1);
    let Some(ruler) = ruler else {
        // Seven logical pixels per digit, with space around them.
        let width = (digits.max(2) * 7 + 10) * EMU_PER_LOGICAL_PX as u64;
        let heads = Heads {
            size: [width, DEFAULT_ROW_HEIGHT],
            below: None,
        };
        return Ok(scales.map(|percent| (percent, heads)).collect());
    };
    let style = text_style(ruler.style, &plain(model));
    let label = text_style(ruler.style, &label_format(model, ruler.fonts));
    let own = has_own_font(model, ruler.fonts);
    let sizes = scales.filter_map(NonZeroU16::new).map(|percent| {
        let unit = printed_units(1, percent);
        let digit = printed_width(ruler.fonts, "0", &style, Some(percent))?;
        let digit = (digit + unit / 2) / unit;
        // At least three digits with the margins of a cell.
        let width = digits.max(3) as i64 * digit + 2 * ((digit + 3) / 4) + 8;
        let line = heading_line(ruler.fonts, &style, percent)?;
        // The font that Excel chooses itself makes the row a little higher. Its leading once more is right
        // within one unit from 50 to 200 percent.
        let height = line.height + if own { line.leading } else { 0 };
        let top = heading_line(ruler.fonts, &label, percent)?.top;
        let heads = Heads {
            size: [width, i64::from(height)].map(|units| printed_units(units, percent) as u64),
            below: Some(u64::from(height.saturating_sub(top)) * UNIT),
        };
        Ok((percent.get(), heads))
    });
    sizes.collect()
}

/// The Normal font without its look, which gives the headings their size.
fn plain(model: &Model) -> Format {
    let default = model.default_format();
    Format {
        font_family: default.font_family.clone(),
        font_size_hundredths_pt: default.font_size_hundredths_pt,
        ..Format::default()
    }
}

/// Whether Excel labels the headings with a font of its own. It does so for the font of a new workbook where
/// that is missing. What it does with this font installed has not been measured.
fn has_own_font(model: &Model, fonts: &Fonts) -> bool {
    let family = model.default_format().font_family.as_deref();
    model.plain_of_office() && family.is_some_and(|name| fonts.heading_family(name).is_some())
}

/// Excel prints headings upright and black in the plain font, whatever its look. Where the font is missing
/// they can have another one than the cells. See bench/office/excel_missing_normal.py.
pub fn label_format(model: &Model, fonts: &Fonts) -> Format {
    let plain = plain(model);
    if has_own_font(model, fonts) {
        return Format {
            font_family: Some("Segoe UI".into()),
            font_size_hundredths_pt: NonZeroU32::new(1000),
            ..plain
        };
    }
    let other = plain.font_family.as_deref();
    match other.and_then(|name| fonts.heading_family(name)) {
        Some(other) => Format {
            font_family: Some(other),
            ..plain
        },
        None => plain,
    }
}

impl PrintPlan {
    /// Column letters above and row numbers before the printed cells of a page.
    pub fn headings(&self, table: &Table, page: usize) -> Vec<HeadingLabel> {
        let mut labels = Vec::new();
        let Some(source) = self.pages.get(page) else {
            return labels;
        };
        if self.heads == Heads::default() {
            return labels;
        }
        let scaled = |v: u64| (v * u64::from(source.percent) + 50) / 100;
        let [left, top] = self.origin(source);
        let [width, height] = self.heads.size.map(scaled);
        let shift = if self.lines.is_some() {
            SHIFT[usize::from(self.rtl)] * UNIT as i64
        } else {
            0
        };
        for track in self.tracks(source, &self.columns, true).shown {
            let (from, to) = (track.lead.min(track.trail), track.lead.max(track.trail));
            labels.push(HeadingLabel {
                rect: PrintRect {
                    x: from as u64,
                    y: top,
                    width: (to - from) as u64,
                    height,
                },
                text: super::letters(track.index),
                shift,
                below: self.heads.below.map(|below| below as i64),
            });
        }
        for track in self.tracks(source, &self.rows, false).shown {
            // Row numbers share the baseline of their row, also in a high one.
            let line = self.line(table, page, track.index, u32::MAX);
            labels.push(HeadingLabel {
                rect: PrintRect {
                    x: if self.rtl { left - width } else { left },
                    y: track.lead as u64,
                    width,
                    height: (track.trail - track.lead) as u64,
                },
                text: (track.index + 1).to_string(),
                shift,
                below: line.map(|line| (line.bottom * i64::from(source.percent) + 50) / 100),
            });
        }
        labels
    }

    /// The frame around the page and the lines between the headings.
    pub(super) fn frame_lines(&self, page: &PrintPage) -> Vec<CellLine> {
        let scaled = |v: u64| ((v * u64::from(page.percent) + 50) / 100) as f64;
        let [start, top] = self.origin(page).map(|v| v as f64);
        let [width, height] = self.heads.size.map(scaled);
        let columns = self.tracks(page, &self.columns, true).shown;
        let rows = self.tracks(page, &self.rows, false).shown;
        let (Some(column), Some(row)) = (columns.last(), rows.last()) else {
            return Vec::new();
        };
        let (end, bottom) = (column.trail, row.trail);
        let inner = if self.rtl {
            start - width
        } else {
            start + width
        };
        let body = top + height;
        let mut lines = Vec::new();
        let mut add = |run, [x0, y0, x1, y1]: [f64; 4]| {
            let frame = Rect {
                left: x0.min(x1),
                top: y0,
                right: x0.max(x1),
                bottom: y1,
            };
            lines.push(CellLine {
                run,
                frame,
                clip: frame,
                line: FRAME_LINE,
                joins: [FRAME_LINE.width_emu; 2],
                inside: frame.left == 0. && run == LineRun::Vertical
                    || frame.top == 0. && run == LineRun::Horizontal,
            });
        };
        for y in [top, bottom] {
            add(LineRun::Horizontal, [start, y, end, y]);
        }
        for x in [start, end] {
            add(LineRun::Vertical, [x, top, x, bottom]);
        }
        if self.heads == Heads::default() {
            return lines;
        }
        add(LineRun::Horizontal, [start, body, end, body]);
        add(LineRun::Vertical, [inner, top, inner, bottom]);
        for column in &columns[..columns.len() - 1] {
            add(LineRun::Vertical, [column.trail, top, column.trail, body]);
        }
        for row in &rows[..rows.len() - 1] {
            add(LineRun::Horizontal, [start, row.trail, inner, row.trail]);
        }
        lines
    }
}
