use eoc_model::{Alignment, LineSpacing, ParagraphFlow, Script};

use super::binary::{Plc, byte, slice, uint, word};
use super::fib::{CHARACTERS, Fib, PARAGRAPHS};
use super::{Losses, MAX_RANGES, WORD};
use crate::{ConversionEffect, Error, Result};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Flow {
    start: Option<i16>,
    end: Option<i16>,
    nest: Option<i16>,
    first_line: Option<i16>,
    before: Option<u16>,
    after: Option<u16>,
    auto_before: Option<bool>,
    auto_after: Option<bool>,
    line: Option<LineSpacing>,
    keep_lines: Option<bool>,
    keep_next: Option<bool>,
    page_break_before: Option<bool>,
    widow_control: Option<bool>,
}

impl Flow {
    fn overlay(self, base: Self) -> Self {
        Self {
            start: self.start.or(base.start),
            end: self.end.or(base.end),
            nest: self.nest.or(base.nest),
            first_line: self.first_line.or(base.first_line),
            before: self.before.or(base.before),
            after: self.after.or(base.after),
            auto_before: self.auto_before.or(base.auto_before),
            auto_after: self.auto_after.or(base.auto_after),
            line: self.line.or(base.line),
            keep_lines: self.keep_lines.or(base.keep_lines),
            keep_next: self.keep_next.or(base.keep_next),
            page_break_before: self.page_break_before.or(base.page_break_before),
            widow_control: self.widow_control.or(base.widow_control),
        }
    }

    pub fn model(self) -> ParagraphFlow {
        ParagraphFlow {
            start: self.start.or(self.nest).map(|_| {
                i32::from(self.start.unwrap_or_default()) + i32::from(self.nest.unwrap_or_default())
            }),
            end: self.end.map(i32::from),
            first_line: self.first_line.map(i32::from),
            before: self
                .before
                .filter(|_| self.auto_before != Some(true))
                .map(u32::from),
            after: self
                .after
                .filter(|_| self.auto_after != Some(true))
                .map(u32::from),
            line: self.line,
            keep_lines: self.keep_lines,
            keep_next: self.keep_next,
            page_break_before: self.page_break_before,
            widow_control: self.widow_control,
            ..ParagraphFlow::default()
        }
    }
}

fn distance(bytes: &[u8]) -> Result<i16> {
    let value = word(bytes, 0)? as i16;
    if value.unsigned_abs() > 31680 {
        return Err(Error::InvalidPackage);
    }
    Ok(value)
}

fn spacing(bytes: &[u8]) -> Result<u16> {
    u16::try_from(distance(bytes)?).map_err(|_| Error::InvalidPackage)
}

fn boolean(bytes: &[u8]) -> Result<bool> {
    match byte(bytes, 0)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(Error::InvalidPackage),
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Properties {
    pub flow: Flow,
    pub paragraph: Option<u16>,
    pub character: Option<u16>,
    pub align: Option<Alignment>,
    pub outline: Option<u8>,
    pub bold: Option<u8>,
    pub italic: Option<u8>,
    pub half_points: Option<u16>,
    pub color: Option<Option<[u8; 3]>>,
    pub highlight: Option<Option<[u8; 3]>>,
    pub script: Option<Script>,
    pub fonts: [Option<u16>; 3],
    pub special: Option<u8>,
    pub symbol: Option<(u16, u16)>,
    pub row_end: Option<bool>,
    pub hidden: Option<u8>,
    pub deleted: Option<u8>,
    pub field_hidden: Option<u8>,
    /// The list of a paragraph. Its label is not read.
    pub list: Option<i16>,
}

fn toggle(value: u8) -> Result<Option<u8>> {
    match value {
        0 | 1 | 0x80 | 0x81 => Ok(Some(value)),
        _ => Err(Error::InvalidPackage),
    }
}

fn resolved(value: Option<u8>, base: Option<u8>) -> Option<u8> {
    match value {
        None | Some(0x80) => base,
        Some(0x81) => Some(u8::from(base != Some(1))),
        other => other,
    }
}

fn palette(value: u8) -> Result<Option<[u8; 3]>> {
    // MS-DOC Ico and COLORREF use explicit RGB order.
    const PALETTE: [[u8; 3]; 16] = [
        [0, 0, 0],
        [0, 0, 255],
        [0, 255, 255],
        [0, 255, 0],
        [255, 0, 255],
        [255, 0, 0],
        [255, 255, 0],
        [255, 255, 255],
        [0, 0, 128],
        [0, 128, 128],
        [0, 128, 0],
        [128, 0, 128],
        [128, 0, 128],
        [128, 128, 0],
        [128, 128, 128],
        [192, 192, 192],
    ];
    if value == 0 {
        return Ok(None);
    }
    PALETTE
        .get(usize::from(value - 1))
        .copied()
        .map(Some)
        .ok_or(Error::InvalidPackage)
}

impl Properties {
    pub fn visible(self) -> bool {
        self.hidden != Some(1) && self.deleted != Some(1) && self.field_hidden != Some(1)
    }

    // A piece modifier supersedes the FKP before relative toggles resolve against the style.
    pub fn overlay(self, base: Self) -> Self {
        Self {
            flow: self.flow.overlay(base.flow),
            paragraph: self.paragraph.or(base.paragraph),
            character: self.character.or(base.character),
            align: self.align.or(base.align),
            outline: self.outline.or(base.outline),
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            half_points: self.half_points.or(base.half_points),
            color: self.color.or(base.color),
            highlight: self.highlight.or(base.highlight),
            script: self.script.or(base.script),
            fonts: std::array::from_fn(|i| self.fonts[i].or(base.fonts[i])),
            special: self.special.or(base.special),
            symbol: self.symbol.or(base.symbol),
            row_end: self.row_end.or(base.row_end),
            hidden: self.hidden.or(base.hidden),
            deleted: self.deleted.or(base.deleted),
            field_hidden: self.field_hidden.or(base.field_hidden),
            list: self.list.or(base.list),
        }
    }

    pub fn on(self, style: Self) -> Self {
        Self {
            bold: resolved(self.bold, style.bold),
            italic: resolved(self.italic, style.italic),
            special: resolved(self.special, style.special),
            hidden: resolved(self.hidden, style.hidden),
            deleted: resolved(self.deleted, style.deleted),
            field_hidden: resolved(self.field_hidden, style.field_hidden),
            ..self.overlay(style)
        }
    }

    pub fn simple(prm: u16) -> Result<Option<Self>> {
        if prm == 0 {
            return Ok(Some(Self::default()));
        }
        let code = match (prm & 0xff) >> 1 {
            0x05 => 0x2461,
            0x07 => 0x2405,
            0x08 => 0x2406,
            0x09 => 0x2407,
            0x19 => 0x2417,
            0x33 => 0x2431,
            0x41 => 0x0800,
            0x43 => 0x0802,
            0x4d => 0x2a0c,
            0x55 => 0x0835,
            0x56 => 0x0836,
            0x5c => 0x083c,
            0x62 => 0x2a42,
            0x68 => 0x2a48,
            0x75 => 0x0855,
            0x78 => 0x2640,
            _ => return Ok(None),
        };
        let mut result = Self::default();
        let understood = result.apply(code, &[(prm >> 8) as u8])?;
        Ok(understood.then_some(result))
    }

    fn apply(&mut self, code: u16, operand: &[u8]) -> Result<bool> {
        let first = || byte(operand, 0);
        match code {
            0x4600 => self.paragraph = Some(word(operand, 0)?),
            0x4a30 => self.character = Some(word(operand, 0)?),
            0x2403 | 0x2461 => {
                self.align = Some(match first()? {
                    0 => Alignment::Start,
                    1 => Alignment::Center,
                    2 => Alignment::End,
                    3 => Alignment::Justify,
                    _ => return Ok(false),
                })
            }
            // The list stays in the record of losses.
            0x460b => {
                self.list = Some(word(operand, 0)? as i16);
                return Ok(false);
            }
            0x2640 if first()? <= 9 => self.outline = Some(first()?),
            0x2405 => self.flow.keep_lines = Some(boolean(operand)?),
            0x2406 => self.flow.keep_next = Some(boolean(operand)?),
            0x2407 => self.flow.page_break_before = Some(boolean(operand)?),
            0x2431 => self.flow.widow_control = Some(boolean(operand)?),
            0x840e | 0x845d => self.flow.end = Some(distance(operand)?),
            0x840f | 0x845e => self.flow.start = Some(distance(operand)?),
            0x4610 | 0x465f => self.flow.nest = Some(distance(operand)?),
            0x8411 | 0x8460 => self.flow.first_line = Some(distance(operand)?),
            0xa413 => self.flow.before = Some(spacing(operand)?),
            0xa414 => self.flow.after = Some(spacing(operand)?),
            0x245b | 0x245c => {
                let auto = boolean(operand)?;
                if code == 0x245b {
                    self.flow.auto_before = Some(auto);
                } else {
                    self.flow.auto_after = Some(auto);
                }
                return Ok(!auto);
            }
            0x6412 => {
                let height = i32::from(distance(operand)?);
                let value = height.unsigned_abs();
                self.flow.line = Some(match word(operand, 2)? {
                    0 | 1 if height < 0 => LineSpacing::Exact(value),
                    0 => LineSpacing::AtLeast(value),
                    1 if value > 0 => LineSpacing::Auto(value),
                    1 => return Ok(false),
                    _ => return Err(Error::InvalidPackage),
                });
            }
            0x2417 | 0x244c => self.row_end = Some(first()? != 0),
            0x0835 => self.bold = toggle(first()?)?,
            0x0836 => self.italic = toggle(first()?)?,
            0x083c => self.hidden = toggle(first()?)?,
            0x0800 => self.deleted = toggle(first()?)?,
            0x0802 => self.field_hidden = toggle(first()?)?,
            0x0855 => self.special = toggle(first()?)?,
            0x6a09 => self.symbol = Some((word(operand, 0)?, word(operand, 2)?)),
            0x4a43 => {
                let points = word(operand, 0)?;
                if !(2..=3276).contains(&points) {
                    return Err(Error::InvalidPackage);
                }
                self.half_points = Some(points);
            }
            0x4a4f..=0x4a51 => self.fonts[usize::from(code - 0x4a4f)] = Some(word(operand, 0)?),
            0x2a42 => self.color = Some(palette(first()?)?),
            0x2a0c => self.highlight = Some(palette(first()?)?),
            0x2a48 => {
                self.script = Some(match first()? {
                    0 => Script::Baseline,
                    1 => Script::Superscript,
                    2 => Script::Subscript,
                    _ => return Err(Error::InvalidPackage),
                })
            }
            0x6870 => {
                self.color = Some(match byte(operand, 3)? {
                    0 => Some([operand[0], operand[1], operand[2]]),
                    0xff => None,
                    _ => return Err(Error::InvalidPackage),
                });
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn read(bytes: &[u8], part: &str, base: usize, losses: &mut Losses) -> Result<Self> {
        let mut props = Self::default();
        let mut at = 0;
        while at < bytes.len() {
            let start = at;
            let code = word(bytes, at)?;
            at += 2;
            let len = match code >> 13 {
                0 | 1 => 1,
                2 | 4 | 5 => 2,
                3 => 4,
                6 => variable(code, bytes, &mut at)?,
                _ => 3,
            };
            let operand = slice(bytes, at, len)?;
            at += len;
            if !props.apply(code, operand)? {
                losses.mark(
                    part,
                    base + start..base + at,
                    "Prl",
                    ConversionEffect::Discard,
                )?;
            }
        }
        Ok(props)
    }
}

// MS-DOC §2.2.5.1. TDefTable and extended PChgTabs have their own operand size conventions.
fn variable(code: u16, bytes: &[u8], at: &mut usize) -> Result<usize> {
    if code == 0xd608 {
        let cb = usize::from(word(bytes, *at)?);
        *at += 2;
        return cb.checked_sub(1).ok_or(Error::InvalidPackage);
    }
    let size = byte(bytes, *at)?;
    *at += 1;
    if code != 0xc615 || size != 255 {
        return Ok(usize::from(size));
    }
    let remove = usize::from(byte(bytes, *at)?);
    let add = usize::from(byte(bytes, *at + 1 + remove * 4)?);
    if remove > 64 || add > 64 {
        return Err(Error::InvalidPackage);
    }
    Ok(2 + remove * 4 + add * 3)
}

#[derive(Default)]
pub(super) struct Runs {
    characters: Vec<Run>,
    paragraphs: Vec<Run>,
}

struct Run {
    start: usize,
    end: usize,
    properties: Properties,
}

impl Runs {
    pub fn read(fib: &Fib, word_stream: &[u8], table: &[u8], losses: &mut Losses) -> Result<Self> {
        let characters = pages(fib, word_stream, table, CHARACTERS, losses)?;
        let paragraphs = pages(fib, word_stream, table, PARAGRAPHS, losses)?;
        Ok(Self {
            characters,
            paragraphs,
        })
    }

    pub fn character(&self, fc: usize) -> Result<(Properties, usize)> {
        let run = lookup(&self.characters, fc)?;
        Ok((run.properties, run.end))
    }

    pub fn paragraph(&self, fc: usize) -> Result<Properties> {
        Ok(lookup(&self.paragraphs, fc)?.properties)
    }
}

fn lookup(runs: &[Run], fc: usize) -> Result<&Run> {
    let index = runs.partition_point(|run| run.end <= fc);
    runs.get(index)
        .filter(|run| run.start <= fc)
        .ok_or(Error::InvalidPackage)
}

// MS-DOC §§2.9.33, 2.9.174–175. Each formatting page occupies exactly 512 bytes.
fn pages(
    fib: &Fib,
    stream: &[u8],
    table: &[u8],
    index: usize,
    losses: &mut Losses,
) -> Result<Vec<Run>> {
    let is_para = index == PARAGRAPHS;
    let directory = Plc::new(&table[fib.range(index)], 4)?;
    if directory.count > stream.len() / 512 {
        return Err(Error::InvalidPackage);
    }
    directory.ordered()?;
    let mut runs = Vec::new();
    for page_no in 0..directory.count {
        let start = directory.point(page_no)?;
        let end = directory.point(page_no + 1)?;
        let offset = (uint(directory.item(page_no)?, 0)? & 0x003f_ffff) * 512;
        if offset < fib.header_len {
            return Err(Error::InvalidPackage);
        }
        let page = slice(stream, offset, 512)?;
        let count = usize::from(page[511]);
        if count == 0 || count > if is_para { 29 } else { 101 } {
            return Err(Error::InvalidPackage);
        }
        let stride = if is_para { 13 } else { 1 };
        let pointers = 4 * (count + 1);
        let header = pointers + stride * count;
        for i in 0..count {
            let first = uint(page, i * 4)?;
            let last = uint(page, i * 4 + 4)?;
            if first >= last {
                return Err(Error::InvalidPackage);
            }
            let left = start.max(first);
            let right = end.min(last);
            if left >= right {
                continue;
            }
            let at = 2 * usize::from(page[pointers + stride * i]);
            let properties = if at == 0 {
                Properties::default()
            } else {
                if at < header {
                    return Err(Error::InvalidPackage);
                }
                let area = &page[..511];
                if is_para {
                    let length = usize::from(byte(area, at)?);
                    let (begin, len) = if length == 0 {
                        (at + 2, usize::from(byte(area, at + 1)?) * 2)
                    } else {
                        (at + 1, length * 2 - 1)
                    };
                    let raw = slice(area, begin, len)?;
                    let style = word(raw, 0)?;
                    Properties {
                        paragraph: Some(style),
                        ..Properties::read(&raw[2..], WORD, offset + begin + 2, losses)?
                    }
                } else {
                    let length = usize::from(byte(area, at)?);
                    let raw = slice(area, at + 1, length)?;
                    Properties::read(raw, WORD, offset + at + 1, losses)?
                }
            };
            if runs.len() >= MAX_RANGES {
                return Err(Error::Limit);
            }
            runs.push(Run {
                start: left,
                end: right,
                properties,
            });
        }
    }
    Ok(runs)
}
