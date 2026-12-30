//! MS-XLS §§2.4.58, 2.4.265, 2.4.268 and 2.5.293–294.
use super::{CONTINUE, Error, Records, Result, charge, check, dword, word};

pub(super) fn characters(data: &mut &[u8], len: usize) -> Result<String> {
    let (&flags, rest) = data.split_first().ok_or(Error::InvalidPackage)?;
    let size = len
        .checked_mul(1 + usize::from(flags & 1))
        .ok_or(Error::Limit)?;
    let (chars, tail) = rest.split_at_checked(size).ok_or(Error::InvalidPackage)?;
    *data = tail;
    if flags & 1 == 0 {
        Ok(chars.iter().copied().map(char::from).collect())
    } else {
        char::decode_utf16(
            chars
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes),
        )
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| Error::InvalidPackage)
    }
}

pub(super) fn sheet_name(data: &[u8]) -> Result<String> {
    let (&count, mut rest) = data.split_first().ok_or(Error::InvalidPackage)?;
    check((1..=31).contains(&count))?;
    let name = characters(&mut rest, usize::from(count))?;
    check(rest.is_empty())?;
    check(
        !name.starts_with('\'')
            && !name.ends_with('\'')
            && !name.contains(['\0', '\u{3}', ':', '\\', '*', '?', '/', '[', ']']),
    )?;
    Ok(name)
}

struct Pieces<'a, 'r> {
    data: &'a [u8],
    records: &'r mut Records<'a>,
}

impl Pieces<'_, '_> {
    fn advance(&mut self) -> Result<()> {
        let (kind, data) = self.records.read()?;
        check(kind == CONTINUE && !data.is_empty())?;
        self.data = data;
        Ok(())
    }

    fn skip(&mut self, mut bytes: usize) -> Result<()> {
        while bytes > self.data.len() {
            bytes -= self.data.len();
            self.advance()?;
        }
        self.data = &self.data[bytes..];
        Ok(())
    }

    fn string(&mut self, shared: bool) -> Result<String> {
        if self.data.is_empty() && shared {
            self.advance()?;
        }
        let count = usize::from(word(self.data, 0)?);
        let mut flags = *self.data.get(2).ok_or(Error::InvalidPackage)?;
        check(shared || count <= 32767)?;
        self.data = &self.data[3..];
        let mut tail = 0;
        if shared && flags & 8 != 0 {
            tail = usize::from(word(self.data, 0)?) * 4;
            self.data = &self.data[2..];
        }
        if shared && flags & 4 != 0 {
            let len = dword(self.data, 0)?;
            check(len <= i32::MAX as u32)?;
            tail += len as usize;
            self.data = &self.data[4..];
        }
        let mut units = Vec::new();
        units.try_reserve_exact(count).map_err(|_| Error::Limit)?;
        while units.len() < count {
            // Only a continuation of character data carries a new compression flag.
            if self.data.is_empty() {
                self.advance()?;
                flags = self.data[0];
                check(flags <= 1 && self.data.len() > 1)?;
                self.data = &self.data[1..];
            }
            let width = if flags & 1 == 0 { 1 } else { 2 };
            let bytes = self.data.len().min((count - units.len()) * width);
            check(bytes.is_multiple_of(width))?;
            let (chars, rest) = self.data.split_at(bytes);
            self.data = rest;
            if width == 1 {
                units.extend(chars.iter().copied().map(u16::from));
            } else {
                units.extend(
                    chars
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes),
                );
            }
        }
        self.skip(tail)?;
        String::from_utf16(&units).map_err(|_| Error::InvalidPackage)
    }

    fn finish(self) -> Result<()> {
        check(self.data.is_empty() && self.records.upcoming()? != CONTINUE)
    }
}

pub(super) fn shared<'a>(
    data: &'a [u8],
    records: &mut Records<'a>,
    remaining: &mut usize,
) -> Result<Vec<String>> {
    let total = dword(data, 0)?;
    let count = dword(data, 4)?;
    check(count <= total && total <= i32::MAX as u32)?;
    charge(
        remaining,
        (count as usize)
            .checked_mul(size_of::<String>())
            .ok_or(Error::Limit)?,
    )?;
    let mut pieces = Pieces {
        data: &data[8..],
        records,
    };
    let mut result = Vec::new();
    for _ in 0..count {
        let text = pieces.string(true)?;
        charge(remaining, text.len())?;
        result.try_reserve(1).map_err(|_| Error::Limit)?;
        result.push(text);
    }
    pieces.finish()?;
    Ok(result)
}

pub(super) fn single<'a>(data: &'a [u8], records: &mut Records<'a>) -> Result<String> {
    let mut pieces = Pieces { data, records };
    let text = pieces.string(false)?;
    pieces.finish()?;
    Ok(text)
}
