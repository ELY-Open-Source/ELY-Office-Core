use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{Format, Model, Object, ParagraphFormat, Script, TextFormat};

use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Characters {
    pub font: Option<u16>,
    pub size: Option<NonZeroU32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub color: Option<[u8; 3]>,
    pub highlight: Option<[u8; 3]>,
    pub script: Option<Script>,
}

pub(super) struct Output {
    range: Range<usize>,
    model: Model,
    losses: Vec<ConversionDifference>,
    count: usize,
    bytes_left: usize,
    text: String,
    runs: Vec<TextFormat>,
    previous: Characters,
    has_text: bool,
    pub paragraph: ParagraphFormat,
}

impl Output {
    pub(super) fn new(range: Range<usize>) -> Self {
        Self {
            range,
            model: Model::default(),
            losses: Vec::new(),
            count: 0,
            bytes_left: MAX_EXPANDED_BYTES,
            text: String::new(),
            runs: Vec::new(),
            previous: Characters::default(),
            has_text: false,
            paragraph: ParagraphFormat::default(),
        }
    }

    pub(super) fn spend(&mut self, bytes: usize) -> Result<()> {
        self.bytes_left = self.bytes_left.checked_sub(bytes).ok_or(Error::Limit)?;
        Ok(())
    }

    pub(super) fn note(
        &mut self,
        name: &str,
        bytes: Range<usize>,
        effect: ConversionEffect,
    ) -> Result<Option<usize>> {
        if self.range.start != 0 {
            return Ok(None);
        }
        let index = self.losses.len();
        if index >= 65_536 {
            return Err(Error::Limit);
        }
        self.spend(size_of::<ConversionDifference>() + 3 + name.len())?;
        self.losses.push(ConversionDifference {
            subject: ConversionSubject::Markup {
                part: "rtf".into(),
                bytes,
                name: name.into(),
            },
            effect,
        });
        Ok(Some(index))
    }

    pub(super) fn end_group(&mut self, index: usize, end: usize) {
        if let ConversionSubject::Markup { bytes, .. } = &mut self.losses[index].subject {
            bytes.end = end;
        }
    }

    pub(super) fn mark_result(&mut self, index: usize) {
        self.losses[index].effect = ConversionEffect::Flatten;
    }

    pub(super) fn append(
        &mut self,
        value: &str,
        chars: Characters,
        family: Option<&str>,
        paragraph: ParagraphFormat,
    ) -> Result<()> {
        if value.is_empty() {
            return Ok(());
        }
        self.spend(value.len())?;
        self.has_text = true;
        self.paragraph = paragraph;
        if !self.range.contains(&self.count) {
            return Ok(());
        }
        let start = self.text.len();
        self.text
            .try_reserve(value.len())
            .map_err(|_| Error::Limit)?;
        self.text.push_str(value);
        let end = self.text.len();
        if self.previous == chars
            && let Some(last) = self.runs.last_mut()
            && last.bytes.end == start
        {
            last.bytes.end = end;
            return Ok(());
        }
        self.previous = chars;
        if chars == Characters::default() {
            return Ok(());
        }
        self.spend(size_of::<TextFormat>() + family.map_or(0, str::len))?;
        let format = Format {
            font_family: family.map(str::to_owned),
            font_size_hundredths_pt: chars.size,
            color_rgb: chars.color,
            highlight_rgb: chars.highlight,
            script: chars.script,
            bold: chars.bold,
            italic: chars.italic,
            ..Format::default()
        };
        if format != Format::default() {
            self.runs.try_reserve(1).map_err(|_| Error::Limit)?;
            self.runs.push(TextFormat {
                bytes: start..end,
                format,
            });
        }
        Ok(())
    }

    pub(super) fn end_paragraph(&mut self, paragraph: ParagraphFormat) -> Result<()> {
        self.spend(size_of::<Object>())?;
        if self.range.contains(&self.count) {
            let id = self
                .model
                .insert(Object::Paragraph(std::mem::take(&mut self.text)))?;
            if !self.runs.is_empty() {
                self.model.record_text_formats(id, &self.runs)?;
                self.runs.clear();
            }
            if paragraph != ParagraphFormat::default() {
                self.model.set_paragraph_format(id, paragraph)?;
            }
        }
        self.count += 1;
        self.has_text = false;
        self.paragraph = paragraph;
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<(Model, Vec<ConversionDifference>, usize)> {
        if self.has_text || self.count == 0 {
            self.end_paragraph(self.paragraph)?;
        }
        Ok((self.model, self.losses, self.count))
    }
}
