//! MS-XLS 12.2 §§2.1.4, 2.1.7.20 and 2.4.28. All offsets are relative to Workbook.
mod cells;
mod formula;
mod grid;
mod links;
mod strings;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use cfb::CompoundFile;
use eoc_model::{SheetVisibility, Table};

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
    name: String,
    kind: u16,
    visibility: SheetVisibility,
}

#[derive(Default)]
struct Globals<'a> {
    sheets: Vec<Sheet>,
    shared: Option<Vec<String>>,
    links: links::Links<'a>,
    formats: Vec<grid::Format>,
    number_codes: BTreeMap<u16, String>,
}

impl Globals<'_> {
    // MS-XLS §§2.4.126 and 2.5.165. Locale-specific built-ins can have explicit overrides.
    fn number_code(&self, id: u16) -> Option<&str> {
        self.number_codes
            .get(&id)
            .map(String::as_str)
            .or_else(|| crate::sheet::styles::builtin(u32::from(id)))
    }

    fn read_code<'a>(
        &mut self,
        data: &'a [u8],
        records: &mut Records<'a>,
        remaining: &mut usize,
    ) -> Result<()> {
        let id = word(data, 0)?;
        check(matches!(id, 5..=8 | 23..=26 | 41..=44 | 63..=66 | 164..=392))?;
        let count = word(data, 2)?;
        check((1..=255).contains(&count) && data.get(4).is_some_and(|&flags| flags <= 1))?;
        let code = strings::single(&data[2..], records)?;
        check(!code.contains('\0'))?;
        charge(remaining, code.len() + size_of::<(u16, String)>())?;
        check(self.number_codes.insert(id, code).is_none())
    }
}

#[derive(Debug)]
pub(crate) struct Workbook {
    pub sheets: Vec<(String, SheetVisibility, Table)>,
    pub names: Vec<(Option<usize>, String, String)>,
}

fn workbook_stream(bytes: &[u8]) -> Result<Vec<u8>> {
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
    parse(bytes, Some(sheet))?
        .sheets
        .pop()
        .map(|(_, _, table)| table)
        .ok_or(Error::InvalidRange)
}

pub(crate) fn workbook(bytes: &[u8]) -> Result<Workbook> {
    parse(bytes, None)
}

fn parse(bytes: &[u8], selected: Option<&str>) -> Result<Workbook> {
    let stream = workbook_stream(bytes)?;
    let mut records = Records { rest: &stream };
    records.begin(0x0005)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut directory = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut globals = Globals::default();
    let complete = selected.is_none();
    loop {
        match records.read()? {
            (EOF, _) => break,
            (BOF, _) => return Err(Error::InvalidPackage),
            (BOUND_SHEET, data) => {
                let at = dword(data, 0)? as usize;
                let flags = word(data, 4)?;
                check(at < stream.len())?;
                let visibility = match flags & 3 {
                    0 => SheetVisibility::Visible,
                    1 => SheetVisibility::Hidden,
                    2 => SheetVisibility::VeryHidden,
                    _ => return Err(Error::InvalidPackage),
                };
                let kind = match flags >> 8 {
                    0 => WORKSHEET,
                    1 => 0x0040,
                    2 => CHART,
                    6 => 0x0006,
                    _ => return Err(Error::InvalidPackage),
                };
                let name = strings::sheet_name(&data[6..])?;
                let key = name.to_uppercase();
                charge(
                    &mut remaining,
                    size_of::<Sheet>()
                        + size_of::<String>()
                        + size_of::<(usize, usize)>()
                        + name.len()
                        + key.len(),
                )?;
                check(names.insert(key))?;
                check(directory.insert(at, globals.sheets.len()).is_none())?;
                globals.sheets.push(Sheet {
                    name,
                    kind,
                    visibility,
                });
            }
            (SST, data) => {
                check(globals.shared.is_none())?;
                globals.shared = Some(strings::shared(data, &mut records, &mut remaining)?);
            }
            (0x00e0, data) if complete => {
                charge(&mut remaining, size_of::<grid::Format>())?;
                globals.formats.push(grid::Format::parse(data)?);
            }
            (0x041e, data) if complete => globals.read_code(data, &mut records, &mut remaining)?,
            (0x0012 | 0x0019, data) if complete => protection(data)?,
            (0x005b, data) if complete => {
                if word(data, 2)? != 0 {
                    return Err(Error::ProtectionRequired);
                }
            }
            (kind, data) if complete => {
                globals
                    .links
                    .record(kind, data, &mut records, &mut remaining)?
            }
            _ => {}
        }
    }
    check(!directory.is_empty())?;
    drop(names);
    if complete && globals.sheets.iter().any(|sheet| sheet.kind != WORKSHEET) {
        return Err(Error::Unsupported);
    }
    if complete {
        check(
            globals
                .formats
                .iter()
                .all(|xf| xf.ifmt < 164 || globals.number_codes.contains_key(&xf.ifmt)),
        )?;
        check(
            globals
                .sheets
                .iter()
                .any(|sheet| sheet.visibility == SheetVisibility::Visible),
        )?;
        globals.links.validate(&globals.sheets)?;
    }
    let names = globals.links.names(&globals.sheets, &mut remaining)?;
    let mut tables = Vec::new();
    // BoundSheet8 order is the tab order. Stream offsets only determine the physical read order.
    for (at, index) in directory {
        let item = &globals.sheets[index];
        check(at == stream.len() - records.rest.len())?;
        records.begin(item.kind)?;
        let wanted = selected.is_none_or(|name| {
            name == item.name
                && item.visibility == SheetVisibility::Visible
                && item.kind == WORKSHEET
        });
        let mut flags = None;
        let visible = if wanted && !complete {
            grid::projection(&records, &mut remaining)?
        } else {
            crate::merge::Projection::default()
        };
        let mut cells = cells::Reader::new(complete, visible);
        loop {
            match records.read()? {
                (EOF, _) => break,
                (BOF, data) => records.chart(data)?,
                (BOUND_SHEET | SST, _) => return Err(Error::InvalidPackage),
                (WS_BOOL, data) if item.kind == WORKSHEET => {
                    check(flags.is_none() && data.len() == 2)?;
                    let bits = word(data, 0)?;
                    if wanted && bits & 0x10 != 0 {
                        return Err(if complete {
                            Error::Unsupported
                        } else {
                            Error::InvalidRange
                        });
                    }
                    flags = Some(bits);
                }
                (kind, data) if wanted => {
                    cells.record(kind, data, &mut records, &globals, &mut remaining)?;
                }
                _ => {}
            }
        }
        check(item.kind != WORKSHEET || flags.is_some())?;
        if wanted {
            charge(&mut remaining, size_of::<(usize, Table)>())?;
            tables.push((
                index,
                cells.finish(&mut remaining, flags.ok_or(Error::InvalidPackage)?)?,
            ));
        }
    }
    check(records.rest.iter().all(|&b| b == 0))?;
    tables.sort_unstable_by_key(|(index, _)| *index);
    let sheets = tables
        .into_iter()
        .map(|(index, table)| {
            let sheet = &mut globals.sheets[index];
            (std::mem::take(&mut sheet.name), sheet.visibility, table)
        })
        .collect();
    Ok(Workbook { sheets, names })
}

fn protection(data: &[u8]) -> Result<()> {
    check(data.len() == 2 && word(data, 0)? <= 1)?;
    if data[0] == 1 {
        return Err(Error::ProtectionRequired);
    }
    Ok(())
}
