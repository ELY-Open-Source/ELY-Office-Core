//! MS-PPT §§2.1.2, 2.3.1–2.3.7. The newest mapping wins even when an older directory is complete.
use std::collections::BTreeMap;

use super::{Error, MAX_RECORDS, Result};
use Error::InvalidPackage as Invalid;

pub(super) fn u16_at(bytes: &[u8], offset: usize) -> Result<u16> {
    let pair = bytes
        .get(offset..)
        .and_then(|b| b.first_chunk())
        .ok_or(Invalid)?;
    Ok(u16::from_le_bytes(*pair))
}

pub(super) fn u32_at(bytes: &[u8], offset: usize) -> Result<u32> {
    let word = bytes
        .get(offset..)
        .and_then(|b| b.first_chunk())
        .ok_or(Invalid)?;
    Ok(u32::from_le_bytes(*word))
}

pub(super) fn unicode(bytes: &[u8]) -> Result<String> {
    let (words, tail) = bytes.as_chunks::<2>();
    if !tail.is_empty() {
        return Err(Invalid);
    }
    char::decode_utf16(words.iter().map(|&bytes| u16::from_le_bytes(bytes)))
        .map(|ch| ch.ok().filter(|&c| c != '\0').ok_or(Invalid))
        .collect()
}

#[derive(Clone, Copy)]
pub(super) struct Record<'a> {
    pub offset: usize,
    pub version: u16,
    pub instance: u16,
    pub kind: u16,
    pub body: &'a [u8],
}

impl<'a> Record<'a> {
    pub fn at(bytes: &'a [u8], offset: usize) -> Result<Self> {
        let data = bytes.get(offset..).ok_or(Invalid)?;
        let flags = u16_at(data, 0)?;
        let kind = u16_at(data, 2)?;
        let len = u32_at(data, 4)? as usize;
        let body = data[8..].get(..len).ok_or(Invalid)?;
        Ok(Self {
            offset,
            version: flags & 15,
            instance: flags >> 4,
            kind,
            body,
        })
    }

    pub fn end(self) -> usize {
        self.offset + 8 + self.body.len()
    }

    pub fn header(self, version: u16, instance: u16) -> Result<()> {
        if self.version != version || self.instance != instance {
            return Err(Invalid);
        }
        Ok(())
    }

    pub fn fixed(self, version: u16, len: usize) -> Result<()> {
        self.header(version, 0)?;
        if self.body.len() != len {
            return Err(Invalid);
        }
        Ok(())
    }

    pub fn children(self) -> impl Iterator<Item = Result<Self>> {
        let mut pos = 0;
        std::iter::from_fn(move || {
            if pos == self.body.len() {
                return None;
            }
            Some(match Record::at(self.body, pos) {
                Ok(mut child) => {
                    pos = child.end();
                    child.offset += self.offset + 8;
                    Ok(child)
                }
                Err(e) => {
                    pos = self.body.len();
                    Err(e)
                }
            })
        })
    }
}

pub(super) fn current(bytes: &[u8]) -> Result<usize> {
    let record = Record::at(bytes, 0)?;
    record.header(0, 0)?;
    if record.kind != 0xff6 || u32_at(record.body, 0)? != 20 {
        return Err(Invalid);
    }
    match u32_at(record.body, 4)? {
        0xe391c05f => {}
        0xf3d1c4df => return Err(Error::CredentialRequired),
        _ => return Err(Invalid),
    }
    let n = usize::from(u16_at(record.body, 12)?);
    // PowerPoint fills a short stream up to 4096 bytes with zeros.
    let filled = |from: usize| {
        let rest = bytes.get(from..);
        rest.is_some_and(|rest| !rest.is_empty() && rest.iter().all(|&byte| byte == 0))
    };
    let ends = [32 + n, 32 + 3 * n];
    let end = ends.into_iter().find(|&end| filled(end));
    let bytes = &bytes[..end.unwrap_or(bytes.len())];
    let size = bytes.len() - 8;
    // Some writers append the optional Unicode user name outside rh.recLen.
    if n > 255
        || u16_at(record.body, 14)? != 0x03f4
        || u16_at(record.body, 16)? != 3
        || (size != 24 + n && size != 24 + 3 * n)
        || (record.body.len() != 24 + n && record.body.len() != size)
        || !matches!(u32_at(record.body, 20 + n)?, 8 | 9)
    {
        return Err(Invalid);
    }
    if size != 24 + n {
        unicode(&bytes[8 + 24 + n..])?;
    }
    Ok(u32_at(record.body, 8)? as usize)
}

pub(super) struct Directory<'a> {
    stream: &'a [u8],
    objects: BTreeMap<u32, usize>,
}

impl<'a> Directory<'a> {
    pub fn parse(stream: &'a [u8], mut edit: usize) -> Result<Self> {
        let mut objects = BTreeMap::new();
        let mut end = stream.len();
        let mut left = MAX_RECORDS;
        let mut seed = u32::MAX;
        while edit != 0 {
            left = left.checked_sub(1).ok_or(Error::Limit)?;
            let user = Record::at(&stream[..end], edit)?;
            user.header(0, 0)?;
            let b = user.body;
            if user.kind != 0xff5
                || !matches!(b.len(), 28 | 32)
                || u16_at(b, 6)? != 0x0300
                || u32_at(b, 16)? != 1
            {
                return Err(Invalid);
            }
            if b.len() == 32 && u32_at(b, 28)? != 0 {
                return Err(Error::CredentialRequired);
            }
            let previous = u32_at(b, 8)? as usize;
            let offset = u32_at(b, 12)? as usize;
            if !(previous < offset && offset < edit) {
                return Err(Invalid);
            }
            let directory = Record::at(&stream[..edit], offset)?;
            directory.header(0, 0)?;
            if directory.kind != 0x1772 {
                return Err(Invalid);
            }
            seed = seed.min(u32_at(b, 20)?);
            let mut data = directory.body;
            let mut entries = Vec::new();
            while !data.is_empty() {
                let key = u32_at(data, 0)?;
                let first = key & 0x000f_ffff;
                let count = key >> 20;
                if first == 0 || count == 0 || first + count - 1 > seed.min(0xffffe) {
                    return Err(Invalid);
                }
                left = left.checked_sub(count as usize).ok_or(Error::Limit)?;
                data = &data[4..];
                for id in first..first + count {
                    let pos = u32_at(data, 0)? as usize;
                    data = &data[4..];
                    if pos < previous || pos >= offset {
                        return Err(Invalid);
                    }
                    entries.push((id, pos));
                }
            }
            entries.sort_unstable();
            if entries.windows(2).any(|w| w[0].0 == w[1].0) {
                return Err(Invalid);
            }
            entries.sort_unstable_by_key(|&(_, pos)| pos);
            end = offset;
            for (id, pos) in entries.into_iter().rev() {
                let record = Record::at(&stream[..end], pos)?;
                if record.kind == 0x2f14 {
                    return Err(Error::CredentialRequired);
                }
                objects.entry(id).or_insert(pos);
                end = pos;
            }
            edit = previous;
        }
        let directory = Self { stream, objects };
        let doc = directory.get(1)?;
        doc.header(15, 0)?;
        if doc.kind != 0x03e8 {
            return Err(Invalid);
        }
        Ok(directory)
    }

    pub fn get(&self, id: u32) -> Result<Record<'a>> {
        Record::at(self.stream, *self.objects.get(&id).ok_or(Invalid)?)
    }

    pub fn entries(&self) -> impl Iterator<Item = u32> + '_ {
        self.objects.keys().copied()
    }
}
