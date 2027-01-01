use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{Alignment, ParagraphFormat, Script};

use super::{Characters, Destination, Reader, encoding, number};
use crate::{ConversionEffect, Error, Result};

impl Reader {
    fn unicode(&mut self, value: Option<i32>) -> Result<()> {
        let unit = match value {
            Some(n @ -32768..=65535) => n as u16,
            _ => return Err(Error::InvalidPackage),
        };
        self.fallback = usize::from(self.group.uc);
        let scalar = match (self.surrogate.take(), unit) {
            (None, 0xd800..=0xdbff) => {
                self.surrogate = Some(unit);
                return Ok(());
            }
            (Some(high), 0xdc00..=0xdfff) => {
                0x10000 + (u32::from(high - 0xd800) << 10) + u32::from(unit - 0xdc00)
            }
            (None, n) => u32::from(n),
            _ => return Err(Error::InvalidPackage),
        };
        let ch = char::from_u32(scalar).ok_or(Error::InvalidPackage)?;
        self.emit(ch.encode_utf8(&mut [0; 4]))
    }

    pub(super) fn symbol(&mut self, symbol: u8, span: Range<usize>) -> Result<()> {
        match symbol {
            b'~' => self.emit("\u{a0}"),
            b'-' => self.emit("\u{ad}"),
            b'_' => self.emit("\u{2011}"),
            b'\t' => self.emit("\t"),
            b'\r' | b'\n' => self.word("par", None, span),
            b'*' => Err(Error::InvalidPackage),
            b if b.is_ascii_graphic() => {
                self.output.note(
                    char::from(b).encode_utf8(&mut [0; 4]),
                    span,
                    ConversionEffect::Discard,
                )?;
                Ok(())
            }
            _ => Err(Error::InvalidPackage),
        }
    }

    pub(super) fn word(
        &mut self,
        word: &str,
        value: Option<i32>,
        span: Range<usize>,
    ) -> Result<()> {
        if word == "u" {
            return self.unicode(value);
        }
        if self.surrogate.is_some() || word == "rtf" {
            return Err(Error::InvalidPackage);
        }
        if word == "uc" {
            let count: u16 = number(value)?;
            if count > i16::MAX as u16 {
                return Err(Error::InvalidPackage);
            }
            self.group.uc = count;
            return Ok(());
        }
        let handled = match self.group.destination {
            Destination::Fonts => self.tables.font_control(word, value)?,
            Destination::Colors => self.tables.component(word, value)?,
            Destination::Body => return self.body(word, value, span),
            _ => true,
        };
        if !handled {
            self.output.note(word, span, ConversionEffect::Discard)?;
        }
        Ok(())
    }

    fn body(&mut self, word: &str, value: Option<i32>, span: Range<usize>) -> Result<()> {
        if let Some(text) = special(word) {
            return self.emit(text);
        }
        match word {
            "fldinst" | "fldrslt" | "field" | "object" | "objdata" | "fontfile" | "fontemb" => {
                return Err(Error::InvalidPackage);
            }
            "ansi" => self.group.page = 1252,
            "mac" => self.group.page = 10000,
            "pc" => self.group.page = 437,
            "pca" => self.group.page = 850,
            "ansicpg" => self.group.page = encoding::document_page(number(value)?)?,
            "deff" => {
                let id = number(value)?;
                self.default_font = Some((id, span));
                self.group.chars.font = Some(id);
            }
            "f" => {
                let id = number(value)?;
                self.group.chars.font = Some(id);
                if self.tables.family(Some(id)).is_none() {
                    self.output.note(word, span, ConversionEffect::Discard)?;
                }
            }
            "plain" => {
                self.group.chars = Characters {
                    font: self.default_font.as_ref().map(|(id, _)| *id),
                    ..Characters::default()
                };
                self.group.hidden = false;
            }
            "b" => self.group.chars.bold = Some(value != Some(0)),
            "i" => self.group.chars.italic = Some(value != Some(0)),
            "fs" => {
                let size: u16 = number(value)?;
                let size = NonZeroU32::new(u32::from(size) * 50).ok_or(Error::InvalidPackage)?;
                self.group.chars.size = Some(size);
            }
            "cf" => self.group.chars.color = self.tables.color(number(value)?)?,
            "highlight" => {
                let index = number(value)?;
                self.group.chars.highlight = if index == 0 {
                    None
                } else {
                    self.tables.color(index)?
                };
            }
            "super" => self.group.chars.script = Some(Script::Superscript),
            "sub" => self.group.chars.script = Some(Script::Subscript),
            "nosupersub" => self.group.chars.script = Some(Script::Baseline),
            "pard" | "ql" | "qc" | "qr" | "qj" | "outlinelevel" => {
                self.paragraph_control(word, value)?;
            }
            "par" => self.end_paragraph()?,
            "cell" | "nestcell" | "row" | "nestrow" | "sect" | "page" | "column" => {
                self.output.note(word, span, ConversionEffect::Flatten)?;
                match word {
                    "cell" | "nestcell" => self.emit("\t")?,
                    "page" | "column" => self.emit("\n")?,
                    _ => self.end_paragraph()?,
                }
            }
            "v" | "deleted" => {
                let on = value != Some(0);
                if word == "v" {
                    self.group.hidden = on;
                } else {
                    self.group.deleted = on;
                }
                if on {
                    self.output.note(word, span, ConversionEffect::Discard)?;
                }
            }
            _ => {
                self.output.note(word, span, ConversionEffect::Discard)?;
            }
        }
        Ok(())
    }

    fn end_paragraph(&mut self) -> Result<()> {
        if self.group.hidden || self.group.deleted {
            return Ok(());
        }
        self.output.end_paragraph(self.group.paragraph)
    }

    fn paragraph_control(&mut self, word: &str, value: Option<i32>) -> Result<()> {
        let format = &mut self.group.paragraph;
        match word {
            "pard" => *format = ParagraphFormat::default(),
            "ql" => format.alignment = Some(Alignment::Start),
            "qc" => format.alignment = Some(Alignment::Center),
            "qr" => format.alignment = Some(Alignment::End),
            "qj" => format.alignment = Some(Alignment::Justify),
            "outlinelevel" => {
                format.heading_level = match value {
                    Some(n @ 0..=8) => NonZeroU32::new(n as u32 + 1),
                    Some(9) => None,
                    _ => return Err(Error::InvalidPackage),
                }
            }
            _ => return Err(Error::InvalidPackage),
        }
        self.output.paragraph = *format;
        Ok(())
    }
}

pub(crate) fn special(word: &str) -> Option<&'static str> {
    Some(match word {
        "tab" => "\t",
        "line" => "\n",
        "emdash" => "\u{2014}",
        "endash" => "\u{2013}",
        "bullet" => "\u{2022}",
        "emspace" => "\u{2003}",
        "enspace" => "\u{2002}",
        "qmspace" => "\u{2005}",
        "lquote" => "\u{2018}",
        "rquote" => "\u{2019}",
        "ldblquote" => "\u{201c}",
        "rdblquote" => "\u{201d}",
        "ltrmark" => "\u{200e}",
        "rtlmark" => "\u{200f}",
        "zwbo" => "\u{200b}",
        "zwnbo" => "\u{feff}",
        "zwj" => "\u{200d}",
        "zwnj" => "\u{200c}",
        _ => return None,
    })
}
