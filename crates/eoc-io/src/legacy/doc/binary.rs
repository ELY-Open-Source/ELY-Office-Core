use crate::{Error, Result};

pub(super) fn slice(bytes: &[u8], offset: usize, len: usize) -> Result<&[u8]> {
    let end = offset.checked_add(len).ok_or(Error::InvalidPackage)?;
    bytes.get(offset..end).ok_or(Error::InvalidPackage)
}

pub(super) fn byte(bytes: &[u8], offset: usize) -> Result<u8> {
    bytes.get(offset).copied().ok_or(Error::InvalidPackage)
}

pub(super) fn word(bytes: &[u8], offset: usize) -> Result<u16> {
    let value = slice(bytes, offset, 2)?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

pub(super) fn uint(bytes: &[u8], offset: usize) -> Result<usize> {
    let value = slice(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]) as usize)
}

pub(super) fn unicode(bytes: &[u8]) -> Result<String> {
    let (words, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(Error::InvalidPackage);
    }
    char::decode_utf16(words.iter().copied().map(u16::from_le_bytes))
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| Error::InvalidPackage)
}

// MS-DOC §2.2.2. A PLC has one more 32-bit boundary than data elements.
pub(super) struct Plc<'a> {
    bytes: &'a [u8],
    size: usize,
    pub count: usize,
}

impl<'a> Plc<'a> {
    pub fn new(bytes: &'a [u8], size: usize) -> Result<Self> {
        let len = bytes.len().checked_sub(4).ok_or(Error::InvalidPackage)?;
        if !len.is_multiple_of(4 + size) {
            return Err(Error::InvalidPackage);
        }
        let count = len / (4 + size);
        if count > super::MAX_RANGES {
            return Err(Error::Limit);
        }
        Ok(Self { bytes, size, count })
    }

    pub fn point(&self, index: usize) -> Result<usize> {
        if index > self.count {
            return Err(Error::InvalidPackage);
        }
        uint(self.bytes, index * 4)
    }

    pub fn item(&self, index: usize) -> Result<&'a [u8]> {
        if index >= self.count {
            return Err(Error::InvalidPackage);
        }
        slice(
            self.bytes,
            (self.count + 1) * 4 + index * self.size,
            self.size,
        )
    }

    pub fn ordered(&self) -> Result<()> {
        for index in 0..self.count {
            if self.point(index)? >= self.point(index + 1)? {
                return Err(Error::InvalidPackage);
            }
        }
        Ok(())
    }
}
