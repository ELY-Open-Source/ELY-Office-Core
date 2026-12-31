use crate::failure::Place;
use crate::wire::take;
use crate::{Error, wire::Frame};

/// Builds a frame body from fixed-width little-endian fields.
#[derive(Default)]
pub(super) struct Body(Vec<u8>);

impl Body {
    pub(super) fn u64(mut self, value: u64) -> Self {
        self.0.extend_from_slice(&value.to_le_bytes());
        self
    }

    pub(super) fn option(self, value: Option<u64>) -> Self {
        self.u64(u64::from(value.is_some())).u64(value.unwrap_or(0))
    }

    pub(super) fn bytes(mut self, value: &[u8]) -> Self {
        self.0.extend_from_slice(value);
        self
    }

    pub(super) fn finish(self) -> Vec<u8> {
        self.0
    }
}

pub(super) struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    pub(super) fn u64(&mut self) -> Result<u64, Error> {
        take(&mut self.0)
            .map(u64::from_le_bytes)
            .map_err(|_| Error::Corrupt)
    }

    pub(super) fn option(&mut self) -> Result<Option<u64>, Error> {
        match (self.u64()?, self.u64()?) {
            (0, 0) => Ok(None),
            (1, value) => Ok(Some(value)),
            _ => Err(Error::Corrupt),
        }
    }

    pub(super) fn count(&mut self, limit: usize) -> Result<usize, Error> {
        usize::try_from(self.u64()?)
            .ok()
            .filter(|&count| count <= limit)
            .ok_or(Error::Corrupt)
    }

    pub(super) fn flag(&mut self) -> Result<bool, Error> {
        match self.u64()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Corrupt),
        }
    }

    pub(super) fn end(self) -> Result<(), Error> {
        self.0.is_empty().then_some(()).ok_or(Error::Corrupt)
    }
}

pub(super) fn encode_place(place: Place) -> Vec<u8> {
    let (kind, value) = match place {
        Place::Object(index) => (0, index),
        Place::Slide(index) => (1, index),
        Place::Cell { row, column } => (2, u64::from(row) << 32 | u64::from(column)),
    };
    Body::default().u64(kind).u64(value).finish()
}

pub(super) fn decode_place(frame: &Frame) -> Result<Option<Place>, Error> {
    if frame.payload.is_empty() {
        return Ok(None);
    }
    let mut fields = Fields(&frame.payload);
    let place = match (fields.u64()?, fields.u64()?) {
        (0, index) => Place::Object(index),
        (1, index) => Place::Slide(index),
        (2, cell) => Place::Cell {
            row: (cell >> 32) as u32,
            column: cell as u32,
        },
        _ => return Err(Error::Corrupt),
    };
    fields.end()?;
    Ok(Some(place))
}
