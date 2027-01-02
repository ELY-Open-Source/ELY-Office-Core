use super::binary::{Plc, byte, slice, uint, word};
use super::fib::{CLX, Fib};
use super::format::Properties;
use super::text::Reader;
use super::{Losses, WORD};
use crate::{ConversionEffect, Error, MAX_EXPANDED_BYTES, Result};

pub(super) struct Pieces<'a> {
    directory: Plc<'a>,
    modifiers: Vec<Properties>,
    descriptors: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub cp: usize,
    pub fc: usize,
    pub end: usize,
    pub modifier: Properties,
}

// MS-DOC §2.9.73 defines its own single-byte exceptions, including no remap for 0x80.
fn compressed(input: u8) -> u16 {
    match input {
        0x82 => 0x201a,
        0x83 => 0x0192,
        0x84 => 0x201e,
        0x85 => 0x2026,
        0x86 => 0x2020,
        0x87 => 0x2021,
        0x88 => 0x02c6,
        0x89 => 0x2030,
        0x8a => 0x0160,
        0x8b => 0x2039,
        0x8c => 0x0152,
        0x91 => 0x2018,
        0x92 => 0x2019,
        0x93 => 0x201c,
        0x94 => 0x201d,
        0x95 => 0x2022,
        0x96 => 0x2013,
        0x97 => 0x2014,
        0x98 => 0x02dc,
        0x99 => 0x2122,
        0x9a => 0x0161,
        0x9b => 0x203a,
        0x9c => 0x0153,
        0x9f => 0x0178,
        _ => u16::from(input),
    }
}

impl<'a> Pieces<'a> {
    pub fn read(fib: &Fib, table: &'a [u8], losses: &mut Losses) -> Result<Self> {
        let range = fib.range(CLX);
        let start = range.start;
        let clx = &table[range];
        let mut at = 0;
        let mut modifiers = Vec::new();
        while byte(clx, at)? == 1 {
            if modifiers.len() >= 0x8000 {
                return Err(Error::Limit);
            }
            let len = usize::from(word(clx, at + 1)?);
            if len > 0x3fa2 {
                return Err(Error::InvalidPackage);
            }
            at += 3;
            let data = slice(clx, at, len)?;
            modifiers.push(Properties::read(data, fib.table, start + at, losses)?);
            at += len;
        }
        if byte(clx, at)? != 2 || uint(clx, at + 1)? != clx.len() - at - 5 {
            return Err(Error::InvalidPackage);
        }
        at += 5;
        let directory = Plc::new(&clx[at..], 8)?;
        directory.ordered()?;
        if directory.count == 0
            || directory.point(0)? != 0
            || directory.point(directory.count)? != fib.total
        {
            return Err(Error::InvalidPackage);
        }
        if fib.total > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let descriptors = start + at + 4 * (directory.count + 1);
        Ok(Self {
            directory,
            modifiers,
            descriptors,
        })
    }

    fn modifier(
        &self,
        fib: &Fib,
        index: usize,
        prm: u16,
        losses: &mut Losses,
    ) -> Result<Properties> {
        if prm & 1 == 1 {
            return self
                .modifiers
                .get(usize::from(prm >> 1))
                .copied()
                .ok_or(Error::InvalidPackage);
        }
        if let Some(value) = Properties::simple(prm)? {
            return Ok(value);
        }
        let at = self.descriptors + index * 8 + 6;
        losses.mark(fib.table, at..at + 2, "Prm0", ConversionEffect::Discard)?;
        Ok(Properties::default())
    }

    pub fn scan(
        &self,
        bytes: &[u8],
        fib: &Fib,
        reader: &mut Reader<'_>,
        losses: &mut Losses,
    ) -> Result<()> {
        let mut pending = None;
        for index in 0..self.directory.count {
            let first = self.directory.point(index)?;
            let last = self.directory.point(index + 1)?;
            let record = self.directory.item(index)?;
            let flags = word(record, 0)?;
            let fc = uint(record, 2)?;
            let packed = fc & 0x4000_0000 != 0;
            let offset = fc & 0x3fff_ffff;
            if flags & 4 != 0 || (packed && offset & 1 != 0) {
                return Err(Error::InvalidPackage);
            }
            let start = if packed { offset / 2 } else { offset };
            let stride = if packed { 1 } else { 2 };
            let modifier = self.modifier(fib, index, word(record, 6)?, losses)?;
            if start < fib.header_len {
                return Err(Error::InvalidPackage);
            }
            let raw = slice(bytes, start, (last - first) * stride)?;
            if last > fib.main {
                let rest = start + fib.main.saturating_sub(first) * stride;
                losses.mark(
                    WORD,
                    rest..start + raw.len(),
                    "Subdocument",
                    ConversionEffect::Discard,
                )?;
            }
            for (i, unit) in raw.chunks_exact(stride).enumerate() {
                let value = if packed {
                    compressed(unit[0])
                } else {
                    u16::from_le_bytes([unit[0], unit[1]])
                };
                let cp = first + i;
                if (flags & 1 != 0 && value == 13)
                    || ((cp + 1 == fib.main || cp + 1 == fib.total) && value != 13)
                {
                    return Err(Error::InvalidPackage);
                }
                let fc = start + i * stride;
                let position = Position {
                    cp,
                    fc,
                    end: fc + stride,
                    modifier,
                };
                let (scalar, position) = if let Some((high, pos)) = pending.take() {
                    if !(0xdc00..=0xdfff).contains(&value) {
                        return Err(Error::InvalidPackage);
                    }
                    let scalar =
                        0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(value) - 0xdc00);
                    (scalar, pos)
                } else if (0xd800..=0xdbff).contains(&value) {
                    pending = Some((value, position));
                    continue;
                } else {
                    (u32::from(value), position)
                };
                let character = char::from_u32(scalar).ok_or(Error::InvalidPackage)?;
                if position.cp < fib.main {
                    reader.push(character, position, losses)?;
                } else if !character.is_control() && !character.is_whitespace() {
                    losses.story(fib, position);
                }
            }
        }
        if pending.is_some() {
            return Err(Error::InvalidPackage);
        }
        Ok(())
    }
}
