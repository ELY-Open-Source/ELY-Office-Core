use std::ops::Range;

use super::binary::{uint, word};
use super::{Losses, WORD};
use crate::{ConversionEffect, Error, Result};

const PAIRS: usize = 154;
pub(super) const MAX_FIB: usize = PAIRS + 183 * 8 + 2 + 5 * 2;
pub(super) const STYLES: usize = 1;
pub(super) const SECTIONS: usize = 6;
pub(super) const CHARACTERS: usize = 12;
pub(super) const PARAGRAPHS: usize = 13;
pub(super) const FONTS: usize = 15;
pub(super) const FIELDS: usize = 16;
const DOP: usize = 31;
pub(super) const CLX: usize = 33;

pub(super) struct Fib {
    pub table: &'static str,
    pub word_len: usize,
    pub header_len: usize,
    pub main: usize,
    pub total: usize,
    /// Characters of the footnotes, headers, comments, endnotes, text boxes and text boxes in headers,
    /// which follow the body in this order.
    pub stories: [usize; 6],
    pairs: Vec<Range<usize>>,
    version: u16,
    flags: u16,
    glossary: usize,
}

// MS-DOC §§2.5.1–2.5.11. Reserved entries and the file time are not stream references.
fn ignored(index: usize) -> bool {
    matches!(
        index,
        0 | 7 | 14 | 20 | 25 | 26 | 34 | 35 | 38 | 39 | 45 | 49 | 69 | 87 | 108 | 131 | 145 | 164
            ..=182
    )
}

fn in_word(index: usize) -> bool {
    matches!(index, 77..=79 | 119)
}

impl Fib {
    pub fn parse(prefix: &[u8], len: usize) -> Result<Self> {
        if word(prefix, 0)? != 0xa5ec {
            return Err(Error::InvalidPackage);
        }
        let flags = word(prefix, 10)?;
        if flags & 0x0100 != 0 {
            return Err(Error::CredentialRequired);
        }
        if word(prefix, 2)? < 0x00c1 {
            return Err(Error::Unsupported);
        }
        if flags & 0x1000 == 0
            || !matches!(word(prefix, 12)?, 0xbf | 0xc1)
            || uint(prefix, 14)? != 0
            || word(prefix, 32)? != 14
            || word(prefix, 62)? != 22
        {
            return Err(Error::InvalidPackage);
        }
        let count = usize::from(word(prefix, PAIRS - 2)?);
        if !matches!(count, 93 | 108 | 136 | 164 | 183) {
            return Err(Error::InvalidPackage);
        }
        let next = PAIRS + count * 8;
        let extra = usize::from(word(prefix, next)?);
        let version = word(prefix, if extra == 0 { 2 } else { next + 2 })?;
        let expected = match version {
            0x00c1 => (93, 0),
            0x00d9 => (108, 2),
            0x0101 => (136, 2),
            0x010c => (164, 2),
            0x0112 => (183, 5),
            _ => return Err(Error::Unsupported),
        };
        let header_len = next + 2 + extra * 2;
        let word_len = uint(prefix, 64)?;
        if (count, extra) != expected
            || header_len > prefix.len()
            || word_len < header_len
            || word_len > len
            || len > i32::MAX as usize
        {
            return Err(Error::InvalidPackage);
        }
        let glossary = usize::from(word(prefix, 8)?) * 512;
        if glossary != 0 && (flags & 3 != 1 || glossary < header_len || glossary >= word_len) {
            return Err(Error::InvalidPackage);
        }
        let main = uint(prefix, 76)?;
        let mut total = main;
        let mut stories = [0; 6];
        for (size, offset) in stories.iter_mut().zip([80, 84, 92, 96, 100, 104]) {
            *size = uint(prefix, offset)?;
            total = total.checked_add(*size).ok_or(Error::InvalidPackage)?;
        }
        if main == 0 || total >= i32::MAX as usize {
            return Err(Error::InvalidPackage);
        }
        total += usize::from(total != main);
        let mut pairs = Vec::with_capacity(count);
        for index in 0..count {
            let at = PAIRS + index * 8;
            let size = uint(prefix, at + 4)?;
            if size == 0 || ignored(index) {
                pairs.push(0..0);
            } else {
                let start = uint(prefix, at)?;
                let end = start.checked_add(size).ok_or(Error::InvalidPackage)?;
                pairs.push(start..end);
            }
        }
        Ok(Self {
            table: if flags & 0x0200 != 0 {
                "1Table"
            } else {
                "0Table"
            },
            word_len,
            header_len,
            main,
            total,
            stories,
            pairs,
            version,
            flags,
            glossary,
        })
    }

    pub fn validate(&self, table_len: usize) -> Result<()> {
        for (index, range) in self.pairs.iter().enumerate() {
            let limit = if in_word(index) {
                self.word_len
            } else {
                table_len
            };
            if range.end > limit {
                return Err(Error::InvalidPackage);
            }
        }
        for index in [CHARACTERS, PARAGRAPHS] {
            let area = &self.pairs[index];
            if area.start == 0 || area.len() < 12 || !(area.len() - 4).is_multiple_of(8) {
                return Err(Error::InvalidPackage);
            }
        }
        let dop = self.pairs[DOP].len();
        let valid_dop = match self.version {
            0x00c1 => dop == 500,
            0x00d9 => dop == 544,
            0x0101 => dop == 594,
            0x010c => dop == 616,
            0x0112 => matches!(dop, 674 | 690 | 694),
            _ => false,
        };
        if !valid_dop || self.pairs[STYLES].len() < 20 || self.pairs[CLX].len() < 21 {
            return Err(Error::InvalidPackage);
        }
        Ok(())
    }

    pub fn range(&self, index: usize) -> Range<usize> {
        self.pairs[index].clone()
    }

    pub fn differences(&self, losses: &mut Losses) -> Result<()> {
        use ConversionEffect::{Discard, Flatten, LoseEditability};
        if self.glossary != 0 {
            losses.mark(WORD, self.glossary..self.glossary + 1, "AutoText", Discard)?;
        }
        if self.flags & 0x0c03 != 0 {
            losses.mark(WORD, 10..12, "FibBase", Discard)?;
        }
        for (index, area) in self.pairs.iter().enumerate() {
            if area.is_empty() {
                continue;
            }
            let (name, effect) = match index {
                CHARACTERS | PARAGRAPHS | CLX => continue,
                STYLES => ("Stshf", Flatten),
                FONTS => ("SttbfFfn", Flatten),
                SECTIONS => ("PlcfSed", Flatten),
                FIELDS => ("PlcfFldMom", LoseEditability),
                DOP => ("Dop", Discard),
                2 | 3 => ("Plcffnd", Discard),
                4 | 5 => ("Plcfand", Discard),
                11 => ("PlcfHdd", Discard),
                24 => ("Cmds", Discard),
                40 | 41 => ("PlcSpa", Discard),
                46 | 47 => ("Plcfend", Discard),
                50 => ("DggInfo", Discard),
                56..=59 => ("PlcfTxbx", Discard),
                73 => ("PlfLst", Discard),
                74 => ("PlfLfo", Discard),
                _ => ("FibRgFcLcb", Discard),
            };
            let stream = if in_word(index) { WORD } else { self.table };
            losses.mark(stream, area.clone(), name, effect)?;
        }
        Ok(())
    }
}
