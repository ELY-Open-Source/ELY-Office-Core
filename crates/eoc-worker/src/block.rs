use std::ops::{Deref, DerefMut};

use eoc::model::memory::{Category, Charge, Scope, on_behalf, vector};

use zeroize::Zeroize;

use crate::Error;

/// Bytes together with their charge. Every reader shares the block, so it is counted once.
#[derive(Debug, Default)]
pub(super) struct Block {
    bytes: Vec<u8>,
    _room: Charge,
}

impl Block {
    /// Reserves and allocates an empty block with room for `size` bytes.
    pub(super) fn with_capacity(
        scope: Option<&Scope>,
        category: Category,
        size: usize,
    ) -> Result<Self, Error> {
        let (bytes, room) = on_behalf(scope, || vector(category, size))?;
        Ok(Self { bytes, _room: room })
    }

    /// Takes over bytes that something else produced.
    pub(super) fn adopt(
        scope: Option<&Scope>,
        category: Category,
        bytes: Vec<u8>,
    ) -> Result<Self, Error> {
        let size = bytes.capacity() as u64;
        let room = scope
            .map(|scope| scope.reserve(category, size))
            .transpose()?;
        Ok(Self {
            bytes,
            _room: room.unwrap_or_default(),
        })
    }

    pub(super) fn capacity(&self) -> usize {
        self.bytes.capacity()
    }

    pub(super) fn append(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    pub(super) fn wipe(&mut self) {
        self.bytes.zeroize();
    }

    pub(super) fn zero(&mut self, size: usize) {
        self.bytes.clear();
        self.bytes.resize(size, 0);
    }
}

impl From<Vec<u8>> for Block {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            _room: Charge::default(),
        }
    }
}

impl AsRef<[u8]> for Block {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl Deref for Block {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl DerefMut for Block {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}
