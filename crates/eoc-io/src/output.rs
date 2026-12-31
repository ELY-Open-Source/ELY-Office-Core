use std::io::{Error, ErrorKind, Result, Seek, SeekFrom, Write};

use eoc_model::memory::{self, Category, Charge, MemoryError};

use crate::stream::BLOCK;

/// An archive in memory. Every growth step is reserved first and fails without losing the source.
#[derive(Default)]
pub(crate) struct Output {
    bytes: Vec<u8>,
    position: usize,
    room: Charge,
}

impl Output {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    fn grow(&mut self, end: usize) -> std::result::Result<(), MemoryError> {
        let least = end.next_multiple_of(BLOCK);
        let wanted = least.max(self.bytes.capacity() + self.bytes.capacity() / 2);
        let (mut next, room) = match memory::vector(Category::Scratch, wanted) {
            Err(MemoryError::Limit(_)) if wanted > least => {
                memory::vector(Category::Scratch, least)
            }
            other => other,
        }?;
        next.extend_from_slice(&self.bytes);
        self.bytes = next;
        self.room = room;
        Ok(())
    }
}

impl Write for Output {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let end = self
            .position
            .checked_add(data.len())
            .ok_or_else(|| Error::other(MemoryError::Overflow(Category::Scratch)))?;
        if end > self.bytes.capacity() {
            self.grow(end).map_err(Error::other)?;
        }
        if self.position > self.bytes.len() {
            self.bytes.resize(self.position, 0);
        }
        let (over, tail) = data.split_at(data.len().min(self.bytes.len() - self.position));
        self.bytes[self.position..self.position + over.len()].copy_from_slice(over);
        self.bytes.extend_from_slice(tail);
        self.position = end;
        Ok(data.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

impl Seek for Output {
    fn seek(&mut self, target: SeekFrom) -> Result<u64> {
        let (base, offset) = match target {
            SeekFrom::Start(at) => (at, 0),
            SeekFrom::End(offset) => (self.bytes.len() as u64, offset),
            SeekFrom::Current(offset) => (self.position as u64, offset),
        };
        let at = base
            .checked_add_signed(offset)
            .ok_or(ErrorKind::InvalidInput)?;
        self.position = usize::try_from(at).map_err(|_| ErrorKind::InvalidInput)?;
        Ok(at)
    }
}
