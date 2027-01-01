use std::ops::Range;

use eoc_model::{Break, Format, Model, Object, ParagraphProperties, TextFormat, UnreadKind};

use super::binary::{Plc, slice, uint, word};
use super::fib::{FIELDS, Fib, SECTIONS};
use super::format::{Properties, Runs};
use super::pieces::Position;
use super::styles::{Styles, font_index};
use super::{Losses, MAX_RANGES, WORD, lost};
use crate::{ConversionEffect, Error, MAX_EXPANDED_BYTES, Result};

fn sections(fib: &Fib, stream: &[u8], table: &[u8], losses: &mut Losses) -> Result<Vec<usize>> {
    let raw = &table[fib.range(SECTIONS)];
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let sections = Plc::new(raw, 12)?;
    sections.ordered()?;
    if sections.count == 0 || sections.point(0)? != 0 || sections.point(sections.count)? < fib.main
    {
        return Err(Error::InvalidPackage);
    }
    let mut ends = Vec::new();
    for index in 0..sections.count {
        if index != 0 {
            let start = sections.point(index)?;
            if start >= fib.main {
                return Err(Error::InvalidPackage);
            }
            ends.push(start - 1);
        }
        let offset = uint(sections.item(index)?, 2)?;
        if offset != u32::MAX as usize {
            if offset < fib.header_len {
                return Err(Error::InvalidPackage);
            }
            let len = usize::from(word(stream, offset)?);
            if len > i16::MAX as usize {
                return Err(Error::InvalidPackage);
            }
            slice(stream, offset + 2, len)?;
            losses.mark(
                WORD,
                offset..offset + 2 + len,
                "Sepx",
                ConversionEffect::Discard,
            )?;
        }
    }
    Ok(ends)
}

#[derive(Default)]
struct Fields {
    listed: Vec<(usize, char)>,
    next: usize,
    results: Vec<bool>,
    instructions: usize,
}

impl Fields {
    fn new(fib: &Fib, table: &[u8]) -> Result<Self> {
        let raw = &table[fib.range(FIELDS)];
        let mut fields = Self::default();
        if !raw.is_empty() {
            let plc = Plc::new(raw, 2)?;
            plc.ordered()?;
            if plc.point(plc.count)? > fib.main {
                return Err(Error::InvalidPackage);
            }
            for index in 0..plc.count {
                let code = plc.item(index)?[0] & 0x1f;
                if !matches!(code, 0x13..=0x15) {
                    return Err(Error::InvalidPackage);
                }
                fields.listed.push((plc.point(index)?, char::from(code)));
            }
        }
        Ok(fields)
    }

    // MS-DOC §2.8.25. Only cached results are visible, including nested field results.
    fn accept(&mut self, c: char, pos: Position, losses: &mut Losses) -> Result<bool> {
        let listed = self.listed.get(self.next).copied();
        if listed.is_some_and(|(cp, marker)| cp < pos.cp || (cp == pos.cp && marker != c)) {
            return Err(Error::InvalidPackage);
        }
        match c {
            '\u{13}' => {
                if self.results.len() >= 1024 {
                    return Err(Error::Limit);
                }
                self.results.push(false);
                self.instructions += 1;
            }
            '\u{14}' => {
                let result = self.results.last_mut().ok_or(Error::InvalidPackage)?;
                if *result {
                    return Err(Error::InvalidPackage);
                }
                *result = true;
                self.instructions -= 1;
            }
            '\u{15}' => {
                if !self.results.pop().ok_or(Error::InvalidPackage)? {
                    self.instructions -= 1;
                }
            }
            _ => return Ok(self.instructions == 0),
        }
        if listed == Some((pos.cp, c)) {
            self.next += 1;
        } else {
            // XE, TC, RD, TA and PRIVATE fields are not recorded in Plcfld.
            losses.mark(
                WORD,
                pos.fc..pos.end,
                "Fld",
                ConversionEffect::LoseEditability,
            )?;
        }
        Ok(false)
    }
}

struct SourceRun {
    bytes: Range<usize>,
    source: Range<usize>,
    direct: Properties,
}

#[derive(Default)]
struct Paragraph {
    raw: String,
    runs: Vec<SourceRun>,
}

struct Rendered {
    text: String,
    formats: Vec<TextFormat>,
    breaks: Vec<(usize, Break)>,
}

impl Paragraph {
    fn push(&mut self, c: char, pos: Position, direct: Properties) -> Result<()> {
        let start = self.raw.len();
        if c.len_utf8() > MAX_EXPANDED_BYTES - start {
            return Err(Error::Limit);
        }
        self.raw
            .try_reserve(c.len_utf8())
            .map_err(|_| Error::Limit)?;
        self.raw.push(c);
        if let Some(last) = self.runs.last_mut()
            && last.source.end == pos.fc
            && last.direct == direct
        {
            last.source.end = pos.end;
            last.bytes.end = self.raw.len();
            return Ok(());
        }
        if self.runs.len() >= MAX_RANGES {
            return Err(Error::Limit);
        }
        self.runs.push(SourceRun {
            bytes: start..self.raw.len(),
            source: pos.fc..pos.end,
            direct,
        });
        Ok(())
    }

    fn render(
        &self,
        style: Properties,
        styles: &Styles,
        losses: &mut Losses,
        selected: bool,
        budget: &mut usize,
    ) -> Result<Rendered> {
        let mut out = String::new();
        let mut formats = Vec::new();
        let mut breaks = Vec::new();
        for run in &self.runs {
            let props = styles.character(run.direct, style)?;
            if !props.visible() {
                losses.mark(WORD, run.source.clone(), "Chpx", ConversionEffect::Discard)?;
                continue;
            }
            let special = props.special == Some(1);
            let mut last_font = None;
            let mut start = out.len();
            let mut omitted = false;
            for c in self.raw[run.bytes.clone()].chars() {
                let (glyph, font) = match (special, c) {
                    (true, '<' | '>') => {
                        omitted = true;
                        continue;
                    }
                    (true, '(') => {
                        let Some((font, code)) = props.symbol else {
                            omitted = true;
                            continue;
                        };
                        let value = char::from_u32(u32::from(code))
                            .filter(|v| !v.is_control())
                            .ok_or(Error::InvalidPackage)?;
                        (value, font)
                    }
                    (_, '\u{c}' | '\u{e}') => {
                        *budget = budget
                            .checked_sub(size_of::<(usize, Break)>())
                            .ok_or(Error::Limit)?;
                        if selected {
                            let kind = if c == '\u{c}' {
                                Break::Page
                            } else {
                                Break::Column
                            };
                            breaks.push((out.len(), kind));
                        }
                        ('\n', font_index(props, c))
                    }
                    _ => (c, font_index(props, c)),
                };
                *budget = budget.checked_sub(glyph.len_utf8()).ok_or(Error::Limit)?;
                if !selected {
                    continue;
                }
                if let Some(previous) = last_font
                    && previous != font
                {
                    append(
                        &mut formats,
                        start..out.len(),
                        styles.format(props, previous)?,
                        budget,
                    )?;
                    start = out.len();
                }
                last_font = Some(font);
                out.try_reserve(glyph.len_utf8())
                    .map_err(|_| Error::Limit)?;
                out.push(glyph);
            }
            if omitted {
                losses.mark(
                    WORD,
                    run.source.clone(),
                    "sprmCFSpec",
                    ConversionEffect::Discard,
                )?;
            }
            if let Some(font) = last_font {
                append(
                    &mut formats,
                    start..out.len(),
                    styles.format(props, font)?,
                    budget,
                )?;
            }
        }
        Ok(Rendered {
            text: out,
            formats,
            breaks,
        })
    }
}

fn append(
    formats: &mut Vec<TextFormat>,
    bytes: Range<usize>,
    format: Format,
    budget: &mut usize,
) -> Result<()> {
    if bytes.is_empty() || format == Format::default() {
        return Ok(());
    }
    if let Some(last) = formats.last_mut()
        && last.bytes.end == bytes.start
        && last.format == format
    {
        last.bytes.end = bytes.end;
        return Ok(());
    }
    let cost = size_of::<TextFormat>() + format.font_family.as_ref().map_or(0, String::len);
    *budget = budget.checked_sub(cost).ok_or(Error::Limit)?;
    formats.push(TextFormat { bytes, format });
    Ok(())
}

pub(super) struct Reader<'a> {
    range: Range<usize>,
    model: Model,
    count: usize,
    budget: usize,
    styles: &'a Styles,
    runs: &'a Runs,
    char_range: Range<usize>,
    char_props: Properties,
    paragraph: Paragraph,
    sections: Vec<usize>,
    section: usize,
    fields: Fields,
}

impl<'a> Reader<'a> {
    pub fn new(
        fib: &Fib,
        stream: &[u8],
        table: &[u8],
        range: Range<usize>,
        styles: &'a Styles,
        runs: &'a Runs,
        losses: &mut Losses,
    ) -> Result<Self> {
        Ok(Self {
            range,
            model: Model::default(),
            count: 0,
            budget: MAX_EXPANDED_BYTES,
            styles,
            runs,
            char_range: 0..0,
            char_props: Properties::default(),
            paragraph: Paragraph::default(),
            sections: sections(fib, stream, table, losses)?,
            section: 0,
            fields: Fields::new(fib, table)?,
        })
    }

    pub fn push(&mut self, character: char, pos: Position, losses: &mut Losses) -> Result<()> {
        if !self.char_range.contains(&pos.fc) {
            let (props, end) = self.runs.character(pos.fc)?;
            self.char_range = pos.fc..end;
            self.char_props = props;
        }
        if self.char_range.end < pos.end {
            return Err(Error::InvalidPackage);
        }
        let section_end = self.sections.get(self.section) == Some(&pos.cp);
        if section_end {
            if character != '\u{c}' {
                return Err(Error::InvalidPackage);
            }
            self.section += 1;
        }
        if !self.fields.accept(character, pos, losses)? {
            return Ok(());
        }
        let flatten = |losses: &mut Losses, name| {
            losses.mark(WORD, pos.fc..pos.end, name, ConversionEffect::Flatten)
        };
        let visible = match character {
            '\r' => return self.end_paragraph(pos, losses),
            '\u{7}' => {
                flatten(losses, "CellMark")?;
                return self.end_paragraph(pos, losses);
            }
            '\u{c}' if section_end => {
                flatten(losses, "PlcfSed")?;
                return self.end_paragraph(pos, losses);
            }
            '\u{c}' | '\u{e}' | '\t' => character,
            '\u{b}' | '\n' => '\n',
            '\u{1e}' => '\u{2011}',
            '\u{1f}' => '\u{ad}',
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {
                losses.mark(WORD, pos.fc..pos.end, "Control", ConversionEffect::Discard)?;
                return Ok(());
            }
            c => c,
        };
        self.paragraph
            .push(visible, pos, pos.modifier.overlay(self.char_props))
    }

    fn end_paragraph(&mut self, pos: Position, losses: &mut Losses) -> Result<()> {
        let direct = pos.modifier.overlay(self.runs.paragraph(pos.fc)?);
        if direct.row_end == Some(true) && self.paragraph.raw.is_empty() {
            losses.mark(WORD, pos.fc..pos.end, "Ttp", ConversionEffect::Flatten)?;
            return Ok(());
        }
        let (properties, flow, style) = self.styles.paragraph(direct)?;
        let selected = self.range.contains(&self.count);
        let Rendered {
            text,
            formats,
            breaks,
        } = self
            .paragraph
            .render(style, self.styles, losses, selected, &mut self.budget)?;
        let cost = size_of::<Object>() + size_of::<ParagraphProperties>();
        self.budget = self.budget.checked_sub(cost).ok_or(Error::Limit)?;
        if selected {
            let id = self.model.insert(Object::Paragraph(text))?;
            self.model.set_paragraph_format(id, properties)?;
            self.model.set_paragraph_properties(
                id,
                ParagraphProperties {
                    flow,
                    breaks,
                    ..ParagraphProperties::default()
                },
            )?;
            if !formats.is_empty() {
                self.model.record_text_formats(id, &formats)?;
            }
            if direct.list.or(style.list).is_some_and(|list| list > 0) {
                let place = pos.fc..pos.end;
                lost::text(&mut self.model, WORD, place, UnreadKind::Text, Some(id))?;
            }
        }
        self.paragraph.raw.clear();
        self.paragraph.runs.clear();
        self.count += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<(Model, usize)> {
        if self.count == 0
            || !self.paragraph.raw.is_empty()
            || self.section != self.sections.len()
            || self.fields.next != self.fields.listed.len()
            || !self.fields.results.is_empty()
        {
            return Err(Error::InvalidPackage);
        }
        Ok((self.model, self.count))
    }
}
