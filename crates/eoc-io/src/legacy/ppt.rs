//! MS-PPT 10.1 §§2.1–2.9 and MS-ODRAW 12.1 §2.2. Offsets are local to their CFB stream.
mod deck;
mod drawing;
mod images;
mod records;
mod show;
#[cfg(test)]
mod tests;
mod text;

use std::io::{Cursor, Read};
use std::ops::Range;

use cfb::CompoundFile;
use eoc_model::{Model, SlideNavigation};

use self::records::{Directory, Record};
use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

const DOCUMENT: &str = "PowerPoint Document";
const CURRENT: &str = "Current User";
const PICTURES: &str = "Pictures";
/// The size that PowerPoint gives to every shorter stream.
const FILLED_BYTES: usize = 4096;
const MAX_RECORDS: usize = 1_048_576;
type Container<'a> = CompoundFile<Cursor<&'a [u8]>>;

fn stream(file: &mut Container<'_>, name: &str, limit: usize) -> Result<Vec<u8>> {
    let mut entry = file.open_stream(name).map_err(|_| Error::InvalidPackage)?;
    let len = usize::try_from(entry.len()).map_err(|_| Error::Limit)?;
    if len > limit {
        return Err(Error::Limit);
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    bytes.resize(len, 0);
    entry
        .read_exact(&mut bytes)
        .map_err(|_| Error::InvalidPackage)?;
    Ok(bytes)
}

fn source(bytes: &[u8]) -> Result<(Container<'_>, Vec<u8>, usize)> {
    if bytes.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let mut file = CompoundFile::open(Cursor::new(bytes)).map_err(|_| Error::InvalidPackage)?;
    let edit = records::current(&stream(&mut file, CURRENT, FILLED_BYTES)?)?;
    let document = stream(&mut file, DOCUMENT, MAX_EXPANDED_BYTES)?;
    Ok((file, document, edit))
}

pub(super) fn probe(bytes: &[u8]) -> Result<()> {
    let (_, document, edit) = source(bytes)?;
    Directory::parse(&document, edit).map(drop)
}

/// Binds the finished pages of an import to its custom shows, show options and click actions.
pub(super) fn navigation(bytes: &[u8], models: &[&Model]) -> Result<SlideNavigation> {
    let (mut file, document, edit) = source(bytes)?;
    let directory = Directory::parse(&document, edit)?;
    let pages: Vec<_> = models.iter().flat_map(|m| m.slides()).copied().collect();
    let mut work = Work::new(false);
    let slides = deck::slide_ids(&directory, &pages, &mut work)?;
    let mut result = SlideNavigation {
        shows: deck::custom_shows(&directory, &slides, &mut work)?,
        ..Default::default()
    };
    show::setup(&directory, pages.len(), &mut result)?;
    if show::interactive(&document) {
        let pictures = pictures(&mut file, document.len())?;
        // Reading every page again yields the same object order as the published batches.
        let (_, _, clicks) = deck::load(&directory, &pictures, 0..usize::MAX, &mut work)?;
        let objects: Vec<_> = models.iter().flat_map(|m| m.order()).copied().collect();
        show::bind(&directory, clicks, &objects, &slides, &mut result)?;
    }
    Ok(result)
}

fn pictures(file: &mut Container<'_>, used: usize) -> Result<Vec<u8>> {
    if file.is_stream(PICTURES) {
        stream(file, PICTURES, MAX_EXPANDED_BYTES - used)
    } else {
        Ok(Vec::new())
    }
}

pub(super) fn read(
    bytes: &[u8],
    range: Range<usize>,
) -> Result<(Model, Vec<ConversionDifference>, usize)> {
    if range.start > range.end {
        return Err(Error::InvalidRange);
    }
    let (mut file, document, edit) = source(bytes)?;
    let directory = Directory::parse(&document, edit)?;
    let mut work = Work::new(range.start == 0);
    if work.report {
        for (index, entry) in file.walk().enumerate() {
            if index > 65_536 {
                return Err(Error::Limit);
            }
            let path = entry.path().to_str().ok_or(Error::InvalidPackage)?;
            let path = path.trim_start_matches(['/', '\\']).replace('\\', "/");
            if !path.is_empty()
                && ![DOCUMENT, PICTURES]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&path))
            {
                work.charge(path.len())?;
                work.note(ConversionSubject::Part(path), ConversionEffect::Discard)?;
            }
        }
    }
    let pictures = pictures(&mut file, document.len())?;
    let (model, count, _) = deck::load(&directory, &pictures, range, &mut work)?;
    Ok((model, work.losses, count))
}

struct Work {
    report: bool,
    losses: Vec<ConversionDifference>,
    left: usize,
    records: usize,
}

impl Work {
    fn new(report: bool) -> Self {
        Self {
            report,
            losses: Vec::new(),
            left: MAX_EXPANDED_BYTES,
            records: MAX_RECORDS,
        }
    }

    fn charge(&mut self, size: usize) -> Result<()> {
        self.left = self.left.checked_sub(size).ok_or(Error::Limit)?;
        Ok(())
    }

    fn count(&mut self) -> Result<()> {
        self.records = self.records.checked_sub(1).ok_or(Error::Limit)?;
        Ok(())
    }

    fn note(&mut self, subject: ConversionSubject, effect: ConversionEffect) -> Result<()> {
        if self.losses.len() >= 65_536 {
            return Err(Error::Limit);
        }
        self.losses.push(ConversionDifference { subject, effect });
        Ok(())
    }

    fn mark(&mut self, rec: Record<'_>, effect: ConversionEffect) -> Result<()> {
        if self.report {
            self.note(
                ConversionSubject::Markup {
                    part: DOCUMENT.into(),
                    bytes: rec.offset..rec.end(),
                    name: format!("0x{:04X}", rec.kind),
                },
                effect,
            )?;
        }
        Ok(())
    }

    fn discard(&mut self, rec: Record<'_>) -> Result<()> {
        self.mark(rec, ConversionEffect::Discard)
    }
}

fn unique<T>(slot: &mut Option<T>, value: T) -> Result<()> {
    if slot.replace(value).is_some() {
        Err(Error::InvalidPackage)
    } else {
        Ok(())
    }
}

// One master unit is 1/576 inch. Round half an EMU away from zero.
fn emu(value: i32) -> i64 {
    let scaled = i64::from(value) * 3175;
    (scaled + scaled.signum()) / 2
}
