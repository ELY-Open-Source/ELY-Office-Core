//! Column widths counted in digits of the workbook's default font, as Microsoft Excel lays them out.
//! bench/office/excel_size_cases.py holds the 720 widths on paper that this rule was taken from.
use std::sync::Arc;

use eoc_model::{Model, digits_from_width};
use eoc_render::{MAX_EMU, RenderError, text_style};
use eoc_text::{Fonts, Paragraph, TextStyle};

use super::{DEFAULT_COLUMN_WIDTH, Result, RowMetrics};

const EMU_PER_INCH: f64 = 914_400.;
/// Excel lays pages out in units of this resolution.
const PAPER: u32 = 600;
/// The widest digit of Calibri 11 in logical pixels.
const PLAIN_DIGIT: u32 = 7;
/// Files count columns in this share of a digit.
const PARTS: u64 = 256;

/// The widest digit of the default font in whole pixels, on the screen and on the output.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnMetrics {
    screen: u32,
    output: u32,
    resolution: u32,
    /// The rows follow the fonts of the same workbook.
    pub(crate) rows: Option<Arc<RowMetrics>>,
}

impl Default for ColumnMetrics {
    /// Calibri 11 on a screen with 96 pixels per inch, which leaves whole pixels as they are.
    fn default() -> Self {
        Self {
            screen: PLAIN_DIGIT,
            output: PLAIN_DIGIT,
            resolution: 96,
            rows: None,
        }
    }
}

impl ColumnMetrics {
    /// For a screen with this many pixels per inch.
    pub fn screen(
        model: &Model,
        fonts: &mut Fonts,
        style: &TextStyle,
        resolution: u32,
    ) -> Result<Self> {
        Self::new(model, fonts, style, resolution, resolution)
    }

    /// For a page. Excel counts a column in pixels of the screen first, so that resolution matters.
    pub fn paper(model: &Model, fonts: &mut Fonts, style: &TextStyle, screen: u32) -> Result<Self> {
        Self::new(model, fonts, style, screen, PAPER)
    }

    fn new(
        model: &Model,
        fonts: &mut Fonts,
        style: &TextStyle,
        screen: u32,
        resolution: u32,
    ) -> Result<Self> {
        if !model.character_widths() {
            return Ok(Self::default());
        }
        if screen == 0 || resolution == 0 {
            return Err(RenderError::InvalidGrid);
        }
        let rows = RowMetrics::new(model, fonts, style, screen, resolution)?;
        let mut style = text_style(style, model.default_format());
        let size = style.size_emu as f64 / EMU_PER_INCH;
        // A large size keeps the rounding of the shaper out of the share.
        style.size_emu = EMU_PER_INCH as i64;
        let paragraph = Paragraph::new(MAX_EMU as i64, style.size_emu);
        let layout = fonts.layout("0123456789", &style, &[], &paragraph)?;
        let widest = layout
            .lines
            .iter()
            .flat_map(|line| &line.clusters)
            .map(|cluster| cluster.advance)
            .max()
            .unwrap_or(0);
        let share = widest as f64 / style.size_emu as f64;
        let digit = |resolution: u32| {
            let size = (size * f64::from(resolution)).round();
            ((share * size).round() as u32).max(1)
        };
        Ok(Self {
            screen: digit(screen),
            output: digit(resolution),
            resolution,
            rows,
        })
    }

    fn output(&self, pixels: f64) -> u64 {
        let units = (pixels * f64::from(self.output) / f64::from(self.screen)).round();
        (units * EMU_PER_INCH / f64::from(self.resolution)).round() as u64
    }

    /// The laid out width of a stored one, in whole pixels of the screen where the model counts digits.
    pub(crate) fn width(&self, stored: u64, counted: bool) -> u64 {
        let digit = u64::from(self.screen);
        let pixels = digits_from_width(stored)
            .filter(|_| counted)
            .and_then(|parts| parts.checked_mul(digit))
            .map(|share| (share + PARTS / 2 / digit * digit) / PARTS);
        pixels.map_or(stored, |pixels| self.output(pixels as f64))
    }

    /// The width of a column without one of its own: eight digits with padding, in steps of 8 pixels.
    pub fn standard(&self) -> u64 {
        if *self == Self::default() {
            return DEFAULT_COLUMN_WIDTH;
        }
        let pixels = 8 * self.screen + 2 * self.screen.div_ceil(4) + 1;
        self.output(f64::from(pixels.next_multiple_of(8)))
    }
}

/// Pixels beside the text of a fitted column, from the width of a digit in the font of the cell.
/// Excel 16.0.20625 fitted the columns of tests/excel/look/fit.tsv this way.
pub(super) fn fitted_padding(digit: i64) -> i64 {
    2 * ((digit + 3) / 4) + 3
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc_model::width_from_digits;

    // Excel 16.0.20625 on a screen with 144 pixels per inch: pixels there and points on paper of
    // columns with 1, 2.5, 5, 8.43, 10, 13.7109375 and 20.5 digits.
    #[test]
    fn stored_widths_have_the_pixels_of_excel_under_every_font() {
        let answers = include_str!("../../../../tests/excel/look/columns.tsv");
        for answer in answers.lines().skip(1) {
            let fields: Vec<_> = answer.split('\t').collect();
            let [digit, pixels] = [0, 2].map(|i| fields[i].parse::<u32>().unwrap());
            let parts = (fields[1].parse::<f64>().unwrap() * 256.).round() as u64;
            let metrics = ColumnMetrics {
                screen: digit,
                output: digit,
                resolution: 144,
                rows: None,
            };
            let width = metrics.width(width_from_digits(parts).unwrap(), true);
            assert_eq!(width, u64::from(pixels) * 6_350, "{answer}");
        }
        assert!(answers.lines().count() > 100);
    }

    #[test]
    fn fitted_columns_have_the_padding_of_excel() {
        let answers = include_str!("../../../../tests/excel/look/fit.tsv");
        // The texts of a font follow each other: five digits, then one.
        let widths: Vec<_> = answers
            .lines()
            .skip(2)
            .map(|line| {
                let fields: Vec<_> = line.split('\t').collect();
                let pixels = (fields[6].parse::<f64>().unwrap() * 2.).round();
                (fields[5], pixels as i64)
            })
            .collect();
        let mut compared = 0;
        for font in widths.as_chunks::<4>().0 {
            let [(five, long), (one, short), ..] = font;
            assert_eq!((*five, *one), ("00123", "2"));
            let digit = (long - short + 2) / 4;
            assert_eq!(digit + fitted_padding(digit), *short, "{font:?}");
            compared += 1;
        }
        assert_eq!(compared, 150);
    }

    #[test]
    fn paper_widths_are_those_of_excel() {
        for (screen, output, standard, pixels, points) in [
            // Calibri 11, Arial 11 and Times New Roman 11.
            (
                11,
                47,
                49.2,
                [11, 27, 55, 93, 110, 151, 225],
                [5.64, 13.8, 28.2, 47.66, 56.4, 77.4, 115.35],
            ),
            (
                12,
                51,
                53.04,
                [12, 30, 60, 101, 120, 165, 246],
                [6.12, 15.36, 30.62, 51.48, 61.2, 84.15, 125.52],
            ),
            (
                11,
                46,
                48.12,
                [11, 27, 55, 93, 110, 151, 225],
                [5.52, 13.56, 27.6, 46.7, 55.2, 75.72, 112.95],
            ),
        ] {
            let metrics = ColumnMetrics {
                screen,
                output,
                resolution: PAPER,
                rows: None,
            };
            let near = |emu: u64, points: f64| (emu as f64 / 12_700. - points).abs() < 0.13;
            assert!(near(metrics.standard(), standard), "{screen} {output}");
            for (pixels, points) in pixels.into_iter().zip(points) {
                let width = metrics.output(f64::from(pixels));
                assert!(near(width, points), "{screen} {output} {pixels} {width}");
            }
        }
        let plain = ColumnMetrics::default();
        assert_eq!(plain.width(123_456, false), 123_456);
        // 8.43 digits are 59 whole pixels.
        assert_eq!(plain.width(562_049, true), 59 * 9_525);
        assert_eq!(plain.standard(), DEFAULT_COLUMN_WIDTH);
    }
}
