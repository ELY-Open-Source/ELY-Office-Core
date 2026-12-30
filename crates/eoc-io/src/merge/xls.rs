//! MS-XLS 12.2 §§2.1.4, 2.1.7.20 and 2.4.28. All offsets are relative to Workbook.
mod cells;
mod strings;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use cfb::CompoundFile;
use eoc_model::Table;

use crate::{Error, MAX_EXPANDED_BYTES, Result};

const BOF: u16 = 0x0809;
const EOF: u16 = 0x000a;
const CONTINUE: u16 = 0x003c;
const BOUND_SHEET: u16 = 0x0085;
const SST: u16 = 0x00fc;
const WS_BOOL: u16 = 0x0081;
const WORKSHEET: u16 = 0x0010;
const CHART: u16 = 0x0020;

fn check(valid: bool) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(Error::InvalidPackage)
    }
}

fn charge(remaining: &mut usize, cost: usize) -> Result<()> {
    *remaining = remaining.checked_sub(cost).ok_or(Error::Limit)?;
    Ok(())
}

fn field<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    data.get(at..)
        .and_then(|s| s.first_chunk())
        .copied()
        .ok_or(Error::InvalidPackage)
}

fn word(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(field(data, at)?))
}

fn dword(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(field(data, at)?))
}

struct Records<'a> {
    rest: &'a [u8],
}

impl<'a> Records<'a> {
    fn read(&mut self) -> Result<(u16, &'a [u8])> {
        let kind = word(self.rest, 0)?;
        let len = usize::from(word(self.rest, 2)?);
        check(kind != 0 && len <= 8224)?;
        let (data, tail) = self.rest[4..]
            .split_at_checked(len)
            .ok_or(Error::InvalidPackage)?;
        self.rest = tail;
        match kind {
            0x002f => return Err(Error::CredentialRequired),
            EOF => check(data.is_empty())?,
            _ => {}
        }
        Ok((kind, data))
    }

    fn upcoming(&self) -> Result<u16> {
        word(self.rest, 0)
    }

    fn begin(&mut self, expected: u16) -> Result<()> {
        let (kind, data) = self.read()?;
        if matches!(kind, 0x0009 | 0x0209 | 0x0409) || (kind == BOF && word(data, 0)? != 0x0600) {
            return Err(Error::Unsupported);
        }
        check(kind == BOF && data.len() == 16 && word(data, 2)? == expected)
    }

    // Embedded chart substreams may contain Number records in their own coordinate space.
    fn chart(&mut self, data: &[u8]) -> Result<()> {
        let mut depth = 1usize;
        let mut header = data;
        loop {
            check(header.len() == 16 && word(header, 0)? == 0x0600 && word(header, 2)? == CHART)?;
            loop {
                match self.read()? {
                    (EOF, _) => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(());
                        }
                    }
                    (BOF, next) => {
                        depth += 1;
                        header = next;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
}

struct Sheet {
    kind: u16,
    selected: bool,
}

fn workbook(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let mut file = CompoundFile::open(Cursor::new(bytes)).map_err(|_| Error::InvalidPackage)?;
    if !file.is_stream("Workbook") && file.is_stream("Book") {
        return Err(Error::Unsupported);
    }
    let mut stream = file
        .open_stream("Workbook")
        .map_err(|_| Error::InvalidPackage)?;
    let len = usize::try_from(stream.len()).map_err(|_| Error::Limit)?;
    if len > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    check(len <= bytes.len())?;
    let mut result = Vec::new();
    result.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    result.resize(len, 0);
    stream
        .read_exact(&mut result)
        .map_err(|_| Error::InvalidPackage)?;
    Ok(result)
}

pub(super) fn read(bytes: &[u8], sheet: &str) -> Result<Table> {
    if sheet.is_empty() {
        return Err(Error::InvalidRange);
    }
    let stream = workbook(bytes)?;
    let mut records = Records { rest: &stream };
    records.begin(0x0005)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut directory = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut shared = None;
    loop {
        match records.read()? {
            (EOF, _) => break,
            (BOF, _) => return Err(Error::InvalidPackage),
            (BOUND_SHEET, data) => {
                let at = dword(data, 0)? as usize;
                let flags = word(data, 4)?;
                let state = flags & 3;
                check(at < stream.len() && state != 3)?;
                let kind = match flags >> 8 {
                    0 => WORKSHEET,
                    1 => 0x0040,
                    2 => CHART,
                    6 => 0x0006,
                    _ => return Err(Error::InvalidPackage),
                };
                let name = strings::sheet_name(&data[6..])?;
                let selected = name == sheet && state == 0 && kind == WORKSHEET;
                let key = name.to_uppercase();
                charge(
                    &mut remaining,
                    size_of::<String>() + size_of::<(usize, Sheet)>() + key.len(),
                )?;
                check(names.insert(key))?;
                check(directory.insert(at, Sheet { kind, selected }).is_none())?;
            }
            (SST, data) => {
                check(shared.is_none())?;
                shared = Some(strings::shared(data, &mut records, &mut remaining)?);
            }
            _ => {}
        }
    }
    check(!directory.is_empty())?;
    drop(names);
    let shared = shared.unwrap_or_default();
    let mut result = None;
    for (at, item) in directory {
        check(at == stream.len() - records.rest.len())?;
        records.begin(item.kind)?;
        let mut flags = None;
        let mut cells = cells::Reader::default();
        loop {
            match records.read()? {
                (EOF, _) => break,
                (BOF, data) => records.chart(data)?,
                (BOUND_SHEET | SST, _) => return Err(Error::InvalidPackage),
                (WS_BOOL, data) if item.kind == WORKSHEET => {
                    check(flags.is_none() && data.len() == 2)?;
                    let bits = word(data, 0)?;
                    if item.selected && bits & 0x10 != 0 {
                        return Err(Error::InvalidRange);
                    }
                    flags = Some(bits);
                }
                (kind, data) if item.selected => {
                    cells.record(kind, data, &mut records, &shared, &mut remaining)?;
                }
                _ => {}
            }
        }
        check(item.kind != WORKSHEET || flags.is_some())?;
        if item.selected {
            result = Some(cells.finish()?);
        }
    }
    check(records.rest.iter().all(|&b| b == 0))?;
    result.ok_or(Error::InvalidRange)
}
