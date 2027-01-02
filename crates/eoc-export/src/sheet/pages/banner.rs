//! Printed headers, footers and heading labels in page EMUs.
use std::num::NonZeroU16;

use eoc_model::{Banner, BannerItem, BannerRun, CalculatedValue, Format, TextFormat, Underline};
use eoc_render::{MAX_EMU, styled_ranges, text_style};
use eoc_table::format::{DateSystem, Locale, NumberFormat};
use eoc_table::print::HeadingLabel;
use eoc_table::print::PrintRect;
use eoc_text::{FontIssue, Fonts, LineBox, Paragraph, TextStyle};

use super::super::SheetError;

/// Values that only the caller knows. A header that needs a missing one is refused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BannerValues {
    /// Local date and time in the date system of the workbook, like `Context::now`.
    pub now: Option<f64>,
    pub file: Option<String>,
    /// The folder with its closing separator.
    pub folder: Option<String>,
}

/// Header, footer or heading text outside the cells.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedMark {
    pub text: String,
    /// Baseline origin of each shaped line in page EMUs.
    pub lines: Vec<([i64; 2], LineBox)>,
    pub percent: u16,
    pub runs: Vec<TextFormat>,
    /// Underlines and strikes, painted in the color of their text.
    pub rules: Vec<(PrintRect, [u8; 3])>,
    /// Byte ranges refer to the text of this mark.
    pub issues: Vec<FontIssue>,
    pub kind: MarkKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Header,
    Footer,
    Heading,
}

pub(super) struct Page<'a> {
    pub values: &'a BannerValues,
    pub number: i64,
    pub pages: u32,
    pub sheet: &'a str,
    pub locale: Locale,
    pub system: DateSystem,
    /// The plain font of the workbook with its weight, slant and color.
    pub normal: &'a Format,
}

type Result<T> = std::result::Result<T, SheetError>;

impl Page<'_> {
    fn text(&self, item: &BannerItem) -> Result<String> {
        let missing = || SheetError::MissingValue(item.clone());
        let clock = |code: &str| {
            let now = self.values.now.ok_or_else(missing)?;
            NumberFormat::parse(code)
                .and_then(|format| {
                    let value = CalculatedValue::Number(now);
                    format.render(&value, self.locale, self.system)
                })
                .map(|value| value.text)
                .map_err(SheetError::BannerFormat)
        };
        Ok(match item {
            BannerItem::Text(text) => text.clone(),
            BannerItem::Page(offset) => (self.number + i64::from(*offset)).to_string(),
            BannerItem::Pages => self.pages.to_string(),
            BannerItem::Date => clock("m/d/yyyy")?,
            BannerItem::Time => clock("h:mm AM/PM")?,
            BannerItem::File => self.values.file.clone().ok_or_else(missing)?,
            BannerItem::Folder => self.values.folder.clone().ok_or_else(missing)?,
            BannerItem::Sheet => self.sheet.to_owned(),
            BannerItem::Picture => String::new(),
        })
    }
}

fn scaled(value: i64, percent: u16) -> i64 {
    (value * i64::from(percent) + 50).div_euclid(100)
}

/// `edge` is the top of a header or the bottom of a footer.
pub(super) struct Band {
    pub left: i64,
    pub right: i64,
    pub edge: i64,
    pub footer: bool,
    pub percent: u16,
    /// Letters take the widths of Excel's printer.
    pub printed: bool,
}

fn printed(percent: u16, on: bool) -> Option<NonZeroU16> {
    NonZeroU16::new(percent).filter(|_| on)
}

pub(super) fn place(
    banner: &Banner,
    page: &Page<'_>,
    band: &Band,
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<Vec<PlacedMark>> {
    let mut marks = Vec::new();
    let style = &text_style(style, page.normal);
    for (section, runs) in banner.sections.iter().enumerate() {
        let mut text = String::new();
        let mut spans: Vec<(std::ops::Range<usize>, &BannerRun)> = Vec::new();
        for run in runs {
            let start = text.len();
            text.push_str(&page.text(&run.item)?);
            if text.len() > start {
                spans.push((start..text.len(), run));
            }
        }
        if text.is_empty() {
            continue;
        }
        let formats: Vec<_> = spans
            .iter()
            .map(|(bytes, run)| {
                let mut format = page.normal.clone();
                format.overlay(&run.style.format);
                TextFormat {
                    bytes: bytes.clone(),
                    format,
                }
            })
            .collect();
        let ranges = styled_ranges(style, formats.clone());
        let sizes = formats
            .iter()
            .map(|run| text_style(style, &run.format).size_emu);
        let size = sizes.max().unwrap_or(style.size_emu);
        let mut paragraph = Paragraph::new(MAX_EMU as i64, size * 6 / 5);
        paragraph.print_percent = printed(band.percent, band.printed);
        let layout = fonts
            .layout(&text, style, &ranges, &paragraph)
            .map_err(|error| SheetError::Geometry(error.into()))?;
        let height: i64 = layout.lines.iter().map(|line| line.thickness).sum();
        let top = if band.footer {
            band.edge - scaled(height, band.percent)
        } else {
            band.edge
        };
        let mut mark = PlacedMark {
            text,
            lines: Vec::new(),
            percent: band.percent,
            runs: formats,
            rules: Vec::new(),
            issues: layout.issues,
            kind: if band.footer {
                MarkKind::Footer
            } else {
                MarkKind::Header
            },
        };
        for line in layout.lines {
            let advance = scaled(line.advance, band.percent);
            let x = match section {
                0 => band.left,
                1 => band.left + (band.right - band.left - advance) / 2,
                _ => band.right - advance,
            };
            let y = top + scaled(line.offset + line.ascent, band.percent);
            let plain = page.normal.color_rgb.unwrap_or_default();
            rules(
                &line,
                [x, y],
                &spans,
                (band.percent, plain),
                &mut mark.rules,
            );
            mark.lines.push(([x, y], line));
        }
        marks.push(mark);
    }
    Ok(marks)
}

/// The text of one row or column heading.
pub(super) fn label(
    heading: &HeadingLabel,
    (percent, exact): (u16, bool),
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<PlacedMark> {
    let (text, rect) = (&heading.text, heading.rect);
    let mut paragraph = Paragraph::new(MAX_EMU as i64, style.size_emu * 6 / 5);
    paragraph.print_percent = printed(percent, exact);
    let layout = fonts
        .layout(text, style, &[], &paragraph)
        .map_err(|error| SheetError::Geometry(error.into()))?;
    let height: i64 = layout.lines.iter().map(|line| line.thickness).sum();
    let bottom = (rect.y + rect.height) as i64;
    let top = rect.y as i64 + (rect.height as i64 - scaled(height, percent)) / 2;
    let lines = layout.lines.into_iter().map(|line| {
        let free = rect.width as i64 - scaled(line.advance, percent);
        let x = rect.x as i64 + free / 2 + heading.shift;
        let middle = top + scaled(line.offset + line.ascent, percent);
        (
            [x, heading.below.map_or(middle, |below| bottom - below)],
            line,
        )
    });
    Ok(PlacedMark {
        text: text.to_owned(),
        lines: lines.collect(),
        percent,
        runs: Vec::new(),
        rules: Vec::new(),
        issues: layout.issues,
        kind: MarkKind::Heading,
    })
}

fn rules(
    line: &LineBox,
    [x, y]: [i64; 2],
    spans: &[(std::ops::Range<usize>, &BannerRun)],
    (percent, plain): (u16, [u8; 3]),
    out: &mut Vec<(PrintRect, [u8; 3])>,
) {
    for cluster in &line.clusters {
        let at = cluster.bytes.start;
        let Some((_, run)) = spans.iter().find(|(bytes, _)| bytes.contains(&at)) else {
            continue;
        };
        let em = cluster.size_emu;
        let mut heights = Vec::new();
        match run.style.underline {
            Underline::None => {}
            Underline::Double => heights.extend([em / 12, em / 5]),
            _ => heights.push(em / 10),
        }
        if run.style.strike {
            heights.push(-em * 3 / 10);
        }
        let color = run.style.format.color_rgb.unwrap_or(plain);
        for height in heights {
            let left = x + scaled(cluster.start, percent);
            let right = x + scaled(cluster.start + cluster.advance, percent);
            let top = y + scaled(height, percent);
            if left < 0 || top < 0 || right <= left {
                continue;
            }
            let rect = PrintRect {
                x: left as u64,
                y: top as u64,
                width: (right - left) as u64,
                height: scaled(em / 20, percent).max(1) as u64,
            };
            if let Some((last, rgb)) = out.last_mut()
                && *rgb == color
                && (last.y, last.height, last.x + last.width) == (rect.y, rect.height, rect.x)
            {
                last.width += rect.width;
            } else {
                out.push((rect, color));
            }
        }
    }
}
