//! MS-DOC 12.5 §§2.1, 2.4–2.6, 2.8–2.9. All stream offsets are local to their CFB entry.
mod binary;
mod fib;
mod format;
mod pieces;
mod styles;
#[cfg(test)]
mod tests;
mod text;

use std::io::{Cursor, Read};
use std::ops::Range;

use cfb::CompoundFile;
use eoc_model::{Model, UnreadKind};

use self::fib::Fib;
use super::lost;
use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

const WORD: &str = "WordDocument";
const MAX_RANGES: usize = 1_048_576;
type Container<'a> = CompoundFile<Cursor<&'a [u8]>>;

struct Source<'a> {
    file: Container<'a>,
    fib: Fib,
    table_len: usize,
}

fn source(bytes: &[u8]) -> Result<Source<'_>> {
    if bytes.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let mut file = CompoundFile::open(Cursor::new(bytes)).map_err(|_| Error::InvalidPackage)?;
    let fib = {
        let mut stream = file.open_stream(WORD).map_err(|_| Error::InvalidPackage)?;
        let len = usize::try_from(stream.len()).map_err(|_| Error::Limit)?;
        let mut prefix = [0; fib::MAX_FIB];
        let size = len.min(prefix.len());
        stream
            .read_exact(&mut prefix[..size])
            .map_err(|_| Error::InvalidPackage)?;
        Fib::parse(&prefix[..size], len)?
    };
    if file.is_stream("encryption") {
        return Err(Error::InvalidPackage);
    }
    let table_len = file
        .open_stream(fib.table)
        .map_err(|_| Error::InvalidPackage)?
        .len();
    let table_len = usize::try_from(table_len).map_err(|_| Error::Limit)?;
    if fib
        .word_len
        .checked_add(table_len)
        .is_none_or(|n| n > MAX_EXPANDED_BYTES)
    {
        return Err(Error::Limit);
    }
    fib.validate(table_len)?;
    Ok(Source {
        file,
        fib,
        table_len,
    })
}

pub(super) fn probe(bytes: &[u8]) -> Result<()> {
    source(bytes).map(drop)
}

fn stream(file: &mut Container<'_>, name: &str, len: usize) -> Result<Vec<u8>> {
    let mut source = file.open_stream(name).map_err(|_| Error::InvalidPackage)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    bytes.resize(len, 0);
    source
        .read_exact(&mut bytes)
        .map_err(|_| Error::InvalidPackage)?;
    Ok(bytes)
}

pub(super) fn read(
    bytes: &[u8],
    range: Range<usize>,
) -> Result<(Model, Vec<ConversionDifference>, usize)> {
    if range.start > range.end {
        return Err(Error::InvalidRange);
    }
    let Source {
        mut file,
        fib,
        table_len,
    } = source(bytes)?;
    let mut losses = Losses::new(range.start == 0);
    if losses.enabled {
        for (index, entry) in file.walk().enumerate() {
            if index > 65_536 {
                return Err(Error::Limit);
            }
            let path = entry.path().to_str().ok_or(Error::InvalidPackage)?;
            let path = path.trim_start_matches(['/', '\\']).replace('\\', "/");
            if !path.is_empty()
                && !path.eq_ignore_ascii_case(WORD)
                && !path.eq_ignore_ascii_case(fib.table)
            {
                losses.part(path)?;
            }
        }
    }
    let word = stream(&mut file, WORD, fib.word_len)?;
    let table = stream(&mut file, fib.table, table_len)?;
    fib.differences(&mut losses)?;
    let styles = styles::Styles::read(&fib, &table, &mut losses)?;
    let runs = format::Runs::read(&fib, &word, &table, &mut losses)?;
    let pieces = pieces::Pieces::read(&fib, &table, &mut losses)?;
    let mut reader = text::Reader::new(&fib, &word, &table, range, &styles, &runs, &mut losses)?;
    pieces.scan(&word, &fib, &mut reader, &mut losses)?;
    let (mut model, count) = reader.finish()?;
    for (index, story) in losses.stories.iter().enumerate() {
        let Some(bytes) = story.clone() else {
            continue;
        };
        let kind = match index {
            0 | 3 => UnreadKind::Note,
            1 => UnreadKind::Block,
            4 | 5 => UnreadKind::TextBox,
            _ => {
                lost::form(&mut model, WORD, bytes)?;
                continue;
            }
        };
        lost::text(&mut model, WORD, bytes, kind, None)?;
    }
    for loss in &losses.items {
        // One of these ends each table row, and this table places the drawings.
        if let ConversionSubject::Markup { part, bytes, name } = &loss.subject
            && matches!(name.as_str(), "Ttp" | "PlcSpa")
        {
            lost::form(&mut model, part, bytes.clone())?;
        }
    }
    Ok((model, losses.items, count))
}

struct Losses {
    enabled: bool,
    bytes_left: usize,
    items: Vec<ConversionDifference>,
    /// Where visible characters of each story behind the body lie.
    stories: [Option<Range<usize>>; 6],
}

impl Losses {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            bytes_left: MAX_EXPANDED_BYTES,
            items: Vec::new(),
            stories: Default::default(),
        }
    }

    fn story(&mut self, fib: &Fib, position: pieces::Position) {
        let mut rest = position.cp - fib.main;
        let found = fib.stories.iter().position(|&size| {
            let here = rest < size;
            rest = rest.saturating_sub(size);
            here
        });
        if let Some(index) = found.filter(|_| self.enabled) {
            let bytes = position.fc..position.end;
            let story = self.stories[index].get_or_insert_with(|| bytes.clone());
            *story = story.start.min(bytes.start)..story.end.max(bytes.end);
        }
    }

    fn push(
        &mut self,
        subject: ConversionSubject,
        effect: ConversionEffect,
        bytes: usize,
    ) -> Result<()> {
        if self.items.len() >= 65_536 {
            return Err(Error::Limit);
        }
        self.bytes_left = self.bytes_left.checked_sub(bytes).ok_or(Error::Limit)?;
        self.items.push(ConversionDifference { subject, effect });
        Ok(())
    }

    fn part(&mut self, path: String) -> Result<()> {
        let len = path.len();
        self.push(
            ConversionSubject::Part(path),
            ConversionEffect::Discard,
            len,
        )
    }

    fn mark(
        &mut self,
        part: &str,
        bytes: Range<usize>,
        name: &str,
        effect: ConversionEffect,
    ) -> Result<()> {
        if !self.enabled || bytes.is_empty() {
            return Ok(());
        }
        if let Some(ConversionDifference {
            subject:
                ConversionSubject::Markup {
                    part: last_part,
                    bytes: last,
                    name: last_name,
                },
            effect: last_effect,
        }) = self.items.last_mut()
            && last_part == part
            && last_name == name
            && *last_effect == effect
            && last.end == bytes.start
        {
            last.end = bytes.end;
            return Ok(());
        }
        self.push(
            ConversionSubject::Markup {
                part: part.into(),
                bytes,
                name: name.into(),
            },
            effect,
            part.len() + name.len(),
        )
    }
}
